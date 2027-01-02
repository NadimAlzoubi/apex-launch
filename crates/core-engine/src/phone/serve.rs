//! What the web page on the phone can ask for.

use std::fs::File;
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::files::{self, Work};
use super::http::{self, Request, answer, json};
use super::tls::{Tcp, Wire};
use super::{Asking, Order, Progress, Received, Shared, Thumbnail, edit};
use crate::desk::{free_name, free_place, mark_as_foreign, name_of, safe_name};
use crate::toolbox::img2pdf::{self, Paper};

const PAGE: &str = include_str!("page.html");
/// How both pages give a file to the phone.
const SAVE: (&str, &str) = ("{{save}}", include_str!("save.js"));
/// Where files are changed.
const EDITOR: &str = include_str!("edit/page.html");
const EDITOR_PARTS: [(&str, &str); 8] = [
    ("{{kit}}", include_str!("edit/kit.js")),
    SAVE,
    ("{{text}}", include_str!("edit/text.js")),
    ("{{database}}", include_str!("edit/database.js")),
    ("{{office}}", include_str!("edit/office.js")),
    ("{{word}}", include_str!("edit/word.js")),
    ("{{sheet}}", include_str!("edit/sheet.js")),
    ("{{slides}}", include_str!("edit/slides.js")),
];
/// What everybody sees who has not shown a secret.
const DOOR: &str = include_str!("door.html");
const ICON: &[u8] = include_bytes!("icon.png");
const MOST_CONNECTIONS: usize = 96;
/// From one address, without a secret. Browsers open six at once.
const MOST_STRANGERS: usize = 12;
/// For everything before the secret is known to be right.
const HEAD_PATIENCE: Duration = Duration::from_secs(8);
/// How long somebody at the PC may think about a phone. Phones give up after
/// a minute.
const ANSWER_PATIENCE: Duration = Duration::from_secs(50);
/// Wrong passwords or refusals, until the code is good for nothing.
const MOST_MISSES: u32 = 5;
const LONGEST_TEXT: u64 = 1024 * 1024;
const LONGEST_ADDRESS: u64 = 16 * 1024;
const LARGEST_SCAN: u64 = 40 * 1024 * 1024;
const MOST_SCANNED: usize = 300;
/// Phones pause while the screen is off.
const PATIENCE: Duration = Duration::from_secs(45);
/// Windows goes to sleep in the middle of a film unless it hears from us.
const STAY_AWAKE: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    /// Seen the code, and nothing more: may only ask to come in.
    Invited,
    /// Came in with the code and a password, or was let in at the PC.
    Admitted,
    Trusted,
}

/// One request, and by which way it came in.
struct Visit<'a> {
    shared: &'a Arc<Shared>,
    /// Of the door.
    stopped: &'a AtomicBool,
    way: Way,
    /// The address of this PC that the phone used.
    address: Ipv4Addr,
    secret: String,
}

impl Visit<'_> {
    fn is_allowed(&self) -> bool {
        let shared = self.shared;
        if self.stopped.load(Ordering::Relaxed) {
            return false;
        }
        let session = shared.session.lock();
        match self.way {
            Way::Trusted => {
                drop(session);
                shared.open_at.lock().contains(&self.address) && shared.trust.admits(&self.secret)
            }
            Way::Invited => {
                session.as_ref().is_some_and(|s| !s.is_shut && is_same(&self.secret, &s.code.secret))
            }
            Way::Admitted => session.as_ref().is_some_and(|s| {
                (!s.is_shut || shared.host.may_control())
                    && s.passes.iter().any(|pass| is_same(&self.secret, pass))
            }),
        }
    }

    fn touch(&self) {
        let now = Instant::now();
        if self.way != Way::Trusted
            && let Some(session) = &mut *self.shared.session.lock()
        {
            session.used = now;
        }
        if self.way == Way::Invited {
            return;
        }
        let was_gone = self.shared.seen.lock().replace(now).is_none_or(|t| t.elapsed() > super::GONE_AFTER);
        if was_gone {
            self.shared.host.changed();
        }
    }
}

