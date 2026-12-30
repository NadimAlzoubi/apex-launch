//! What the web page on the phone can ask for.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use super::http::{self, Request, answer, json};
use super::{Received, Shared};
use crate::desk::{free_name, name_of};
use crate::toolbox::img2pdf::{self, Paper};

const PAGE: &str = include_str!("page.html");
const MOST_CONNECTIONS: usize = 24;
const LONGEST_TEXT: u64 = 1024 * 1024;
const LARGEST_SCAN: u64 = 40 * 1024 * 1024;
const MOST_SCANNED: usize = 300;
/// Phones pause while the screen is off.
const PATIENCE: Duration = Duration::from_secs(45);

pub fn listen(listener: &TcpListener, shared: &Arc<Shared>) {
    for connection in listener.incoming() {
        if shared.stopped.load(Ordering::Relaxed) {
            break;
        }
        let Ok(mut stream) = connection else {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        if shared.connections.fetch_add(1, Ordering::Relaxed) >= MOST_CONNECTIONS {
            shared.connections.fetch_sub(1, Ordering::Relaxed);
            continue;
        }
        let shared = shared.clone();
        std::thread::spawn(move || {
            let _ = stream.set_read_timeout(Some(PATIENCE));
            let _ = stream.set_write_timeout(Some(PATIENCE));
            if let Some(request) = Request::read(&mut stream) {
                handle(&mut stream, request, &shared);
            }
            shared.connections.fetch_sub(1, Ordering::Relaxed);
        });
    }
    let _ = std::fs::remove_dir_all(scan_folder(shared));
}

/// Pages wait here until all of them have arrived.
fn scan_folder(shared: &Shared) -> PathBuf {
    std::env::temp_dir().join(format!("apex-launch-scan-{}", shared.token))
}

impl Shared {
    fn touch(&self) {
        let was_gone =
            self.seen.lock().replace(Instant::now()).is_none_or(|t| t.elapsed() > super::GONE_AFTER);
        if was_gone {
            (self.changed)();
        }
    }

    fn receive(&self, item: Received) {
        self.received.lock().push(item);
        (self.changed)();
    }
}

/// Takes the same time however much of it is right.
fn is_same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0
}

fn handle(stream: &mut TcpStream, mut request: Request, shared: &Shared) {
    let mut parts = request.path.trim_start_matches('/').splitn(2, '/');
    let (token, route) = (parts.next().unwrap_or_default(), parts.next().map(str::to_owned));
    let Some(route) = route.filter(|_| is_same(token, &shared.token)) else {
        return answer(stream, "404 Not Found", "text/plain", b"");
    };
    shared.touch();
    const JSON: &str = "application/json";
    let result = match (&*request.method, &*route) {
        ("GET", "live") => return show_screen(stream, request, shared),
        ("GET", "" | "screen") => {
            let language = if shared.arabic { "ar" } else { "en" };
            let page = if route.is_empty() { PAGE } else { crate::remote::PAGE };
            let page = page
                .replace("{{lang}}", language)
                .replace("{{dir}}", if shared.arabic { "rtl" } else { "ltr" });
            return answer(stream, "200 OK", "text/html; charset=utf-8", page.as_bytes());
        }
        ("GET", "state") => return answer(stream, "200 OK", JSON, state(shared).as_bytes()),
        ("GET", route) if route.starts_with("file/") => return send_file(stream, &request, route, shared),
        ("POST", "file") => receive_file(stream, &mut request, shared),
        ("POST", "text") => receive_text(stream, &mut request, shared),
        ("POST", "scan") => receive_scan(stream, &mut request, shared),
        ("POST", "pdf") => make_pdf(&request, shared),
        _ => return answer(stream, "404 Not Found", "text/plain", b""),
    };
    match result {
        Ok(()) => answer(stream, "200 OK", JSON, b"{}"),
        Err(why) => answer(stream, "400 Bad Request", "text/plain; charset=utf-8", why.as_bytes()),
    }
}

fn show_screen(stream: &mut TcpStream, request: Request, shared: &Shared) {
    let Some(key) = request.key.filter(|_| shared.remote.load(Ordering::Relaxed)) else {
        return answer(stream, "403 Forbidden", "text/plain", b"");
    };
    let number = shared.viewer.fetch_add(1, Ordering::Relaxed) + 1;
    let is_latest = || shared.viewer.load(Ordering::Relaxed) == number;
    shared.is_watched.store(true, Ordering::Relaxed);
    (shared.changed)();
    let goes_on =
        || is_latest() && shared.remote.load(Ordering::Relaxed) && !shared.stopped.load(Ordering::Relaxed);
    crate::remote::serve(stream, &key, request.body, &goes_on, &|| shared.touch());
    if is_latest() {
        shared.is_watched.store(false, Ordering::Relaxed);
        (shared.changed)();
    }
}

