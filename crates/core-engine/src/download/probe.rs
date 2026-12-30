//! What the server says about a file before the download starts.

use serde::{Deserialize, Serialize};

use super::net::{Client, Fault, Order, Reply};
use crate::desk::safe_name;

/// Tells whether the file on the server is still the same one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    pub size: Option<u64>,
    /// Only a strong one: a weak one also stays when bytes change.
    pub tag: Option<String>,
    pub modified: Option<String>,
}

impl Identity {
    fn of(reply: &Reply, size: Option<u64>) -> Self {
        let tag = reply.header("ETag").filter(|t| t.starts_with('"'));
        Self { size, tag, modified: reply.header("Last-Modified") }
    }

    /// Nothing speaks against it being the same file.
    pub fn agrees(&self, other: &Self) -> bool {
        fn differ<T: PartialEq>(a: &Option<T>, b: &Option<T>) -> bool {
            matches!((a, b), (Some(a), Some(b)) if a != b)
        }
        !differ(&self.size, &other.size)
            && !differ(&self.tag, &other.tag)
            && !differ(&self.modified, &other.modified)
    }

    /// It is certainly the same file: a mark is there and all agree.
    pub fn is_same(&self, other: &Self) -> bool {
        let has_mark = (self.tag.is_some() && other.tag.is_some())
            || (self.modified.is_some() && other.modified.is_some());
        self.size.is_some() && self.size == other.size && has_mark && self.agrees(other)
    }

    pub fn mark(&self) -> Option<&str> {
        self.tag.as_deref().or(self.modified.as_deref())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// After all redirections.
    pub url: String,
    pub name: String,
    pub identity: Identity,
    pub has_ranges: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    Net(Fault),
    Status { code: u16, wait: Option<u64> },
}

impl From<Fault> for Trouble {
    fn from(fault: Fault) -> Self {
        Self::Net(fault)
    }
}

/// Ask for the first byte only. Unlike `HEAD`, this also shows whether ranges
/// really work, and every server answers it.
pub fn probe(client: &Client, url: &str, stopped: &dyn Fn() -> bool) -> Result<Found, Trouble> {
    let ask = |range| client.open(Order { url, range, only_if: None }, stopped);
    let mut reply = ask(Some((0, 1)))?;
    let mut range = reply.header("Content-Range").and_then(|r| content_range(&r));
    if reply.status == 416 && range != Some((None, Some(0))) {
        reply = ask(None)?;
        range = None;
    }
    let (size, has_ranges) = match (reply.status, range) {
        (206, Some((Some(0), Some(size)))) => (Some(size), true),
        // An empty file has no first byte.
        (416, _) => (Some(0), false),
        (200, _) => (length(&reply), false),
        (206, _) => (None, false),
        (code, _) => return Err(Trouble::Status { code, wait: retry_after(&reply) }),
    };
    let url = reply.url().unwrap_or_else(|| url.to_owned());
    let named = reply.header("Content-Disposition").and_then(|d| disposition(&d));
    let name = safe_name(&named.unwrap_or_else(|| name_in(&url)));
    Ok(Found { name, identity: Identity::of(&reply, size), has_ranges, url })
}

fn length(reply: &Reply) -> Option<u64> {
    reply.header("Content-Length")?.parse().ok()
}

/// What an answer to a request for data says about the file.
pub fn identity_of(reply: &Reply) -> Identity {
    let size = match reply.header("Content-Range").and_then(|r| content_range(&r)) {
        Some((_, size)) => size,
        None => length(reply),
    };
    Identity::of(reply, size)
}

pub fn first_byte(reply: &Reply) -> Option<u64> {
    content_range(&reply.header("Content-Range")?)?.0
}

/// `bytes 5-9/20` as the first byte and the size of the file.
fn content_range(value: &str) -> Option<(Option<u64>, Option<u64>)> {
    let (range, size) = value.trim().strip_prefix("bytes")?.trim().split_once('/')?;
    let first = match range.trim() {
        "*" => None,
        range => Some(range.split_once('-')?.0.trim().parse().ok()?),
    };
    Some((first, size.trim().parse().ok()))
}

/// Seconds the server asks to wait.
pub fn retry_after(reply: &Reply) -> Option<u64> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    seconds_until(&reply.header("Retry-After")?, now)
}

/// Either a number or `Wed, 21 Oct 2026 07:28:00 GMT`.
fn seconds_until(value: &str, now: u64) -> Option<u64> {
    if let Ok(seconds) = value.parse() {
        return Some(seconds);
    }
    const MONTHS: &str = "JanFebMarAprMayJunJulAugSepOctNovDec";
    let words: Vec<&str> = value.split_whitespace().collect();
    let [_, day, month, year, time, "GMT"] = words[..] else { return None };
    let month = MONTHS.find(month).filter(|at| month.len() == 3 && at % 3 == 0)? as i64 / 3 + 1;
    let (day, year): (i64, i64) = (day.parse().ok()?, year.parse().ok()?);
    if !(1..=31).contains(&day) || !(1970..=9999).contains(&year) {
        return None;
    }
    let mut clock = time.split(':').map(|n| n.parse::<i64>().ok().filter(|n| (0..=60).contains(n)));
    let (hour, minute, second) = (clock.next()??, clock.next()??, clock.next()??);
    // Days since 1970, with years that start in March.
    let (y, m) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = 365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + day - 1 - 719_468;
    let then = days * 86_400 + hour * 3600 + minute * 60 + second;
    Some(u64::try_from(then).ok()?.saturating_sub(now))
}