/// `only` is the address that a code is for; without it, the door is for
/// trusted phones.
pub fn listen(
    listener: &TcpListener,
    shared: &Arc<Shared>,
    stopped: &Arc<AtomicBool>,
    only: Option<Ipv4Addr>,
) {
    let way = if only.is_none() { Way::Trusted } else { Way::Admitted };
    for connection in listener.incoming() {
        if stopped.load(Ordering::Relaxed) {
            break;
        }
        let Ok(stream) = connection else {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        let Ok(SocketAddr::V4(place)) = stream.local_addr() else { continue };
        let address = *place.ip();
        // Every door is at all addresses, also at those of other networks.
        if only.map_or_else(|| !shared.open_at.lock().contains(&address), |only| only != address) {
            continue;
        }
        let Some(slot) = Slot::take(shared, &stream) else { continue };
        let (shared, stopped) = (shared.clone(), stopped.clone());
        std::thread::spawn(move || {
            let _ = stream.set_read_timeout(Some(HEAD_PATIENCE));
            let _ = stream.set_write_timeout(Some(HEAD_PATIENCE));
            let until = Instant::now() + HEAD_PATIENCE;
            // The first byte of every encrypted connection.
            let mut first = [0];
            let is_encrypted = matches!(stream.peek(&mut first), Ok(1)) && first == [0x16];
            let mut tcp = Tcp { stream, until: Some(until) };
            if !is_encrypted {
                if let Some(request) = Request::read(&mut tcp, until) {
                    show_door(&mut tcp, &request, &shared);
                }
                return;
            }
            let Some(mut wire) = shared.identity.accept(tcp) else { return };
            if let Some(request) = Request::read(&mut wire, until) {
                let mut visit =
                    Visit { shared: &shared, stopped: &stopped, way, address, secret: String::new() };
                handle(&mut wire, request, &mut visit, slot);
                let _ = wire.shutdown();
            }
        });
    }
}

/// The place of one connection among those that are open at the same time.
struct Slot {
    shared: Arc<Shared>,
    /// Until it has shown a secret, so that nobody can keep phones out by
    /// connecting and waiting.
    stranger: Option<IpAddr>,
}

impl Slot {
    fn take(shared: &Arc<Shared>, stream: &TcpStream) -> Option<Self> {
        let from = stream.peer_addr().ok()?.ip();
        let mut strangers = shared.strangers.lock();
        let count = strangers.entry(from).or_default();
        if *count >= MOST_STRANGERS || shared.connections.load(Ordering::Relaxed) >= MOST_CONNECTIONS {
            if *count == 0 {
                strangers.remove(&from);
            }
            return None;
        }
        *count += 1;
        shared.connections.fetch_add(1, Ordering::Relaxed);
        Some(Self { shared: shared.clone(), stranger: Some(from) })
    }

    fn is_known(&mut self) {
        let Some(from) = self.stranger.take() else { return };
        let mut strangers = self.shared.strangers.lock();
        if let Some(count) = strangers.get_mut(&from) {
            *count -= 1;
            if *count == 0 {
                strangers.remove(&from);
            }
        }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.is_known();
        self.shared.connections.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Shared {
    fn receive(&self, item: Received) {
        self.received.lock().push(item);
        self.host.changed();
    }
}

/// Takes the same time however much of it is right.
fn is_same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0
}

/// The page in front of everything. It is the same for all, and the only thing
/// that is ever sent without encryption.
fn show_door(stream: &mut impl Write, request: &Request, shared: &Shared) {
    if request.method != "GET" {
        return answer(stream, "404 Not Found", "text/plain", b"");
    }
    if request.path == "/hello" {
        return answer(stream, "200 OK", "text/plain", b"");
    }
    let name = super::trust::local_name().unwrap_or_default();
    let page = in_language(DOOR, shared).replace("{{name}}", &name);
    http::answer_page(stream, "200 OK", HTML, page.as_bytes(), "'self' http: https:");
}

const HTML: &str = "text/html; charset=utf-8";

fn in_language(page: &str, shared: &Shared) -> String {
    let is_arabic = shared.arabic.load(Ordering::Relaxed);
    page.replace("{{lang}}", if is_arabic { "ar" } else { "en" })
        .replace("{{dir}}", if is_arabic { "rtl" } else { "ltr" })
}

/// Ask to come in: with the password, or by asking at the PC when there is none.
fn enter(stream: &mut Wire, request: &mut Request, visit: &Visit) -> Result<String, String> {
    const OVER: &str = "This code is no longer valid";
    let shared = visit.shared;
    if shared.trust.has_password() {
        let mut password = Vec::new();
        body(stream, request, super::trust::LONGEST_PASSWORD as u64, &mut password, visit)?;
        let _one_by_one = shared.entering.lock();
        if !visit.is_allowed() {
            return Err(OVER.into());
        }
        if !std::str::from_utf8(&password).is_ok_and(|p| shared.trust.is_password(p)) {
            return Err(miss(visit, "Wrong password", "Somebody tried too many wrong passwords"));
        }
    } else {
        let name = super::trust::clean(&request.parameter("name").unwrap_or_default());
        let check = check_in(request)?;
        if let Err(why) = ask_about(&name, &check, false, stream, visit) {
            if why != REFUSED {
                return Err(why);
            }
            return Err(miss(visit, REFUSED, "You refused several phones"));
        }
    }
    let pass = super::secret()?;
    match &mut *shared.session.lock() {
        Some(session) if !session.is_shut && is_same(&session.code.secret, &visit.secret) => {
            session.passes.push(pass.clone());
        }
        _ => return Err(OVER.into()),
    }
    shared.host.changed();
    Ok(format!("{{\"path\":{}}}", json(&format!("/{pass}/"))))
}

/// Not let in. After a few times the code is closed, for the reason `why`.
fn miss(visit: &Visit, answer: &str, why: &str) -> String {
    let mut session = visit.shared.session.lock();
    let Some(s) = session.as_mut().filter(|s| is_same(&s.code.secret, &visit.secret)) else {
        return answer.into();
    };
    s.misses += 1;
    if s.misses < MOST_MISSES {
        return answer.into();
    }
    *session = None;
    drop(session);
    *visit.shared.closed.lock() = Some(why.into());
    visit.shared.host.changed();
    "Too many tries. Make a new code on the computer".into()
}

/// The digits that the phone shows while it waits.
fn check_in(request: &Request) -> Result<String, String> {
    let check = request.parameter("check").unwrap_or_default();
    if check.len() != 3 || !check.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Load this page again".into());
    }
    Ok(check)
}

fn handle(stream: &mut Wire, mut request: Request, visit: &mut Visit, mut slot: Slot) {
    let mut parts = request.path.trim_start_matches('/').splitn(2, '/');
    let (secret, route) = (parts.next().unwrap_or_default(), parts.next().map(str::to_owned));
    secret.clone_into(&mut visit.secret);
    if visit.way == Way::Admitted
        && let Some(route @ ("door" | "enter")) = route.as_deref()
    {
        visit.way = Way::Invited;
        if !visit.is_allowed() {
            return answer(stream, "404 Not Found", "text/plain", b"");
        }
        // Still a stranger, but one that is waited for.
        stream.get_mut().until = Some(Instant::now() + ANSWER_PATIENCE + HEAD_PATIENCE);
        let result = match (&*request.method, route) {
            ("GET", "door") => {
                let need = if visit.shared.trust.has_password() { "password" } else { "yes" };
                Ok(format!("{{\"need\":\"{need}\"}}"))
            }
            ("POST", "enter") => enter(stream, &mut request, visit),
            _ => Err("Which way?".into()),
        };
        return reply(stream, result);
    }
    // Without a secret, or with an old one in the address of a page.
    let is_page = secret == "hello" || matches!(route.as_deref(), None | Some("" | "screen" | "edit"));
    let Some(route) = route.filter(|_| visit.is_allowed()) else {
        return if is_page {
            show_door(stream, &request, visit.shared)
        } else {
            answer(stream, "404 Not Found", "text/plain", b"")
        };
    };
    slot.is_known();
    stream.get_mut().until = None;
    let _ = stream.get_ref().stream.set_read_timeout(Some(PATIENCE));
    let _ = stream.get_ref().stream.set_write_timeout(Some(PATIENCE));
    visit.touch();
    let shared = visit.shared;
    let done = |result: Result<(), String>| result.map(|()| "{}".to_owned());
    let result = match (&*request.method, &*route) {
        ("GET", "live") => return show_screen(stream, request, visit),
        ("GET", "" | "screen") => {
            let page = if route.is_empty() { PAGE } else { crate::remote::PAGE };
            let page = in_language(page, shared).replace(SAVE.0, SAVE.1);
            return answer(stream, "200 OK", HTML, page.as_bytes());
        }
        ("GET", "edit") => {
            let page =
                EDITOR_PARTS.iter().fold(EDITOR.to_owned(), |page, (mark, part)| page.replace(mark, part));
            return answer(stream, "200 OK", HTML, in_language(&page, shared).as_bytes());
        }
        ("GET", "icon.png") => return answer(stream, "200 OK", "image/png", ICON),
        ("GET", "state") => Ok(state(visit)),
        ("GET", "find") => files::find(&request, shared),
        ("GET", "places") => files::places(shared),
        ("GET", "folder") => files::folder(&request, shared),
        ("GET", "count") => files::count(&request, shared),
        ("GET", "jobs") => Ok(files::jobs(shared)),
        ("GET", "zip") => match files::zip(&request, shared, &|| visit.is_allowed()) {
            Ok((name, zip)) => return send_zip(stream, &name, &zip, visit),
            Err(why) => Err(why),
        },
        ("GET", "downloads") => downloads(shared),
        ("GET", route) if route.starts_with("file/") => {
            // By number, so that no path ever comes from the phone.
            let path = number_in(route).and_then(|n| shared.offered.lock().get(n as usize).cloned());
            return send_file(stream, &request, path, None, visit);
        }
        ("GET", route) if route.contains('/') => {
            let path = files::by_number(shared, number_in(route));
            let Some(path) = path else { return answer(stream, "404 Not Found", "text/plain", b"") };
            match route.split('/').next().unwrap_or_default() {
                "found" => return send_file(stream, &request, Some(path), None, visit),
                "watch" => {
                    let kind = media_type(&path);
                    return send_file(stream, &request, kind.and(Some(path)), kind, visit);
                }
                "thumb" => match shared.host.thumbnail(&path).and_then(|t| picture(t, 78)) {
                    Some((kind, data)) => return http::answer_to_keep(stream, kind, &data),
                    None => return answer(stream, "404 Not Found", "text/plain", b""),
                },
                "subtitle" => {
                    let text = files::web_subtitles(&path).unwrap_or_default();
                    return answer(stream, "200 OK", "text/vtt; charset=utf-8", text.as_bytes());
                }
                "words" => files::text(&path),
                "facts" => edit::facts(&path, shared),
                "plain" => edit::text(&path, shared),
                "tables" => edit::tables(&path, shared),
                "rows" => edit::page(&request, &path, shared),
                "value" => edit::value(&request, &path, shared),
                "bytes" => match edit::bytes(&request, &path, shared) {
                    Ok((kind, data)) => {
                        return answer(stream, "200 OK", kind.unwrap_or("application/octet-stream"), &data);
                    }
                    Err(why) => Err(why),
                },
                "export" => match edit::export(&request, &path, shared) {
                    Ok(place) => {
                        send_file(stream, &request, Some(place.clone()), None, visit);
                        let _ = place.parent().map(std::fs::remove_dir_all);
                        return;
                    }
                    Err(why) => Err(why),
                },
                "subtitles" => files::subtitles(&path, shared),
                "pages" => pages(&path, shared),
                "page" => match page(route, &request, &path, shared) {
                    Ok((kind, data)) => return http::answer_to_keep(stream, kind, &data),
                    Err(why) => Err(why),
                },
                _ => return answer(stream, "404 Not Found", "text/plain", b""),
            }
        }
        ("POST", route) if route.contains('/') => change(stream, route, &mut request, visit),
        ("POST", "new") => edit::create(&request, shared),
        ("POST", "trust") => trust(stream, &request, visit),
        ("POST", "download") => done(order_download(stream, &mut request, visit)),
        ("POST", "file") => done(receive_file(stream, &mut request, visit)),
        ("POST", "text") => done(receive_text(stream, &mut request, visit)),
        ("POST", "scan") => done(receive_scan(stream, &mut request, visit)),
        ("POST", "pdf") => done(make_pdf(&request, shared)),
        ("POST", "make") => done(files::make_folder(&request, shared)),
        ("POST", "rename") => done(files::rename(&request, shared)),
        ("POST", "open") => done(files::open(&request, shared)),
        ("POST", "copy") => files::begin(Work::Copy, &request, shared),
        ("POST", "move") => files::begin(Work::Move, &request, shared),
        ("POST", "delete") => files::begin(Work::Delete, &request, shared),
        ("POST", "stop") => done(files::stop(&request, shared)),
        _ => return answer(stream, "404 Not Found", "text/plain", b""),
    };
    reply(stream, result);
}

fn reply(stream: &mut Wire, result: Result<String, String>) {
    match result {
        Ok(text) => answer(stream, "200 OK", "application/json", text.as_bytes()),
        Err(why) => answer(stream, "400 Bad Request", "text/plain; charset=utf-8", why.as_bytes()),
    }
}

/// `save/12`: something that is done to one file, with what belongs to it.
fn change(stream: &mut Wire, route: &str, request: &mut Request, visit: &Visit) -> Result<String, String> {
    let shared = visit.shared;
    let what = route.split('/').next().unwrap_or_default();
    let path = files::by_number(shared, number_in(route)).ok_or("It does not exist any more")?;
    let is_text = what == "write";
    let is_whole = is_text || what == "save";
    let most = if is_whole { edit::room_for(request, &path, shared, is_text)? } else { edit::LONGEST_CHANGE };
    let mut data = Vec::new();
    body(stream, request, most, &mut data, visit)?;
    if is_whole {
        edit::save(request, &path, data, shared, is_text)
    } else {
        edit::change(what, request, &path, data, shared)
    }
}

/// The number in `found/12/name`.
fn number_in(route: &str) -> Option<u64> {
    route.split('/').nth(1)?.parse().ok()
}

const REFUSED: &str = "Not allowed on the computer";

/// Wait until somebody at the PC has said yes: to this visit, or to `is_lasting`
/// trust.
fn ask_about(name: &str, check: &str, is_lasting: bool, stream: &Wire, visit: &Visit) -> Result<(), String> {
    let shared = visit.shared;
    if shared.is_watched.load(Ordering::Relaxed) {
        return Err("End the screen control first".into());
    }
    let since = Instant::now();
    {
        let mut asking = shared.asking.lock();
        if asking.is_some() {
            return Err("Another phone is waiting for an answer".into());
        }
        *asking = Some(Asking { name: name.into(), is_lasting, check: check.into(), since, answer: None });
    }
    shared.host.changed();
    let tcp = &stream.get_ref().stream;
    let _ = tcp.set_read_timeout(Some(Duration::from_millis(200)));
    let answer = loop {
        // Nothing more comes from the phone but its farewell.
        let is_gone = match tcp.peek(&mut [0]) {
            Ok(_) => true,
            Err(e) => !matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut),
        };
        let answer = shared.asking.lock().as_ref().and_then(|a| a.answer);
        if answer.is_some() || is_gone || !visit.is_allowed() || since.elapsed() > ANSWER_PATIENCE {
            break answer.filter(|_| !is_gone);
        }
        visit.touch();
    };
    *shared.asking.lock() = None;
    shared.host.changed();
    match answer {
        Some(true) => Ok(()),
        Some(false) => Err(REFUSED.into()),
        None => Err("Nobody answered on the computer".into()),
    }
}

