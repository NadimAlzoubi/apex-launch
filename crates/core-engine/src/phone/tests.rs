use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::path::Path;

use super::serve::part_of;
use super::tls::{Tcp, Wire};
use super::*;
use crate::desk::safe_name;

/// A program with some indexed files.
#[derive(Default)]
struct Program {
    files: Vec<PathBuf>,
    may_search: Arc<AtomicBool>,
    may_browse: Arc<AtomicBool>,
    may_change: Arc<AtomicBool>,
    may_control: Arc<AtomicBool>,
    places: Vec<(&'static str, PathBuf)>,
    orders: Arc<Mutex<Vec<Order>>>,
}

impl Host for Program {
    fn may_search(&self) -> bool {
        self.may_search.load(Ordering::Relaxed)
    }

    fn may_browse(&self) -> bool {
        self.may_browse.load(Ordering::Relaxed)
    }

    fn may_change(&self) -> bool {
        self.may_change.load(Ordering::Relaxed)
    }

    fn may_control(&self) -> bool {
        self.may_control.load(Ordering::Relaxed)
    }

    fn places(&self) -> Vec<(&'static str, PathBuf)> {
        self.places.clone()
    }

    fn find(&self, text: &str, _: usize) -> Vec<PathBuf> {
        self.files.iter().filter(|f| f.to_string_lossy().contains(text)).cloned().collect()
    }

    fn look(&self, query: Query, again: bool) -> Result<Looked, String> {
        assert_eq!(query.text, "video: size:5-1152921504606846976 date:7d film");
        Ok(Looked { paths: self.files.clone(), is_running: !again, seen: 3, problem: None })
    }

    fn thumbnail(&self, path: &Path) -> Option<Thumbnail> {
        let alpha = if path.extension()? == "png" { 0 } else { 255 };
        Some(Thumbnail { width: 2, height: 1, rgba: [1, 2, 3, alpha].repeat(2) })
    }

    fn has_downloads(&self) -> bool {
        true
    }

    fn downloads(&self) -> Option<Vec<Loading>> {
        let failed = Progress::Failed("The \"file\" is gone".into());
        let of = |id, progress| Loading { id, name: "a.zip".into(), progress, done: 5, size: None, speed: 7 };
        Some(vec![of(2, failed), of(1, Progress::Active)])
    }

    fn download(&self, order: Order) -> Result<(), String> {
        self.orders.lock().push(order);
        Ok(())
    }
}

fn quiet() -> Box<dyn Host> {
    Box::new(Program::default())
}

fn home() -> Network {
    Network { id: "{1}".into(), name: "Home".into() }
}

/// Knows this PC only by its loopback address.
fn trust_in(folder: &Path) -> Trust {
    Trust::with_networks(folder.join("phones.toml"), 0, || vec![(Ipv4Addr::LOCALHOST, home())])
}

fn start_with(folder: &Path, host: Box<dyn Host>) -> Phone {
    let phone = Phone::new(folder.join("in"), false, trust_in(folder), host).unwrap();
    phone.open(Ipv4Addr::LOCALHOST).unwrap();
    phone
}

fn start(folder: &Path) -> Phone {
    start_with(folder, quiet())
}

/// As a browser after its warning.
fn connect_to(place: SocketAddr) -> Option<Wire> {
    use schannel::schannel_cred::{Direction, SchannelCred};
    let stream = TcpStream::connect_timeout(&place, Duration::from_secs(5)).ok()?;
    let mut builder = schannel::tls_stream::Builder::new();
    builder.domain("rustydash.local").verify_callback(|_| Ok(()));
    let side = SchannelCred::builder().acquire(Direction::Outbound).ok()?;
    builder.connect(side, Tcp { stream, until: None }).ok()
}

fn connect(phone: &Phone) -> Wire {
    connect_to(phone.code().unwrap().place).unwrap()
}

/// The secret of a phone that was let in.
fn pass(phone: &Phone) -> String {
    const PASS: &str = "letinbefore22222";
    let mut session = phone.shared.session.lock();
    let passes = &mut session.as_mut().unwrap().passes;
    if passes.is_empty() {
        passes.push(PASS.into());
    }
    passes[0].clone()
}

fn ask_at(place: SocketAddr, request: &str, body: &[u8]) -> Option<(String, Vec<u8>)> {
    talk(connect_to(place)?, request, body)
}

fn talk(mut stream: impl Read + Write, request: &str, body: &[u8]) -> Option<(String, Vec<u8>)> {
    stream.write_all(request.as_bytes()).ok()?;
    stream.write_all(body).ok()?;
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).ok()?;
    let end = answer.windows(4).position(|w| w == b"\r\n\r\n")?;
    Some((String::from_utf8(answer[..end].to_vec()).unwrap(), answer[end + 4..].to_vec()))
}

/// As a phone that came in with the code.
fn ask(phone: &Phone, request: &str, body: &[u8]) -> (String, Vec<u8>) {
    let code = phone.code().unwrap();
    ask_at(code.place, &request.replace("{t}", &pass(phone)), body).unwrap()
}

fn get(phone: &Phone, target: &str) -> (String, String) {
    let (head, body) = ask(phone, &format!("GET /{{t}}/{target} HTTP/1.1\r\n\r\n"), b"");
    (head, String::from_utf8_lossy(&body).into_owned())
}

fn post(phone: &Phone, target: &str, body: &[u8]) -> String {
    ask(phone, &format!("POST /{{t}}/{target} HTTP/1.1\r\nContent-Length: {}\r\n\r\n", body.len()), body).0
}

#[test]
fn nothing_without_the_secret() {
    let dir = tempfile::tempdir().unwrap();
    let phone = start(dir.path());
    let code = phone.code().unwrap();
    let pass = pass(&phone);
    for path in [
        "/wrong/state",
        "/{t}/other",
        "/{t}/file/0",
        "/{t}/file/../x",
        "/{i}/state",
        "/{i}/file/0",
        "/{i}/places",
        "/{i}/live",
        "/aaaaaaaaaaaaaaaa/door",
        "/{t}/door",
    ] {
        let target = path.replace("{i}", &code.secret);
        let (head, body) = ask(&phone, &format!("GET {target} HTTP/1.1\r\n\r\n"), b"");
        assert!(head.starts_with("HTTP/1.1 404") && body.is_empty(), "{path}: {head}");
    }
    // The page in front tells nothing, whoever asks and however.
    let plain = |path: &str| {
        let stream = TcpStream::connect(code.place).unwrap();
        talk(stream, &format!("GET {path} HTTP/1.1\r\n\r\n"), b"").unwrap()
    };
    let (head, door) = plain("/");
    assert!(head.starts_with("HTTP/1.1 200") && head.contains("Content-Security-Policy"));
    let text = String::from_utf8(door.clone()).unwrap();
    assert!(text.contains("lang=\"en\"") && !text.contains("{{"));
    assert!(!text.contains(&code.secret) && !text.contains(&pass));
    let inner = [format!("/{pass}/"), format!("/{pass}/screen"), format!("/{}/", code.secret)];
    for path in &inner {
        assert_eq!(plain(path).1, door, "{path}");
    }
    for path in ["/", "/state", "/aaaaaaaaaaaaaaaa/", "/{t}", "/{t}/../screen/"] {
        let (_, body) = ask(&phone, &format!("GET {path} HTTP/1.1\r\n\r\n"), b"");
        assert!(body == door || body.is_empty(), "{path}");
    }
    assert_eq!(ask(&phone, &format!("GET {} HTTP/1.1\r\n\r\n", inner[2]), b"").1, door);
    assert!(plain("/hello").1.is_empty() && plain(&format!("/{pass}/hello")).1 == door);
    for path in [format!("/{pass}/text"), format!("/{}/enter?check=123", code.secret)] {
        let stream = TcpStream::connect(code.place).unwrap();
        let request = format!("POST {path} HTTP/1.1\r\nContent-Length: 1\r\n\r\n");
        assert!(talk(stream, &request, b"x").unwrap().0.contains("404"), "{path}");
    }
    assert!(phone.received().is_empty() && phone.asking().is_none());

    let (head, page) = ask(&phone, "GET /{t}/ HTTP/1.1\r\n\r\n", b"");
    assert!(head.starts_with("HTTP/1.1 200") && head.contains("Content-Security-Policy"));
    let page = String::from_utf8(page).unwrap();
    assert!(page.contains("lang=\"en\"") && page.as_bytes() != door);
    // Behind the #, where browsers keep it to themselves.
    assert!(phone.is_connected() && code.url.ends_with(&format!("/#{}", code.secret)));
    phone.leave();
    assert!(
        phone.code().is_none()
            && ask_at(code.place, &format!("GET /{pass}/state HTTP/1.1\r\n\r\n"), b"")
                .is_none_or(|a| a.0.contains("404"))
    );
}

