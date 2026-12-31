//! Is there a newer version of this program? Asks GitHub, where the versions are
//! published, and only when the user wants to know.

use std::time::Duration;

use windows::Data::Json::{JsonArray, JsonObject};
use windows::core::HSTRING;

use crate::download::net::{Client, Fault, Order};
use crate::download::parse_sha256;

const LATEST: &str = "https://api.github.com/repos/NadimAlzoubi/rustydash/releases/latest";
/// Nothing from elsewhere is ever installed.
const FILES: &str = "https://github.com/NadimAlzoubi/rustydash/releases/download/";
const PATIENCE: Duration = Duration::from_secs(20);
const LONGEST_ANSWER: usize = 4 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    /// Of the installer.
    pub url: String,
    pub size: u64,
    pub sha256: [u8; 32],
    /// For people.
    pub page: String,
}

fn numbers(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.split('.').map(|p| p.parse().ok());
    let numbers = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(numbers)
}

impl Release {
    pub fn is_newer_than(&self, version: &str) -> bool {
        numbers(&self.version) > numbers(version)
    }

    /// `None` when something is missing or not as it should be.
    fn read(text: &str, files: &str) -> Option<Self> {
        let all = JsonObject::Parse(&HSTRING::from(text)).ok()?;
        let string = |of: &JsonObject, name: &str| {
            of.GetNamedString(&HSTRING::from(name)).ok().map(|s| s.to_string_lossy())
        };
        let version = string(&all, "tag_name")?.trim_start_matches('v').to_owned();
        numbers(&version)?;
        let name = format!("rustydash-{version}-setup.exe");
        let assets: JsonArray = all.GetNamedArray(&HSTRING::from("assets")).ok()?;
        let asset = (0..assets.Size().ok()?)
            .filter_map(|at| assets.GetObjectAt(at).ok())
            .find(|a| string(a, "name").as_ref() == Some(&name))?;
        let url = string(&asset, "browser_download_url").filter(|u| u.starts_with(files))?;
        let sha256 = parse_sha256(&string(&asset, "digest")?)?;
        let size = asset.GetNamedNumber(&HSTRING::from("size")).ok()? as u64;
        Some(Self { version, url, size, sha256, page: string(&all, "html_url")? })
    }
}

/// Where to ask, and how the address of the installer must begin. Another place
/// is for testing, and only in builds that nobody gets.
fn source() -> (String, String) {
    #[cfg(debug_assertions)]
    if let Ok(other) = std::env::var("RUSTYDASH_UPDATE_SOURCE") {
        return (format!("{other}latest"), other);
    }
    (LATEST.into(), FILES.into())
}

/// The version that is published now. Takes as long as the network does.
pub fn latest() -> Result<Release, String> {
    let (url, files) = source();
    ask(&url, &files)
}

fn ask(url: &str, files: &str) -> Result<Release, String> {
    let failed = |fault: Fault| match fault {
        Fault::Untrusted(why) => format!("The connection is not safe: {why}"),
        Fault::Broken(why) => format!("No connection: {why}"),
        Fault::Stopped => "Stopped".into(),
    };
    let go_on = || false;
    let client = Client::new(2, PATIENCE).map_err(failed)?;
    let mut reply = client.open(Order { url, range: None, only_if: None }, &go_on).map_err(failed)?;
    match reply.status {
        200 => {}
        403 | 429 => return Err("GitHub is busy. Try again in an hour".into()),
        status => return Err(format!("The server answered with error {status}")),
    }
    let (mut text, mut block) = (Vec::new(), Vec::new());
    loop {
        reply.read(&mut block, &go_on).map_err(failed)?;
        if block.is_empty() {
            break;
        }
        text.extend_from_slice(&block);
        if text.len() > LONGEST_ANSWER {
            return Err("The answer of the server makes no sense".into());
        }
    }
    Release::read(&String::from_utf8_lossy(&text), files)
        .ok_or_else(|| "The answer of the server makes no sense".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(version: &str, url: &str, digest: &str) -> String {
        format!(
            r#"{{"tag_name":"v{version}","html_url":"https://example.org/p","body":"«ملف» \"x\"","assets":[
            {{"name":"notes.txt","size":1,"digest":null,"browser_download_url":"https://example.org/n"}},
            {{"name":"rustydash-{version}-setup.exe","size":8206313,"digest":"{digest}",
              "browser_download_url":"{url}"}}]}}"#
        )
    }

    #[test]
    fn only_our_own_complete_releases() {
        let digest = format!("sha256:{}", "ab".repeat(32));
        let url = format!("{FILES}v0.10.0/rustydash-0.10.0-setup.exe");
        let release = Release::read(&answer("0.10.0", &url, &digest), FILES).unwrap();
        assert_eq!((release.size, release.sha256, &release.url), (8_206_313, [0xAB; 32], &url));
        assert!(release.is_newer_than("0.9.1") && !release.is_newer_than("0.10.0"));
        assert!(!release.is_newer_than("1.0.0"));
        for bad in [
            answer("0.10.0", "https://example.org/rustydash-0.10.0-setup.exe", &digest),
            answer("0.10.0", &url, "sha256:12"),
            answer("0.10.0", &url, "").replace("\"digest\":\"\",", ""),
            answer("0.10", &url, &digest),
            answer("0.10.0", &url, &digest).replace("setup.exe\",\"size", "other.exe\",\"size"),
            "{}".into(),
            "<html>".into(),
        ] {
            assert_eq!(Release::read(&bad, FILES), None, "{bad}");
        }
    }

    #[test]
    fn asks_the_server() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let good = answer("9.0.0", &format!("{base}x"), &"cd".repeat(32));
        let server = std::thread::spawn(move || {
            for (status, body) in [("200 OK", good), ("403 Forbidden", String::new())] {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.read(&mut [0; 4096]).unwrap();
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all((head + &body).as_bytes()).unwrap();
            }
        });
        assert_eq!(ask(&base, &base).unwrap().version, "9.0.0");
        assert!(ask(&base, &base).unwrap_err().contains("GitHub"));
        server.join().unwrap();
        assert!(ask("http://127.0.0.1:9/", "").unwrap_err().contains("No connection"));
    }
}