/// Make this phone a trusted one, and tell where it finds the page from now on.
fn trust(stream: &Wire, request: &Request, visit: &Visit) -> Result<String, String> {
    let shared = visit.shared;
    const SWITCH: &str = "Switch on trusted phones on the computer first";
    if !may_be_trusted(visit) {
        return Err(SWITCH.into());
    }
    let name = super::trust::clean(&request.parameter("name").unwrap_or_default());
    ask_about(&name, &check_in(request)?, true, stream, visit)?;
    if !may_be_trusted(visit) {
        return Err(SWITCH.into());
    }
    let secret = shared.trust.add(&name)?;
    shared.update_door(shared);
    let port = shared.door.lock().as_ref().map(|d| d.place.port());
    let Some(port) = port.filter(|_| shared.open_at.lock().contains(&visit.address)) else {
        shared.trust.take_back(&secret)?;
        let why = shared.trouble.lock().clone();
        return Err(why.unwrap_or_else(|| "The connection could not be opened".into()));
    };
    shared.host.changed();
    // It goes on with the name or address by which it has found this PC.
    Ok(format!("{{\"path\":{},\"port\":{port}}}", json(&format!("/{secret}/"))))
}

fn may_be_trusted(visit: &Visit) -> bool {
    let trust = &visit.shared.trust;
    visit.way != Way::Trusted
        && trust.has_networks()
        && trust.network(visit.address).is_some_and(|n| trust.allows(&n))
}