/// A phone that has seen the code asks to come in.
fn knock(phone: &Phone, password: &str) -> (String, String) {
    let code = phone.code().unwrap();
    let length = password.len();
    let request = format!(
        "POST /{}/enter?name=iPhone&check=123 HTTP/1.1\r\nContent-Length: {length}\r\n\r\n",
        code.secret
    );
    let (head, body) = ask_at(code.place, &request, password.as_bytes()).unwrap();
    (head, String::from_utf8(body).unwrap())
}

fn need(phone: &Phone) -> String {
    let code = phone.code().unwrap();
    let (_, body) = ask_at(code.place, &format!("GET /{}/door HTTP/1.1\r\n\r\n", code.secret), b"").unwrap();
    String::from_utf8(body).unwrap()
}

/// Whether the path in this answer leads to the state.
fn is_in(phone: &Phone, answer: &str) -> bool {
    let secret = answer.split('"').nth(3).unwrap().split('/').nth(1).unwrap();
    let request = format!("GET /{secret}/state HTTP/1.1\r\n\r\n");
    ask_at(phone.code().unwrap().place, &request, b"").unwrap().0.contains("200")
}

#[test]
fn the_code_alone_needs_the_password() {
    let dir = tempfile::tempdir().unwrap();
    let phone = start(dir.path());
    assert!(need(&phone).contains("\"yes\"") && phone.set_password(Some("short")).is_err());
    let before = pass(&phone);
    let first = phone.code().unwrap().secret;
    phone.set_password(Some("سر طويل 1")).unwrap();
    let code = phone.code().unwrap();
    assert!(code.secret != first && need(&phone).contains("\"password\""));
    // Whoever was in has to come in again.
    let old = format!("GET /{before}/state HTTP/1.1\r\n\r\n");
    assert!(ask_at(code.place, &old, b"").unwrap().0.contains("404"));
    let file = std::fs::read_to_string(dir.path().join("phones.toml")).unwrap();
    assert!(!file.contains("سر") && trust_in(dir.path()).is_password("سر طويل 1"));

    assert!(knock(&phone, "سر طويل 2").0.contains("400") && knock(&phone, "").1 == "Wrong password");
    assert!(knock(&phone, &"x".repeat(1000)).1.contains("Too large") && phone.asking().is_none());
    let (head, answer) = knock(&phone, "سر طويل 1");
    assert!(head.contains("200") && is_in(&phone, &answer), "{answer}");

    // Guessing ends the code, and with it everything that came in by it.
    for _ in 0..2 {
        assert_eq!(knock(&phone, "guess!").1, "Wrong password");
    }
    assert!(knock(&phone, "guess!").1.contains("Too many") && phone.code().is_none());
    assert!(phone.closed().unwrap().contains("wrong passwords"));
    phone.open(Ipv4Addr::LOCALHOST).unwrap();
    assert!(phone.closed().is_none() && knock(&phone, "سر طويل 1").0.contains("200"));
    phone.set_password(None).unwrap();
    assert!(need(&phone).contains("\"yes\""));
}

#[test]
fn without_a_password_somebody_at_the_pc_decides() {
    let dir = tempfile::tempdir().unwrap();
    let phone = start(dir.path());
    let answer_with = |yes: bool| {
        std::thread::scope(|scope| {
            let phone_side = scope.spawn(|| knock(&phone, ""));
            wait_until(|| phone.asking().is_some());
            let asking = phone.asking().unwrap();
            assert!(asking.name == "iPhone" && asking.check == "123" && !asking.is_lasting);
            assert!(!yes || !phone.is_connected());
            std::thread::sleep(TOO_SOON + Duration::from_millis(50));
            phone.answer(yes);
            phone_side.join().unwrap()
        })
    };
    let (head, answer) = answer_with(true);
    assert!(head.contains("200") && is_in(&phone, &answer));
    for _ in 1..5 {
        assert_eq!(answer_with(false).1, "Not allowed on the computer");
    }
    assert!(answer_with(false).1.contains("Too many") && phone.code().is_none());
}

#[test]
fn files_go_both_ways() {
    let dir = tempfile::tempdir().unwrap();
    let phone = start(dir.path());
    let file = dir.path().join("ملف \"1\".txt".replace('"', "'"));
    std::fs::write(&file, "0123456789").unwrap();
    phone.offer(vec![file]);
    phone.set_text("مرحبا");
    let (_, state) = ask(&phone, "GET /{t}/state HTTP/1.1\r\n\r\n", b"");
    let state = String::from_utf8(state).unwrap();
    assert!(
        state.contains("ملف '1'.txt") && state.contains("\"size\":10") && state.contains("مرحبا"),
        "{state}"
    );
    let (head, body) = ask(&phone, "GET /{t}/file/0 HTTP/1.1\r\n\r\n", b"");
    assert!(head.contains("filename*=UTF-8''%D9%85") && body == b"0123456789");
    let (head, body) = ask(&phone, "GET /{t}/file/0 HTTP/1.1\r\nRange: bytes=2-4\r\n\r\n", b"");
    assert!(head.contains("206") && head.contains("bytes 2-4/10") && body == b"234", "{head}");

    for _ in 0..2 {
        assert!(post(&phone, "file?name=..%2F..%2Fa%3Ab.txt", b"hello").contains("200"));
    }
    let names: Vec<_> = phone
        .received()
        .into_iter()
        .map(|r| match r {
            Received::File(path) => (path.parent().unwrap().to_path_buf(), crate::desk::name_of(&path)),
            Received::Text(_) => panic!(),
        })
        .collect();
    let inbox = dir.path().join("in");
    assert_eq!(names, [(inbox.clone(), "a_b.txt".into()), (inbox.clone(), "a_b (2).txt".into())]);
    assert_eq!(std::fs::read(inbox.join("a_b.txt")).unwrap(), b"hello");
    assert_eq!(std::fs::read_dir(&inbox).unwrap().count(), 2, "no leftovers");
    post(&phone, "text", "نص".as_bytes());
    assert_eq!(phone.received().last(), Some(&Received::Text("نص".into())));
}