fn state(shared: &Shared) -> String {
    let files = shared.offered.lock().clone();
    let files = files.iter().map(|f| {
        let size = std::fs::metadata(f).map_or(0, |m| m.len());
        format!("{{\"name\":{},\"size\":{size}}}", json(&name_of(f)))
    });
    let pc = std::env::var("COMPUTERNAME").unwrap_or_default();
    let files = files.collect::<Vec<_>>().join(",");
    format!(
        "{{\"pc\":{},\"files\":[{files}],\"text\":{},\"screen\":{}}}",
        json(&pc),
        json(&shared.text.lock()),
        shared.remote.load(Ordering::Relaxed)
    )
}

/// First and last byte to send; `None` when the range lies outside.
pub(super) fn part_of(range: Option<(Option<u64>, Option<u64>)>, size: u64) -> Option<(u64, u64)> {
    match range {
        None => Some((0, size)),
        Some((Some(from), to)) => {
            (from < size).then(|| (from, to.map_or(size, |t| (t + 1).min(size)).max(from)))
        }
        Some((None, Some(last))) => (last > 0 && size > 0).then(|| (size.saturating_sub(last), size)),
        Some((None, None)) => None,
    }
}

fn send_file(stream: &mut TcpStream, request: &Request, route: &str, shared: &Shared) {
    // By number, so that no path ever comes from the phone.
    let number: Option<usize> = route.strip_prefix("file/").and_then(|n| n.split('/').next()?.parse().ok());
    let path = number.and_then(|n| shared.offered.lock().get(n).cloned());
    let opened = path.and_then(|p| {
        let file = File::open(&p).ok()?;
        let size = file.metadata().ok().filter(|m| m.is_file())?.len();
        Some((p, file, size))
    });
    let Some((path, mut file, size)) = opened else {
        return answer(stream, "404 Not Found", "text/plain", b"");
    };
    let Some((from, to)) = part_of(request.range, size) else {
        return answer(stream, "416 Range Not Satisfiable", "text/plain", b"");
    };
    let mut more = format!(
        "Accept-Ranges: bytes\r\nContent-Disposition: attachment; filename*=UTF-8''{}\r\n",
        http::encode(&name_of(&path))
    );
    let status = if request.range.is_some() {
        more += &format!("Content-Range: bytes {from}-{}/{size}\r\n", to.saturating_sub(1));
        "206 Partial Content"
    } else {
        "200 OK"
    };
    let head = http::head(status, "application/octet-stream", to - from, &more);
    let mut send = || -> std::io::Result<()> {
        file.seek(SeekFrom::Start(from))?;
        stream.write_all(head.as_bytes())?;
        let (mut left, mut buffer) = (to - from, vec![0; 256 * 1024]);
        while left > 0 && !shared.stopped.load(Ordering::Relaxed) {
            let most = buffer.len().min(usize::try_from(left).unwrap_or(usize::MAX));
            let count = file.read(&mut buffer[..most])?;
            if count == 0 {
                break;
            }
            stream.write_all(&buffer[..count])?;
            left -= count as u64;
            shared.touch();
        }
        stream.flush()
    };
    let _ = send();
}

/// The body, written to `to` as it arrives.
fn body(
    stream: &mut TcpStream,
    request: &mut Request,
    most: u64,
    to: &mut dyn Write,
    shared: &Shared,
) -> Result<(), String> {
    let length = request.length.ok_or("No length")?;
    if length > most {
        return Err("Too large".into());
    }
    let write = |to: &mut dyn Write, data: &[u8]| to.write_all(data).map_err(|e| format!("Not saved: {e}"));
    let first = std::mem::take(&mut request.body);
    let first = &first[..first.len().min(usize::try_from(length).unwrap_or(usize::MAX))];
    write(to, first)?;
    let (mut left, mut buffer) = (length - first.len() as u64, vec![0; 256 * 1024]);
    while left > 0 {
        if shared.stopped.load(Ordering::Relaxed) {
            return Err("Closed on the computer".into());
        }
        let most = buffer.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        let count = stream.read(&mut buffer[..most]).map_err(|e| e.to_string())?;
        if count == 0 {
            return Err("Interrupted".into());
        }
        write(to, &buffer[..count])?;
        left -= count as u64;
        shared.touch();
    }
    Ok(())
}