/// JPEG, or PNG when something shines through.
fn picture(small: Thumbnail, quality: u8) -> Option<(&'static str, Vec<u8>)> {
    use image::{DynamicImage, ImageFormat, RgbaImage, codecs::jpeg::JpegEncoder};
    let is_solid = small.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255);
    let picture = DynamicImage::ImageRgba8(RgbaImage::from_raw(small.width, small.height, small.rgba)?);
    let mut data = std::io::Cursor::new(Vec::new());
    if is_solid {
        picture.to_rgb8().write_with_encoder(JpegEncoder::new_with_quality(&mut data, quality)).ok()?;
        return Some(("image/jpeg", data.into_inner()));
    }
    picture.write_to(&mut data, ImageFormat::Png).ok()?;
    Some(("image/png", data.into_inner()))
}

/// How many pages a PDF file has, and their shapes.
#[cfg(feature = "tool-pdf")]
fn pages(path: &Path, shared: &Shared) -> Result<String, String> {
    const MOST: u32 = 3000;
    let pdf = open_pdf(path, shared)?;
    let shapes = (0..pdf.count().min(MOST)).map(|page| {
        let (width, height) = pdf.size(page);
        format!("{:.3}", height / width.max(1.0))
    });
    Ok(format!("[{}]", shapes.collect::<Vec<_>>().join(",")))
}