#[test]
fn an_interrupted_file_leaves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let phone = start(dir.path());
    let mut stream = connect(&phone);
    let head = format!("POST /{}/file?name=x.bin HTTP/1.1\r\nContent-Length: 100\r\n\r\nabc", pass(&phone));
    stream.write_all(head.as_bytes()).unwrap();
    stream.get_ref().stream.shutdown(std::net::Shutdown::Write).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 400"));
    assert!(phone.received().is_empty());
    assert_eq!(std::fs::read_dir(dir.path().join("in")).unwrap().count(), 0);
}

#[test]
fn a_scan_becomes_a_pdf() {
    let dir = tempfile::tempdir().unwrap();
    let phone = start(dir.path());
    // Only the head of a JPEG matters here.
    let jpeg = [&b"\xFF\xD8\xFF\xC0\0\x11\x08\0\x3C\0\x28\x03"[..], &[0; 9], b"\xFF\xD9"].concat();
    assert!(post(&phone, "scan?scan=1&page=0", b"no picture").contains("400"));
    assert!(post(&phone, "scan?scan=../1&page=0", &jpeg).contains("400"));
    assert!(post(&phone, "scan?scan=1&page=0", &jpeg).contains("200"));
    assert!(post(&phone, "pdf?scan=1&count=2&name=x", b"").contains("400"));
    assert!(post(&phone, "scan?scan=1&page=1", &jpeg).contains("200"));
    assert!(post(&phone, "pdf?scan=1&count=2&name=%D8%B9%D9%82%D8%AF", b"").contains("200"));
    let Some(Received::File(path)) = phone.received().pop() else { panic!() };
    assert_eq!(crate::desk::name_of(&path), "عقد.pdf");
    assert!(String::from_utf8_lossy(&std::fs::read(path).unwrap()).contains("/Count 2"));
}