/// A name from the phone as a name that Windows can use, without any folder.
pub fn safe_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = last
        .chars()
        // Marks that turn text around can make `exe` look like `pdf`.
        .filter(|c| !matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'))
        .map(|c| if c.is_control() || r#"<>:"|?*"#.contains(c) { '_' } else { c })
        .collect();
    let clean = clean.trim_matches([' ', '.']);
    let (stem, extension) = clean.rsplit_once('.').unwrap_or((clean, ""));
    let stem: String = stem.chars().take(120).collect();
    let extension: String = extension.chars().take(20).collect();
    let name = if extension.is_empty() { stem.clone() } else { format!("{stem}.{extension}") };
    let device = name.split('.').next().unwrap_or_default().trim().to_lowercase();
    let is_device = matches!(&*device, "con" | "prn" | "aux" | "nul")
        || (device.len() == 4 && (device.starts_with("com") || device.starts_with("lpt")));
    match () {
        () if name.is_empty() => "file".into(),
        () if is_device => format!("_{name}"),
        () => name,
    }
}

fn free_place(folder: &Path, name: &str) -> PathBuf {
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, ""));
    free_name(folder, stem, extension)
}

/// As browsers do for downloads: Windows then warns before starting programs.
fn mark_as_foreign(path: &Path) {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    let _ = std::fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n");
}

fn receive_file(stream: &mut TcpStream, request: &mut Request, shared: &Shared) -> Result<(), String> {
    let name = safe_name(&request.parameter("name").unwrap_or_default());
    std::fs::create_dir_all(&shared.inbox).map_err(|e| format!("Not saved: {e}"))?;
    // Under another name until it is complete.
    let part = free_name(&shared.inbox, &format!("{name}.{:?}", std::thread::current().id()), "part");
    let mut file =
        File::options().write(true).create_new(true).open(&part).map_err(|e| format!("Not saved: {e}"))?;
    let result = body(stream, request, u64::MAX, &mut file, shared);
    drop(file);
    let place = result.and_then(|()| {
        mark_as_foreign(&part);
        let _alone = shared.received.lock();
        let place = free_place(&shared.inbox, &name);
        std::fs::rename(&part, &place).map_err(|e| format!("Not saved: {e}"))?;
        Ok(place)
    });
    match place {
        Ok(place) => {
            shared.receive(Received::File(place));
            Ok(())
        }
        Err(why) => {
            let _ = std::fs::remove_file(&part);
            Err(why)
        }
    }
}

fn receive_text(stream: &mut TcpStream, request: &mut Request, shared: &Shared) -> Result<(), String> {
    let mut data = Vec::new();
    body(stream, request, LONGEST_TEXT, &mut data, shared)?;
    let text = String::from_utf8_lossy(&data).trim().to_owned();
    if !text.is_empty() {
        shared.receive(Received::Text(text));
    }
    Ok(())
}

/// The folder of one scan, whose name the phone chose.
fn scan_place(request: &Request, shared: &Shared) -> Result<PathBuf, String> {
    let id = request.parameter("scan").unwrap_or_default();
    if id.is_empty() || id.len() > 20 || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Which scan?".into());
    }
    Ok(scan_folder(shared).join(id))
}

fn page_place(folder: &Path, page: usize) -> PathBuf {
    folder.join(format!("{page:04}.jpg"))
}

fn receive_scan(stream: &mut TcpStream, request: &mut Request, shared: &Shared) -> Result<(), String> {
    let folder = scan_place(request, shared)?;
    let page: usize = request.parameter("page").and_then(|p| p.parse().ok()).unwrap_or(MOST_SCANNED);
    if page >= MOST_SCANNED {
        return Err("Too many pages".into());
    }
    let mut data = Vec::new();
    body(stream, request, LARGEST_SCAN, &mut data, shared)?;
    if img2pdf::jpeg(&data).is_none() {
        return Err("Not a picture".into());
    }
    let save =
        std::fs::create_dir_all(&folder).and_then(|()| std::fs::write(page_place(&folder, page), data));
    save.map_err(|e| format!("Not saved: {e}"))
}

fn make_pdf(request: &Request, shared: &Shared) -> Result<(), String> {
    let folder = scan_place(request, shared)?;
    let count: usize = request.parameter("count").and_then(|c| c.parse().ok()).unwrap_or(0);
    let pages: Vec<PathBuf> = (0..count.min(MOST_SCANNED)).map(|p| page_place(&folder, p)).collect();
    if pages.is_empty() || !pages.iter().all(|p| p.is_file()) {
        return Err("Some pages are missing. Send them again".into());
    }
    std::fs::create_dir_all(&shared.inbox).map_err(|e| format!("Not saved: {e}"))?;
    let name = request.parameter("name").filter(|n| !n.trim().is_empty());
    let stamp = crate::os::Moment::now();
    let name = name.map_or_else(|| format!("Scan {}", stamp.stamp()), |n| safe_name(&n));
    let name = name.strip_suffix(".pdf").unwrap_or(&name);
    let place = free_name(&shared.inbox, name, "pdf");
    img2pdf::create(&pages, &place, Paper::A4).map_err(|f| f.message)?;
    let _ = std::fs::remove_dir_all(&folder);
    shared.receive(Received::File(place));
    Ok(())
}