#[cfg(not(feature = "tool-pdf"))]
fn pages(_: &Path, _: &Shared) -> Result<String, String> {
    Err("Not available".into())
}

/// `page/12/3/…?w=900`: the third page with this width.
#[cfg(feature = "tool-pdf")]
fn page(
    route: &str,
    request: &Request,
    path: &Path,
    shared: &Shared,
) -> Result<(&'static str, Vec<u8>), String> {
    let page = route.split('/').nth(2).and_then(|n| n.parse().ok()).ok_or("Which page?")?;
    let width = request.parameter("w").and_then(|w| w.parse().ok()).unwrap_or(1000u32);
    let image = open_pdf(path, shared)?.page(page, width.clamp(100, 3000))?;
    let (width, height) = image.dimensions();
    picture(Thumbnail { width, height, rgba: image.into_raw() }, 85).ok_or_else(|| "Not available".into())
}

#[cfg(not(feature = "tool-pdf"))]
fn page(_: &str, _: &Request, _: &Path, _: &Shared) -> Result<(&'static str, Vec<u8>), String> {
    Err("Not available".into())
}

/// Kept until another one is opened, since every page is asked for alone.
#[cfg(feature = "tool-pdf")]
fn open_pdf(path: &Path, shared: &Shared) -> Result<Arc<crate::desk::pdf::render::Renderer>, String> {
    const LARGEST: u64 = 400 * 1024 * 1024;
    let facts = std::fs::metadata(path).map_err(|_| "It does not exist any more")?;
    let changed = facts.modified().ok();
    let mut open = shared.pdf.lock();
    if let Some(pdf) = open.as_ref().filter(|p| p.path == path && p.changed == changed) {
        return Ok(pdf.pages.clone());
    }
    if facts.len() > LARGEST {
        return Err("Too large".into());
    }
    let pages = Arc::new(crate::desk::pdf::render::Renderer::open(path)?);
    *open = Some(super::OpenPdf { path: path.into(), changed, pages: pages.clone() });
    Ok(pages)
}