#[test]
fn the_screen_is_shown_only_when_allowed() {
    let dir = tempfile::tempdir().unwrap();
    let may_control = Arc::new(AtomicBool::new(false));
    let program = Program { may_control: may_control.clone(), ..Program::default() };
    let phone = start_with(dir.path(), Box::new(program));
    let ask_live = "GET /{t}/live HTTP/1.1\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n";
    assert!(ask(&phone, ask_live, b"").0.contains("403") && !phone.is_watched());
    may_control.store(true, Ordering::Relaxed);
    assert!(ask(&phone, "GET /{t}/screen HTTP/1.1\r\n\r\n", b"").0.contains("200"));
    let connect = || {
        let mut stream = connect(&phone);
        stream.get_ref().stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        stream.write_all(ask_live.replace("{t}", &pass(&phone)).as_bytes()).unwrap();
        let mut answer = [0; 160];
        stream.read_exact(&mut answer).unwrap();
        assert!(String::from_utf8_lossy(&answer).contains("s3pPLMBiTxaQ9kYGzzhZRbK+xOo="));
        stream
    };
    let mut first = connect();
    assert!(phone.is_watched());
    // Another phone takes over, and switching it off ends that one too.
    let mut second = connect();
    let mut rest = Vec::new();
    let _ = first.read_to_end(&mut rest);
    assert!(phone.is_watched());
    // Leaving the page on this PC changes nothing for it, but the code is over.
    let place = phone.code().unwrap();
    phone.leave();
    assert!(phone.code().is_none() && phone.is_watched());
    let knocking = format!("GET /{}/door HTTP/1.1\r\n\r\n", place.secret);
    assert!(ask_at(place.place, &knocking, b"").unwrap().0.contains("404"));
    // The page again: another code, and who was in is still in.
    phone.open(Ipv4Addr::LOCALHOST).unwrap();
    assert!(phone.is_watched() && phone.code().unwrap().place == place.place);
    assert!(phone.code().unwrap().secret != place.secret && need(&phone).contains("\"yes\""));
    phone.leave();
    may_control.store(false, Ordering::Relaxed);
    let _ = second.read_to_end(&mut rest);
    let begun = std::time::Instant::now();
    while phone.is_watched() {
        assert!(begun.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn pages_fetch_what_the_phone_keeps() {
    // Browsers refuse the certificate for links with "download", whatever was
    // answered to their warning. Only what the page has fetched may use one.
    let dir = tempfile::tempdir().unwrap();
    let phone = start(dir.path());
    for path in ["", "edit"] {
        let page = ask(&phone, &format!("GET /{{t}}/{path} HTTP/1.1\r\n\r\n"), b"").1;
        let page = String::from_utf8(page).unwrap();
        assert!(page.contains("async function download(href,name)") && !page.contains("{{"), "{path}");
        assert_eq!(page.matches("setAttribute(\"download\"").count(), 1, "{path}");
    }
}

#[test]
fn the_server_ends_with_the_page() {
    let dir = tempfile::tempdir().unwrap();
    let phone = start(dir.path());
    let place = phone.code().unwrap().place;
    drop(phone);
    let start = std::time::Instant::now();
    while TcpStream::connect_timeout(&place, Duration::from_millis(200)).is_ok() {
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_vpn_is_not_the_way_to_a_phone() {
    let (vpn, wifi, virtual_machine) =
        (distance(53, true, true), distance(71, true, false), distance(6, false, false));
    assert!(wifi < virtual_machine && virtual_machine < vpn);
}

#[test]
fn names_and_ranges() {
    for (name, safe) in [
        ("a.txt", "a.txt"),
        ("", "file"),
        ("..", "file"),
        ("C:\\x\\con.txt", "_con.txt"),
        ("x\u{202E}fdp.exe", "xfdp.exe"),
        ("a<b>.pdf. ", "a_b_.pdf"),
        ("صورة.jpg", "صورة.jpg"),
    ] {
        assert_eq!(safe_name(name), safe);
    }
    assert!(safe_name(&"x".repeat(500)).len() < 150);
    assert_eq!(part_of(None, 5), Some((0, 5)));
    assert_eq!(part_of(Some((Some(3), None)), 5), Some((3, 5)));
    assert_eq!(part_of(Some((Some(3), Some(99))), 5), Some((3, 5)));
    assert_eq!(part_of(Some((None, Some(2))), 5), Some((3, 5)));
    assert_eq!(part_of(Some((Some(5), None)), 5), None);
}

#[test]
fn files_of_the_pc_are_found_and_played() {
    let dir = tempfile::tempdir().unwrap();
    let files = ["film 1.mp4", "film.svg", "gone.mp4"].map(|n| dir.path().join(n));
    std::fs::write(&files[0], "0123456789").unwrap();
    std::fs::write(&files[1], "<svg/>").unwrap();
    let may_search = Arc::new(AtomicBool::new(false));
    let program = Program { files: files.to_vec(), may_search: may_search.clone(), ..Program::default() };
    let phone = start_with(dir.path(), Box::new(program));
    assert!(get(&phone, "find?q=film").0.contains("400"));
    may_search.store(true, Ordering::Relaxed);
    let (_, found) = get(&phone, "find?q=film%201");
    assert!(
        found.contains(r#""id":1,"name":"film 1.mp4""#) && found.contains(r#""kind":"video""#),
        "{found}"
    );
    assert!(get(&phone, "find?q=").1.contains(r#""list":[]"#));
    let (_, found) = get(&phone, "find?q=.");
    assert!(
        found.contains(r#""id":1,"#) && found.contains(r#""id":2,"#) && !found.contains("gone"),
        "{found}"
    );
    let (_, found) = get(&phone, "find?q=.&min=7&days=1&sort=large");
    assert!(found.contains(r#""id":1,"#) && !found.contains(r#""id":2,"#), "{found}");
    assert!(get(&phone, "find?q=.&max=7").1.contains(r#""id":2,"#));
    // Only what is indexed, and nothing else.
    for closed in ["places", "folder?path=C:%5C", "find?q=a&path=C:%5C"] {
        assert!(get(&phone, closed).0.contains("400"), "{closed}");
    }

    // As a player asks for it.
    let part = |range: &str| {
        let request = format!("GET /{{t}}/watch/1 HTTP/1.1\r\nRange: bytes={range}\r\n\r\n");
        let (head, body) = ask(&phone, &request, b"");
        (head, String::from_utf8(body).unwrap())
    };
    let (head, body) = part("0-1");
    assert!(head.contains("206") && head.contains("bytes 0-1/10") && head.contains("video/mp4"), "{head}");
    assert!(
        head.contains("inline") && body == "01" && part("7-").1 == "789" && part("99-").0.contains("416")
    );
    assert!(get(&phone, "found/1").0.contains("attachment"));
    // It could contain a program, so it is only saved.
    assert!(get(&phone, "watch/2").0.contains("404") && get(&phone, "found/2").0.contains("200"));
    assert!(get(&phone, "found/3").0.contains("404"));
    may_search.store(false, Ordering::Relaxed);
    assert!(get(&phone, "found/1").0.contains("404") && get(&phone, "watch/1").0.contains("404"));
}

/// A phone that may do everything in `dir/files`.
fn open_to_all(dir: &Path) -> (Phone, Arc<AtomicBool>, PathBuf) {
    let root = dir.join("files");
    std::fs::create_dir_all(root.join("desk").join("عقود")).unwrap();
    std::fs::write(root.join("desk").join("عقود").join("a.txt"), "first").unwrap();
    std::fs::write(root.join("film.mp4"), "0123456789").unwrap();
    std::fs::write(root.join("film.ar.srt"), "1\n00:00:01,500 --> 00:00:02,000\nمرحبا\n").unwrap();
    std::fs::write(root.join("run.bat"), "").unwrap();
    let on = || Arc::new(AtomicBool::new(true));
    let may_change = on();
    let program = Program {
        may_browse: on(),
        may_change: may_change.clone(),
        places: vec![("desktop", root.join("desk"))],
        files: vec![root.join("film.mp4")],
        ..Program::default()
    };
    (start_with(dir, Box::new(program)), may_change, root)
}

fn path_in(target: &str, path: &Path) -> String {
    target.to_owned() + &http::encode(&path.to_string_lossy())
}

/// The number of an item in a list.
fn id_of(list: &str, name: &str) -> u64 {
    let (before, _) =
        list.split_once(&format!(",\"name\":\"{name}\"")).unwrap_or_else(|| panic!("{name}: {list}"));
    before.rsplit(':').next().unwrap().parse().unwrap()
}

fn wait_for_jobs(phone: &Phone) -> String {
    for _ in 0..400 {
        let (_, jobs) = get(phone, "jobs");
        if !jobs.contains("\"active\"") {
            return jobs;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("still working");
}

#[test]
fn folders_are_shown_on_the_phone() {
    let dir = tempfile::tempdir().unwrap();
    let (phone, _, root) = open_to_all(dir.path());
    let (_, places) = get(&phone, "places");
    assert!(places.contains("\"key\":\"desktop\"") && places.contains("\"path\":\"C:\\\\\""), "{places}");
    let (_, list) = get(&phone, &path_in("folder?path=", &root));
    assert!(list.contains("\"kind\":\"folder\"") && list.contains("\"change\":true"), "{list}");
    assert!(list.contains("\"name\":\"run.bat\",\"kind\":\"code\""), "{list}");
    let film = id_of(&list, "film.mp4");
    assert_eq!(get(&phone, &format!("watch/{film}")).1, "0123456789");
    // Neither servers nor devices, and no way around it.
    for wrong in
        [r"\\server\share", r"\\?\C:\", r"\\.\C:\", "", "x", r"C:\gone-4711", r"C:\Windows\win.ini:x"]
    {
        let (head, _) = get(&phone, &format!("folder?path={}", http::encode(wrong)));
        assert!(head.contains("400"), "{wrong}");
    }

    let thumb = |name: &str| get(&phone, &format!("thumb/{}/1", id_of(&list, name))).0;
    assert!(thumb("film.mp4").contains("image/jpeg") && thumb("film.mp4").contains("max-age"));
    let (_, subtitles) = get(&phone, &format!("subtitles/{film}"));
    assert!(subtitles.contains("\"name\":\"ar\""), "{subtitles}");
    let number: String = subtitles.chars().filter(char::is_ascii_digit).collect();
    let (_, text) = get(&phone, &format!("subtitle/{number}"));
    assert!(text.starts_with("WEBVTT\n\n1\n00:00:01.500 --> 00:00:02.000\nمرحبا"), "{text}");

    let (_, inner) = get(&phone, &path_in("folder?path=", &root.join("desk").join("عقود")));
    assert!(get(&phone, &format!("words/{}", id_of(&inner, "a.txt"))).1.contains("first"));
    let look = path_in("find?q=film&kind=video&min=5&days=7&path=", &root);
    assert!(get(&phone, &look).1.contains("\"busy\":true"));
    assert!(get(&phone, &format!("{look}&again=1")).1.contains("\"busy\":false"));

    let ids = format!("{},{film}", id_of(&list, "desk"));
    let (_, count) = get(&phone, &format!("count?ids={ids}"));
    assert!(count.contains("\"files\":2,\"folders\":2,\"size\":15"), "{count}");
    let (head, zip) = ask(&phone, &format!("GET /{{t}}/zip?ids={ids} HTTP/1.1\r\n\r\n"), b"");
    assert!(head.contains(&format!("Content-Length: {}", zip.len())) && head.contains("files%20"), "{head}");
    let text = String::from_utf8_lossy(&zip);
    assert!(text.contains("desk/عقود/a.txt") && text.contains("first") && !text.contains("NOT INCLUDED"));
    assert!(get(&phone, "zip?ids=99999").0.contains("400"));
}

#[test]
fn files_are_changed_from_the_phone() {
    let dir = tempfile::tempdir().unwrap();
    let (phone, may_change, root) = open_to_all(dir.path());
    let list = |folder: &Path| get(&phone, &path_in("folder?path=", folder)).1;
    let here = list(&root);
    let (film, desk, bat) = (id_of(&here, "film.mp4"), id_of(&here, "desk"), id_of(&here, "run.bat"));
    let inner = id_of(&list(&root.join("desk")), "عقود");

    assert!(post(&phone, &path_in("make?name=New%3F&to=", &root), b"").contains("200"));
    let new = root.join("New_");
    assert!(new.is_dir() && post(&phone, &path_in("make?name=New_&to=", &root), b"").contains("400"));
    assert!(post(&phone, &path_in("file?name=..%5Cup.txt&to=", &new), b"sent").contains("200"));
    assert_eq!(std::fs::read(new.join("up.txt")).unwrap(), b"sent");

    // Copying twice keeps both.
    for _ in 0..2 {
        let target = path_in(&format!("copy?ids={film},{inner}&to="), &new);
        assert!(post(&phone, &target, b"").contains("200"));
        assert!(!wait_for_jobs(&phone).contains("failed"));
    }
    for name in ["film.mp4", "film (2).mp4", "عقود/a.txt", "عقود (2)/a.txt"] {
        assert!(new.join(name).is_file(), "{name}");
    }
    assert!(post(&phone, &path_in(&format!("move?ids={film}&to="), &root), b"").contains("400"));
    assert!(post(&phone, &path_in(&format!("move?ids={film}&to="), &new), b"").contains("200"));
    wait_for_jobs(&phone);
    assert!(new.join("film (3).mp4").is_file() && !root.join("film.mp4").exists());

    assert!(post(&phone, &format!("rename?ids={bat}&name=film.ar.srt"), b"").contains("400"));
    assert!(post(&phone, &format!("rename?ids={bat}&name=RUN.bat"), b"").contains("200"));
    assert!(list(&root).contains("RUN.bat"));
    // The desktop itself stays, and so does what is around it.
    for target in
        [format!("rename?ids={desk}&name=x"), format!("delete?ids={desk}"), format!("open?ids={bat}")]
    {
        assert!(post(&phone, &target, b"").contains("400"), "{target}");
    }
    let into = path_in(&format!("copy?ids={desk}&to="), &root.join("desk").join("عقود"));
    assert!(post(&phone, &into, b"").contains("400"));
    let windows = PathBuf::from(std::env::var("SystemRoot").unwrap());
    let drive = get(&phone, &path_in("folder?path=", windows.parent().unwrap())).1;
    for name in [windows.file_name().unwrap().to_str().unwrap(), "Users"] {
        let target = format!("rename?ids={}&name=x", id_of(&drive, name));
        assert!(post(&phone, &target, b"").contains("400"), "{name}");
    }
    assert!(post(&phone, &path_in("make?name=x&to=", &windows.join("Temp")), b"").contains("400"));

    may_change.store(false, Ordering::Relaxed);
    for target in [
        path_in("make?name=y&to=", &root),
        path_in("file?name=y&to=", &root),
        format!("rename?ids={bat}&name=y"),
        format!("delete?ids={bat}"),
        path_in(&format!("copy?ids={bat}&to="), &root),
    ] {
        assert!(post(&phone, &target, b"").contains("400"), "{target}");
    }
    assert!(list(&root).contains("\"change\":false"));
}

#[test]
fn a_switch_turned_off_also_closes_what_was_shown() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    let other = dir.path().join("b.txt");
    std::fs::write(&file, "1").unwrap();
    std::fs::write(&other, "2").unwrap();
    let (may_search, may_browse) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(true)));
    let program = Program {
        files: vec![file],
        may_search: may_search.clone(),
        may_browse: may_browse.clone(),
        ..Program::default()
    };
    let phone = start_with(dir.path(), Box::new(program));
    let list = get(&phone, &path_in("folder?path=", dir.path())).1;
    let (a, b) = (id_of(&list, "a.txt"), id_of(&list, "b.txt"));
    assert_eq!(id_of(&get(&phone, "find?q=a.txt").1, "a.txt"), a);
    may_browse.store(false, Ordering::Relaxed);
    assert_eq!(get(&phone, &format!("found/{a}")).1, "1");
    assert!(get(&phone, &format!("found/{b}")).0.contains("404"));
    may_search.store(false, Ordering::Relaxed);
    assert!(get(&phone, &format!("found/{a}")).0.contains("404"));
}

#[test]
fn old_numbers_are_forgotten_in_order() {
    let mut found = Found::default();
    let first = found.number(Path::new("0"), false);
    for n in 1..=MOST_FOUND {
        found.number(Path::new(&n.to_string()), false);
    }
    assert!(found.get(first).is_none() && found.paths.len() == MOST_FOUND);
    assert_eq!(found.numbers.len(), MOST_FOUND);
    let second = found.number(Path::new("1"), true);
    assert!(second == first + 1 && found.get(second).unwrap().1);
}

#[test]
fn downloads_are_started_from_the_phone() {
    let dir = tempfile::tempdir().unwrap();
    let orders = Arc::new(Mutex::new(Vec::new()));
    let program = Program { orders: orders.clone(), ..Program::default() };
    let phone = start_with(dir.path(), Box::new(program));
    let (_, list) = get(&phone, "downloads");
    assert!(list.contains(r#""why":"The \"file\" is gone","done":5,"size":null,"speed":7"#), "{list}");
    assert!(post(&phone, "download?do=start", b" https://example.org/a.zip\n").contains("200"));
    assert!(post(&phone, "download?do=pause&id=1", b"").contains("200"));
    assert!(post(&phone, "download?do=resume&id=2", b"").contains("200"));
    assert!(post(&phone, "download?do=pause", b"").contains("400"));
    assert!(post(&phone, "download?do=cancel&id=1", b"").contains("400"));
    let expected = [Order::Start("https://example.org/a.zip".into()), Order::Pause(1), Order::Resume(2)];
    assert_eq!(*orders.lock(), expected);
}

/// A phone asks to be trusted, and somebody at the PC answers.
fn ask_and_answer(phone: &Phone, yes: bool) -> (String, Vec<u8>) {
    std::thread::scope(|scope| {
        let wish = "POST /{t}/trust?name=iPhone&check=123 HTTP/1.1\r\n\r\n";
        let phone_side = scope.spawn(move || ask(phone, wish, b""));
        wait_until(|| phone.asking().is_some());
        let asking = phone.asking().unwrap();
        assert_eq!((&*asking.name, &*asking.check, asking.is_lasting), ("iPhone", "123", true));
        // Too soon for somebody who reads it.
        phone.answer(true);
        assert!(phone.asking().is_some() && !phone_side.is_finished());
        std::thread::sleep(TOO_SOON + Duration::from_millis(50));
        phone.answer(yes);
        phone_side.join().unwrap()
    })
}

fn wait_until(is_so: impl Fn() -> bool) {
    let begun = Instant::now();
    while !is_so() {
        assert!(begun.elapsed() < Duration::from_secs(20), "waited in vain");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn nobody_is_trusted_without_an_answer_at_the_pc() {
    let dir = tempfile::tempdir().unwrap();
    let phone = start(dir.path());
    phone.set_allowed(&home(), true).unwrap();
    for wish in ["trust?name=x", "trust?name=x&check=12", "trust?name=x&check=%D9%A1%D9"] {
        assert!(post(&phone, wish, b"").contains("400") && phone.asking().is_none(), "{wish}");
    }
    let (head, why) = ask_and_answer(&phone, false);
    assert!(head.contains("400") && why == b"Not allowed on the computer");
    // Whoever controls this PC from the phone cannot press the button.
    phone.shared.is_watched.store(true, Ordering::Relaxed);
    assert!(post(&phone, "trust?name=x&check=123", b"").contains("400") && phone.asking().is_none());
    phone.shared.is_watched.store(false, Ordering::Relaxed);

    let wish = format!("POST /{}/trust?name=x&check=123 HTTP/1.1\r\n\r\n", pass(&phone));
    let send = || {
        let mut stream = connect(&phone);
        stream.write_all(wish.as_bytes()).unwrap();
        wait_until(|| phone.asking().is_some());
        stream
    };
    let stream = send();
    assert!(post(&phone, "trust?name=y&check=456", b"").contains("400"), "one after the other");
    // The phone goes away, and then the page on the PC.
    drop(stream);
    wait_until(|| phone.asking().is_none());
    let mut stream = send();
    phone.shared.is_watched.store(true, Ordering::Relaxed);
    std::thread::sleep(TOO_SOON + Duration::from_millis(50));
    phone.answer(true);
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    assert!(answer.contains("Not allowed"), "{answer}");
    phone.shared.is_watched.store(false, Ordering::Relaxed);
    let _stream = send();
    phone.leave();
    wait_until(|| phone.asking().is_none());
    assert!(phone.trust().phones().is_empty());
}

#[test]
fn strangers_do_not_keep_phones_out() {
    let dir = tempfile::tempdir().unwrap();
    let phone = start(dir.path());
    let code = phone.code().unwrap();
    // They connect and say nothing. This phone has the same address.
    let silent: Vec<_> = (0..40).map(|_| TcpStream::connect(code.place).unwrap()).collect();
    wait_until(|| phone.shared.connections.load(Ordering::Relaxed) == 12);
    wait_until(|| phone.shared.connections.load(Ordering::Relaxed) == 0);
    assert!(get(&phone, "state").0.contains("200"));
    drop(silent);
    // With the secret, more of them may stay.
    let big = dir.path().join("big.bin");
    std::fs::File::create(&big).unwrap().set_len(200 << 20).unwrap();
    phone.offer(vec![big]);
    let loads: Vec<_> = (0..20)
        .map(|_| {
            let mut stream = connect(&phone);
            stream.write_all(format!("GET /{}/file/0 HTTP/1.1\r\n\r\n", pass(&phone)).as_bytes()).unwrap();
            stream.read_exact(&mut [0; 100]).unwrap();
            stream
        })
        .collect();
    assert!(get(&phone, "state").0.contains("200"));
    drop(loads);
    wait_until(|| phone.shared.connections.load(Ordering::Relaxed) == 0);
    assert!(phone.shared.strangers.lock().is_empty());
}

/// What runs by itself cannot be put anywhere, and keys stay here.
#[test]
fn some_places_are_closed_to_the_phone() {
    let dir = tempfile::tempdir().unwrap();
    let (phone, _, root) = open_to_all(dir.path());
    let folder = |variable: &str| PathBuf::from(std::env::var_os(variable).unwrap());
    let (roaming, home) = (folder("APPDATA"), folder("USERPROFILE"));
    let menu = r"Microsoft\Windows\Start Menu\Programs";
    let list = get(&phone, &path_in("folder?path=", &root)).1;
    let (bat, film) = (id_of(&list, "run.bat"), id_of(&list, "film.mp4"));
    let autostart = roaming.join(menu).join("Startup");
    for closed in [&autostart, &roaming, &folder("ProgramData").join(menu), &folder("LOCALAPPDATA")] {
        assert!(closed.is_dir(), "{}", closed.display());
        for target in [
            path_in("make?name=rustydash-test&to=", closed),
            path_in("file?name=rustydash-test.bat&to=", closed),
            path_in(&format!("copy?ids={bat}&to="), closed),
            path_in(&format!("move?ids={bat}&to="), closed),
        ] {
            assert!(post(&phone, &target, b"x").contains("400"), "{target}");
        }
        assert!(get(&phone, &path_in("folder?path=", closed)).1.contains("\"change\":false"));
    }
    // Settings in the folder of the user, which itself is open.
    std::fs::write(root.join(".rustydash-test"), "").unwrap();
    let list = get(&phone, &path_in("folder?path=", &root)).1;
    let setting = id_of(&list, ".rustydash-test");
    for work in ["copy", "move"] {
        let target = path_in(&format!("{work}?ids={setting}&to="), &home);
        assert!(post(&phone, &target, b"").contains("400"), "{work}");
    }
    let guard = |path: PathBuf| files::guard_place(&path, &phone.shared);
    assert!(guard(home.join(".bashrc")).is_err() && guard(home.join(r".vscode\x")).is_err());
    assert!(guard(home.join("rustydash-test")).is_ok());
    // The documents of this test are somewhere else, and not closed as a whole.
    let documents = PathBuf::from(r"C:\rustydash-test");
    let program = Program { places: vec![("documents", documents.clone())], ..Program::default() };
    let other = tempfile::tempdir().unwrap();
    let phone_2 = start_with(other.path(), Box::new(program));
    let guard = |name: &str| files::guard_place(&documents.join(name), &phone_2.shared);
    assert!(guard("WindowsPowerShell").is_err() && guard(r"powershell\profile.ps1").is_err());
    assert!(guard("a.txt").is_ok());
    let inner = get(&phone, &path_in("folder?path=", &roaming)).1;
    let menu = format!("rename?ids={}&name=x", id_of(&inner, "Microsoft"));
    assert!(post(&phone, &menu, b"").contains("400") && !roaming.join("x").exists());

    // Neither the folder itself nor a shorter way there.
    for closed in
        [home.join(".ssh"), home.join(r"AppData\..\.SSH\"), folder("LOCALAPPDATA").join("RustyDash")]
    {
        let (head, why) = get(&phone, &path_in("folder?path=", &closed));
        assert!(head.contains("400") && why.contains("stays on"), "{}: {why}", closed.display());
    }
    let keys = home.join(".ssh").join("id_ed25519");
    let number = phone.shared.found.lock().number(&keys, true);
    assert!(files::by_number(&phone.shared, Some(number)).is_none());
    assert!(files::by_number(&phone.shared, Some(film)).is_some());

    // Opening: the kinds that are known to be harmless, not the others.
    for (name, is_opened) in
        [("a.docx", true), ("a.JPG", true), ("a.docm", false), ("a.msc", false), ("a", false)]
    {
        std::fs::write(root.join(name), "").unwrap();
        let list = get(&phone, &path_in("folder?path=", &root)).1;
        let id = id_of(&list, name);
        let item = list.split('{').find(|i| i.contains(&format!("\"id\":{id},"))).unwrap();
        assert_eq!(item.contains("\"stays\":true"), !is_opened, "{item}");
        // This program opens nothing at all, which comes after the check.
        let why = ask(&phone, &format!("POST /{{t}}/open?ids={id} HTTP/1.1\r\n\r\n"), b"").1;
        assert_eq!(why == b"Not available", is_opened, "{name}");
        std::fs::remove_file(root.join(name)).unwrap();
    }
}

#[test]
fn a_trusted_phone_comes_back() {
    let dir = tempfile::tempdir().unwrap();
    let phone = start(dir.path());
    assert!(get(&phone, "state").1.contains("\"trust\":false"));
    let wish = "trust?name=iPhone&check=123";
    assert!(post(&phone, wish, b"").contains("400") && phone.trust().phones().is_empty());
    phone.set_allowed(&home(), true).unwrap();
    assert!(get(&phone, "state").1.contains("\"trust\":true"));
    // Nobody can come back yet, so nothing waits for them.
    assert!(phone.shared.door.lock().is_none());

    let invite = || {
        let (head, body) = ask_and_answer(&phone, true);
        let body = String::from_utf8(body).unwrap();
        assert!(head.contains("200"), "{head} {body}");
        let place = phone.shared.door.lock().as_ref().unwrap().place;
        assert!(body.ends_with(&format!("\"port\":{}}}", place.port())), "{body}");
        let secret = body.split('"').nth(3).unwrap().trim_matches('/').to_owned();
        (SocketAddr::from((Ipv4Addr::LOCALHOST, place.port())), secret)
    };
    let (place, secret) = invite();
    let (_, other) = invite();
    let names: Vec<_> = phone.trust().phones().into_iter().map(|p| p.name).collect();
    assert_eq!((names, secret.len()), (vec!["iPhone".into(), "iPhone 2".into()], 32));
    let file = std::fs::read_to_string(dir.path().join("phones.toml")).unwrap();
    assert!(!file.contains(&secret), "the file does not let anybody in");

    let state = |place, secret: &str| {
        let answer = ask_at(place, &format!("GET /{secret}/state HTTP/1.1\r\n\r\n"), b"");
        answer.is_some_and(|(head, _)| head.contains("200"))
    };
    // Also without a page on the PC, and each door has its own secrets.
    let code = phone.code().unwrap();
    assert!(state(place, &secret) && !state(place, &pass(&phone)) && !state(code.place, &secret));
    phone.leave();
    assert!(state(place, &secret) && state(place, &other));

    phone.distrust(&phone.trust().phones()[0]).unwrap();
    assert!(!state(place, &secret) && state(place, &other));
    phone.set_allowed(&home(), false).unwrap();
    assert!(!state(place, &other));
    phone.set_allowed(&home(), true).unwrap();
    assert!(phone.trouble().is_none());
    drop(phone);

    // After a restart of the program, it is there without being opened.
    let phone = Phone::new(dir.path().join("in"), false, trust_in(dir.path()), quiet()).unwrap();
    let begun = Instant::now();
    let place = loop {
        if let Some(door) = &*phone.shared.door.lock() {
            break SocketAddr::from((Ipv4Addr::LOCALHOST, door.place.port()));
        }
        assert!(begun.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(state(place, &other) && !state(place, &secret));
}

#[test]
fn a_code_is_for_one_address() {
    let dir = tempfile::tempdir().unwrap();
    let phone = start(dir.path());
    let code = phone.code().unwrap();
    let state = |address: [u8; 4]| {
        let place = SocketAddr::from((address, code.place.port()));
        let answer = ask_at(place, &format!("GET /{}/state HTTP/1.1\r\n\r\n", pass(&phone)), b"");
        answer.is_some_and(|(head, _)| head.contains("200"))
    };
    assert!(state([127, 0, 0, 1]) && !state([127, 0, 0, 2]));
    // One for an address that this PC does not have any more ends as well.
    phone.open(Ipv4Addr::new(192, 0, 2, 7)).unwrap();
    let port = phone.code().unwrap().place.port();
    phone.leave();
    let begun = Instant::now();
    while std::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).is_err() {
        assert!(begun.elapsed() < Duration::from_secs(10), "still listening");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_running_transfer_ends_with_the_trust() {
    let dir = tempfile::tempdir().unwrap();
    let big = dir.path().join("big.bin");
    std::fs::File::create(&big).unwrap().set_len(200 << 20).unwrap();
    let phone = start(dir.path());
    phone.set_allowed(&home(), true).unwrap();
    let secret = phone.trust().add("x").unwrap();
    phone.set_allowed(&home(), true).unwrap();
    phone.offer(vec![big]);
    let port = phone.shared.door.lock().as_ref().unwrap().place.port();
    let mut stream = connect_to(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).unwrap();
    stream.write_all(format!("GET /{secret}/file/0 HTTP/1.1\r\n\r\n").as_bytes()).unwrap();
    stream.read_exact(&mut [0; 1000]).unwrap();
    phone.distrust(&phone.trust().phones()[0]).unwrap();
    let mut rest = Vec::new();
    let _ = stream.read_to_end(&mut rest);
    assert!(rest.len() < 100 << 20, "{}", rest.len());
}

#[test]
fn unreadable_files_trust_nobody() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("phones.toml"), "phones = 3").unwrap();
    let trust = trust_in(dir.path());
    assert!(!trust.is_used() && trust.phones().is_empty() && !trust.admits(""));
    // Secrets that were sent without encryption are good for nothing.
    let old = "port = 5\n[[networks]]\nid = \"{1}\"\nname = \"Home\"\n\
               [[phones]]\nname = \"x\"\nkey = \"y\"\nadded = \"\"\nseen = \"\"\n";
    std::fs::write(dir.path().join("phones.toml"), old).unwrap();
    let trust = trust_in(dir.path());
    assert!(trust.phones().is_empty() && trust.allows(&home()) && trust.port() == 5);
    trust.add("new").unwrap();
    assert_eq!(trust_in(dir.path()).phones().len(), 1);
    // Asks Windows; there may be no network at all.
    for (address, network) in network::current() {
        assert!(!address.is_unspecified() && !network.id.is_empty());
    }
}

/// A part of an answer, up to the next quotation mark.
fn part(answer: &str, name: &str) -> String {
    let (_, rest) =
        answer.split_once(&format!("\"{name}\":\"")).unwrap_or_else(|| panic!("{name}: {answer}"));
    rest.split('"').next().unwrap().into()
}

/// The answer to something that is sent.
fn tell(phone: &Phone, target: &str, body: &[u8]) -> (String, String) {
    let request = format!("POST /{{t}}/{target} HTTP/1.1\r\nContent-Length: {}\r\n\r\n", body.len());
    let (head, body) = ask(phone, &request, body);
    (head, String::from_utf8(body).unwrap())
}

#[test]
fn texts_are_edited_on_the_phone() {
    let dir = tempfile::tempdir().unwrap();
    let (phone, may_change, root) = open_to_all(dir.path());
    let file = root.join("old.txt");
    std::fs::write(&file, b"one\r\n\xE3\xD1\xCD\xC8\xC7\r\n").unwrap();
    std::fs::write(root.join("film.db"), [0, 1, 2, 3].repeat(99)).unwrap();
    std::fs::write(root.join("a.docx"), "PK").unwrap();
    let list = || get(&phone, &path_in("folder?path=", &root)).1;
    let id = id_of(&list(), "old.txt");
    for (name, view) in [("old.txt", "edit"), ("run.bat", "edit"), ("film.db", "data"), ("a.docx", "word")] {
        let list = list();
        let item = list.split("},{").find(|i| i.contains(&format!("\"{name}\""))).unwrap();
        assert!(item.contains(&format!("\"view\":\"{view}\"")), "{item}");
    }
    let page = get(&phone, "edit").1;
    assert!(page.contains("begin();") && !page.contains("{{"), "a part of the page is missing");

    let (_, text) = get(&phone, &format!("plain/{id}"));
    assert!(text.contains("one\\u000d\\u000aمرحبا") && text.contains("windows-1256"), "{text}");
    assert!(text.contains("\"change\":true"), "{text}");
    let seen = part(&text, "version");
    let save = |more: &str, body: &str| tell(&phone, &format!("write/{id}?{more}"), body.as_bytes());

    // A copy is a file of its own and needs no version.
    let (_, copy) = save("copy=1", "copy\n");
    assert_eq!(part(&copy, "name"), "old (2).txt");
    assert_eq!(std::fs::read(root.join("old (2).txt")).unwrap(), b"copy\r\n");

    std::fs::write(&file, "somebody else").unwrap();
    let (head, why) = save(&format!("version={seen}"), "mine");
    assert!(head.contains("400") && why.contains("changed on the computer"), "{why}");
    assert!(save("", "mine").0.contains("400"));
    assert_eq!(std::fs::read(&file).unwrap(), b"somebody else");
    let (_, saved) = save("version=any", "مرحبا 😀");
    assert_eq!(std::fs::read(&file).unwrap(), "مرحبا 😀".as_bytes());
    assert_eq!(part(&saved, "version"), part(&get(&phone, &format!("facts/{id}")).1, "version"));

    // Neither text instead of an Office file nor bytes instead of text.
    let word = id_of(&list(), "a.docx");
    assert!(tell(&phone, &format!("save/{word}?version=any"), b"text").0.contains("400"));
    assert!(tell(&phone, &format!("save/{id}?version=any"), b"PK\x03\x04").0.contains("400"));
    assert!(get(&phone, &format!("plain/{}", id_of(&list(), "film.db"))).0.contains("400"));

    let (_, new) = tell(&phone, &path_in("new?name=..%5Cnew.txt&to=", &root), b"");
    assert!(root.join(part(&new, "name")).is_file(), "{new}");
    let again = path_in(&format!("new?name={}&to=", part(&new, "name")), &root);
    assert!(tell(&phone, &again, b"").0.contains("400"));
    let windows = PathBuf::from(std::env::var("SystemRoot").unwrap());
    assert!(tell(&phone, &path_in("new?name=x.txt&to=", &windows), b"").0.contains("400"));
    let ini = id_of(&get(&phone, &path_in("folder?path=", &windows)).1, "win.ini");
    assert!(get(&phone, &format!("plain/{ini}")).1.contains("\"change\":false"));
    assert!(tell(&phone, &format!("write/{ini}?version=any"), b"x").0.contains("400"));

    may_change.store(false, Ordering::Relaxed);
    assert!(get(&phone, &format!("plain/{id}")).1.contains("\"change\":false"));
    assert!(save("version=any", "x").0.contains("400") && save("copy=1", "x").0.contains("400"));
    assert!(tell(&phone, &path_in("new?name=y.txt&to=", &root), b"").0.contains("400"));
    assert!(!root.join("old (3).txt").exists() && !root.join("y.txt").exists());
}

#[test]
fn databases_are_read_and_changed_from_the_phone() {
    let dir = tempfile::tempdir().unwrap();
    let (phone, may_change, root) = open_to_all(dir.path());
    let file = root.join("shop.db");
    let db = rusqlite::Connection::open(&file).unwrap();
    db.execute_batch(
        "CREATE TABLE goods(id INTEGER PRIMARY KEY, name TEXT, photo BLOB);
         INSERT INTO goods VALUES(1,'قلم',x'89504E47'),(2,'Book',NULL),(3,'a&b',NULL);",
    )
    .unwrap();
    let count = || db.query_row("SELECT count(*) FROM goods", [], |r| r.get::<_, i64>(0)).unwrap();
    let id = id_of(&get(&phone, &path_in("folder?path=", &root)).1, "shop.db");

    let (_, tables) = get(&phone, &format!("tables/{id}"));
    assert!(tables.contains("\"change\":true") && tables.contains("\"rows\":3"), "{tables}");
    let (_, rows) = get(&phone, &format!("rows/{id}?table=goods&by=0&down=1"));
    assert!(rows.starts_with("{\"total\":3,\"rows\":[[\"i3\",[{\"n\":\"3\"},\"a&b\",null]]"), "{rows}");
    assert!(get(&phone, &format!("rows/{id}?table=goods&q=book")).1.contains("\"total\":1"));
    let (head, photo) = get_bytes(&phone, &format!("bytes/{id}?table=goods&key=i1&column=2"));
    assert!(head.contains("image/png") && photo == b"\x89PNG", "{head}");
    let (head, csv) = get(&phone, &format!("export/{id}?format=csv&table=goods"));
    assert!(head.contains("goods.csv") && csv.contains("1,قلم,"), "{head} {csv}");

    let (_, kept) = tell(&phone, &format!("set/{id}?table=goods&key=i2&column=1"), "كتاب".as_bytes());
    assert!(kept.contains("kept"), "{kept}");
    assert!(tell(&phone, &format!("insert/{id}?table=goods"), b"1=x%26y%3D1&2").0.contains("200"));
    let name = |id: i64| {
        db.query_row("SELECT name FROM goods WHERE id=?1", [id], |r| r.get::<_, String>(0)).unwrap()
    };
    assert!(name(2) == "كتاب" && name(4) == "x&y=1");
    assert!(tell(&phone, &format!("erase/{id}?table=goods"), b"i4\ni3").0.contains("200"));
    assert_eq!(count(), 2);
    assert!(tell(&phone, &format!("run/{id}"), b"SELECT 1+1 AS two").1.contains("\"two\""));

    // No statement reaches another file.
    let other = root.join("other.db");
    for sql in ["ATTACH '{}' AS x; CREATE TABLE x.t(a)", "VACUUM INTO '{}'"] {
        let sql = sql.replace("{}", &other.to_string_lossy());
        assert!(tell(&phone, &format!("run/{id}"), sql.as_bytes()).0.contains("400"), "{sql}");
    }
    assert!(!other.exists());

    may_change.store(false, Ordering::Relaxed);
    assert!(get(&phone, &format!("tables/{id}")).1.contains("\"change\":false"));
    for target in [format!("run/{id}"), format!("erase/{id}?table=goods")] {
        let body: &[u8] = if target.starts_with("run") { b"DELETE FROM goods" } else { b"i1" };
        assert!(tell(&phone, &target, body).0.contains("400"), "{target}");
    }
    assert!(tell(&phone, &format!("run/{id}"), b"SELECT 1").0.contains("200"));
    assert_eq!(count(), 2);
}

fn get_bytes(phone: &Phone, target: &str) -> (String, Vec<u8>) {
    ask(phone, &format!("GET /{{t}}/{target} HTTP/1.1\r\n\r\n"), b"")
}