fn unescape(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let code = bytes.get(at + 1..at + 3).and_then(|h| std::str::from_utf8(h).ok());
        match code.filter(|_| bytes[at] == b'%').and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(byte) => {
                out.push(byte);
                at += 3;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    out
}

fn latin(bytes: &[u8]) -> String {
    bytes.iter().copied().map(char::from).collect()
}

/// The file name in `attachment; filename="a.zip"; filename*=UTF-8''%D9%85.zip`.
fn disposition(value: &str) -> Option<String> {
    let mut plain = None;
    let mut rest = value;
    while let Some((_, tail)) = rest.split_once(';') {
        let (key, tail) = tail.split_once('=')?;
        let tail = tail.trim_start();
        let mut text = String::new();
        if let Some(quoted) = tail.strip_prefix('"') {
            let mut chars = quoted.char_indices();
            let mut end = quoted.len();
            while let Some((at, c)) = chars.next() {
                match c {
                    '"' => {
                        end = at + 1;
                        break;
                    }
                    '\\' => text.extend(chars.next().map(|(_, c)| c)),
                    c => text.push(c),
                }
            }
            rest = &quoted[end..];
        } else {
            let end = tail.find(';').unwrap_or(tail.len());
            text.push_str(tail[..end].trim());
            rest = &tail[end..];
        }
        match &*key.trim().to_ascii_lowercase() {
            "filename*" => {
                let mut fields = text.splitn(3, '\'');
                let (Some(charset), _, Some(name)) = (fields.next(), fields.next(), fields.next()) else {
                    continue;
                };
                let bytes = unescape(name);
                return Some(if charset.eq_ignore_ascii_case("utf-8") {
                    String::from_utf8_lossy(&bytes).into_owned()
                } else {
                    latin(&bytes)
                });
            }
            "filename" => {
                // Many servers send UTF-8, which arrives here as Latin-1.
                let bytes: Option<Vec<u8>> = text.chars().map(|c| u8::try_from(c).ok()).collect();
                plain = Some(bytes.and_then(|b| String::from_utf8(b).ok()).unwrap_or(text));
            }
            _ => {}
        }
    }
    plain.filter(|name| !name.is_empty())
}

/// The last part of the path, or the name of the server.
fn name_in(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let path = path.split_once("://").map_or(path, |(_, rest)| rest);
    let last = path.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
    String::from_utf8_lossy(&unescape(last)).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for (value, name) in [
            ("attachment; filename=a.zip", Some("a.zip")),
            ("attachment; filename=\"a; \\\"b\\\".zip\"; size=3", Some("a; \"b\".zip")),
            ("attachment; filename=\"x.zip\"; filename*=UTF-8''%D9%85%20.zip", Some("م .zip")),
            ("attachment; filename=\"\u{D9}\u{85}.zip\"", Some("م.zip")),
            ("attachment", None),
            ("inline; filename=\"\"", None),
        ] {
            assert_eq!(disposition(value).as_deref(), name, "{value}");
        }
        assert_eq!(name_in("https://a.example/x/my%20file.iso?key=1/2#z"), "my file.iso");
        assert_eq!(name_in("https://a.example/"), "a.example");
        assert_eq!(safe_name(&name_in("https://a.example/%2e%2e%2f%2e%2e%5Cevil.exe")), "evil.exe");
    }

    #[test]
    fn ranges_and_waits() {
        assert_eq!(content_range("bytes 5-9/20"), Some((Some(5), Some(20))));
        assert_eq!(content_range("bytes */0"), Some((None, Some(0))));
        assert_eq!(content_range("bytes 0-0/*"), Some((Some(0), None)));
        assert_eq!(content_range("lines 1-2/3"), None);
        assert_eq!(seconds_until("120", 0), Some(120));
        assert_eq!(seconds_until("Thu, 01 Jan 1970 00:01:05 GMT", 5), Some(60));
        assert_eq!(seconds_until("Tue, 29 Feb 2000 00:00:00 GMT", 951_782_390), Some(10));
        assert_eq!(seconds_until("Tue, 29 Feb 2000 00:00:00 GMT", 960_000_000), Some(0));
        assert_eq!(seconds_until("soon", 0), None);
    }

    #[test]
    fn identities() {
        let of = |size, tag: Option<&str>, modified: Option<&str>| Identity {
            size: Some(size),
            tag: tag.map(Into::into),
            modified: modified.map(Into::into),
        };
        let known = of(5, Some("\"a\""), Some("Mon"));
        assert!(known.is_same(&known) && known.is_same(&of(5, None, Some("Mon"))));
        assert!(!known.is_same(&of(6, Some("\"a\""), Some("Mon"))));
        assert!(!known.is_same(&of(5, Some("\"b\""), Some("Mon"))));
        // Without any mark there is no proof, but also no contradiction.
        let bare = of(5, None, None);
        assert!(!bare.is_same(&bare) && bare.agrees(&known));
    }
}