fn send_zip(stream: &mut Wire, name: &str, zip: &super::zip::Zip, visit: &Visit) {
    let more = format!("Content-Disposition: attachment; filename*=UTF-8''{}\r\n", http::encode(name));
    let head = http::head("200 OK", "application/zip", zip.length(), &more);
    let mut out = std::io::BufWriter::with_capacity(256 * 1024, stream);
    let mut last: Option<Instant> = None;
    let mut goes_on = || {
        if last.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
            last = Some(Instant::now());
            crate::os::stay_awake();
            visit.touch();
        }
        visit.is_allowed()
    };
    // Cut short, the phone sees from the length that something is missing.
    let _ = out.write_all(head.as_bytes()).and_then(|()| zip.write(&mut out, &mut goes_on));
}

/// What a phone may show in the page instead of saving it. No SVG, which can
/// contain a program.
pub(super) fn media_type(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match &*extension {
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "avi" => "video/x-msvideo",
        "wmv" => "video/x-ms-wmv",
        "mpg" | "mpeg" => "video/mpeg",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "ogg" => "audio/ogg",
        "opus" => "audio/ogg; codecs=opus",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "heic" => "image/heic",
        "bmp" => "image/bmp",
        _ => return None,
    })
}

fn downloads(shared: &Shared) -> Result<String, String> {
    let list = shared.host.downloads().ok_or("Not available")?;
    let list = list.iter().map(|d| {
        let (state, why) = match &d.progress {
            Progress::Active => ("active", ""),
            Progress::Paused => ("paused", ""),
            Progress::Finished => ("finished", ""),
            Progress::Failed(why) => ("failed", &**why),
        };
        format!(
            "{{\"id\":{},\"name\":{},\"state\":\"{state}\",\"why\":{},\"done\":{},\"size\":{},\"speed\":{}}}",
            d.id,
            json(&d.name),
            json(why),
            d.done,
            d.size.map_or("null".into(), |s| s.to_string()),
            d.speed
        )
    });
    Ok(format!("[{}]", list.collect::<Vec<_>>().join(",")))
}

/// `start` with an address in the body; `pause` or `resume` with a number.
fn order_download(stream: &mut Wire, request: &mut Request, visit: &Visit) -> Result<(), String> {
    let number = request.parameter("id").and_then(|id| id.parse().ok());
    let order = match (request.parameter("do").as_deref(), number) {
        (Some("start"), _) => {
            let mut data = Vec::new();
            body(stream, request, LONGEST_ADDRESS, &mut data, visit)?;
            Order::Start(String::from_utf8_lossy(&data).trim().to_owned())
        }
        (Some("pause"), Some(id)) => Order::Pause(id),
        (Some("resume"), Some(id)) => Order::Resume(id),
        _ => return Err("Which download?".into()),
    };
    visit.shared.host.download(order)
}

fn show_screen(stream: &mut Wire, request: Request, visit: &Visit) {
    let shared = visit.shared;
    let Some(key) = request.key.filter(|_| shared.host.may_control()) else {
        return answer(stream, "403 Forbidden", "text/plain", b"");
    };
    let number = shared.viewer.fetch_add(1, Ordering::Relaxed) + 1;
    let is_latest = || shared.viewer.load(Ordering::Relaxed) == number;
    shared.is_watched.store(true, Ordering::Relaxed);
    shared.host.changed();
    let goes_on = || is_latest() && shared.host.may_control() && visit.is_allowed();
    crate::remote::serve(stream, &key, request.body, &goes_on, &|| visit.touch());
    if is_latest() {
        shared.is_watched.store(false, Ordering::Relaxed);
        shared.host.changed();
    }
}

fn state(visit: &Visit) -> String {
    let shared = visit.shared;
    let files = shared.offered.lock().clone();
    let files = files.iter().map(|f| {
        let size = std::fs::metadata(f).map_or(0, |m| m.len());
        format!("{{\"name\":{},\"size\":{size}}}", json(&name_of(f)))
    });
    let pc = std::env::var("COMPUTERNAME").unwrap_or_default();
    let files = files.collect::<Vec<_>>().join(",");
    format!(
        "{{\"pc\":{},\"files\":[{files}],\"text\":{},\"screen\":{},\"search\":{},\"browse\":{},\"change\":{},\"downloads\":{},\"trust\":{}}}",
        json(&pc),
        json(&shared.text.lock()),
        shared.host.may_control(),
        shared.host.may_search(),
        shared.host.may_browse(),
        shared.host.may_browse() && shared.host.may_change(),
        shared.host.has_downloads(),
        may_be_trusted(visit),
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

/// `kind` is for what the page shows itself; everything else is saved.
fn send_file(stream: &mut Wire, request: &Request, path: Option<PathBuf>, kind: Option<&str>, visit: &Visit) {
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
        "Accept-Ranges: bytes\r\nContent-Disposition: {}; filename*=UTF-8''{}\r\n",
        if kind.is_some() { "inline" } else { "attachment" },
        http::encode(&name_of(&path))
    );
    let status = if request.range.is_some() {
        more += &format!("Content-Range: bytes {from}-{}/{size}\r\n", to.saturating_sub(1));
        "206 Partial Content"
    } else {
        "200 OK"
    };
    let head = http::head(status, kind.unwrap_or("application/octet-stream"), to - from, &more);
    let mut send = || -> std::io::Result<()> {
        file.seek(SeekFrom::Start(from))?;
        stream.write_all(head.as_bytes())?;
        let (mut left, mut buffer) = (to - from, vec![0; 256 * 1024]);
        let mut awake: Option<Instant> = None;
        while left > 0 && visit.is_allowed() {
            if awake.is_none_or(|t| t.elapsed() > STAY_AWAKE) {
                awake = Some(Instant::now());
                crate::os::stay_awake();
            }
            let most = buffer.len().min(usize::try_from(left).unwrap_or(usize::MAX));
            let count = file.read(&mut buffer[..most])?;
            if count == 0 {
                break;
            }
            stream.write_all(&buffer[..count])?;
            left -= count as u64;
            visit.touch();
        }
        stream.flush()
    };
    let _ = send();
}

/// The body, written to `to` as it arrives.
fn body(
    stream: &mut Wire,
    request: &mut Request,
    most: u64,
    to: &mut dyn Write,
    visit: &Visit,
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
        if !visit.is_allowed() {
            return Err("Closed on the computer".into());
        }
        let most = buffer.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        let count = stream.read(&mut buffer[..most]).map_err(|e| e.to_string())?;
        if count == 0 {
            return Err("Interrupted".into());
        }
        write(to, &buffer[..count])?;
        left -= count as u64;
        visit.touch();
    }
    Ok(())
}

fn receive_file(stream: &mut Wire, request: &mut Request, visit: &Visit) -> Result<(), String> {
    let shared = visit.shared;
    let name = safe_name(&request.parameter("name").unwrap_or_default());
    let folder = if request.parameter("to").is_some() {
        let folder = files::target(request, shared)?;
        files::guard_place(&folder.join(&name), shared)?;
        folder
    } else {
        std::fs::create_dir_all(&shared.inbox).map_err(|e| format!("Not saved: {e}"))?;
        shared.inbox.clone()
    };
    // Under another name until it is complete.
    let part = free_name(&folder, &format!("{name}.{:?}", std::thread::current().id()), "part");
    let mut file =
        File::options().write(true).create_new(true).open(&part).map_err(|e| format!("Not saved: {e}"))?;
    let result = body(stream, request, u64::MAX, &mut file, visit);
    drop(file);
    let place = result.and_then(|()| {
        mark_as_foreign(&part);
        let _alone = shared.received.lock();
        let place = free_place(&folder, &name);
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

fn receive_text(stream: &mut Wire, request: &mut Request, visit: &Visit) -> Result<(), String> {
    let shared = visit.shared;
    let mut data = Vec::new();
    body(stream, request, LONGEST_TEXT, &mut data, visit)?;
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
    Ok(shared.scans.join(id))
}

fn page_place(folder: &Path, page: usize) -> PathBuf {
    folder.join(format!("{page:04}.jpg"))
}

fn receive_scan(stream: &mut Wire, request: &mut Request, visit: &Visit) -> Result<(), String> {
    let shared = visit.shared;
    let folder = scan_place(request, shared)?;
    let page: usize = request.parameter("page").and_then(|p| p.parse().ok()).unwrap_or(MOST_SCANNED);
    if page >= MOST_SCANNED {
        return Err("Too many pages".into());
    }
    let mut data = Vec::new();
    body(stream, request, LARGEST_SCAN, &mut data, visit)?;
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
