use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::path::Path;

use super::serve::part_of;
use super::*;
use crate::desk::safe_name;

/// A program with three files, one of them not indexed.
struct Program {
    files: Vec<PathBuf>,
    may_search: Arc<AtomicBool>,
    orders: Arc<Mutex<Vec<Order>>>,
}

impl Host for Program {
    fn may_search(&self) -> bool {
        self.may_search.load(Ordering::Relaxed)
    }

    fn find(&self, text: &str) -> Vec<PathBuf> {
        self.files.iter().filter(|f| f.to_string_lossy().contains(text)).cloned().collect()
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
    Box::new(Program { files: Vec::new(), may_search: Arc::default(), orders: Arc::default() })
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

fn ask_at(place: SocketAddr, request: &str, body: &[u8]) -> Option<(String, Vec<u8>)> {
    let mut stream = TcpStream::connect_timeout(&place, Duration::from_secs(5)).ok()?;
    stream.write_all(request.as_bytes()).ok()?;
    stream.write_all(body).ok()?;
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).ok()?;
    let end = answer.windows(4).position(|w| w == b"\r\n\r\n")?;
    Some((String::from_utf8(answer[..end].to_vec()).unwrap(), answer[end + 4..].to_vec()))
}

/// Through the code.
fn ask(phone: &Phone, request: &str, body: &[u8]) -> (String, Vec<u8>) {
    let code = phone.code().unwrap();
    ask_at(code.place, &request.replace("{t}", &code.secret), body).unwrap()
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
    for path in [
        "/",
        "/state",
        "/wrong/state",
        "/aaaaaaaaaaaaaaaa/",
        "/{t}",
        "/{t}/other",
        "/{t}/file/0",
        "/{t}/file/../x",
    ] {
        let (head, body) = ask(&phone, &format!("GET {path} HTTP/1.1\r\n\r\n"), b"");
        assert!(head.starts_with("HTTP/1.1 404") && body.is_empty(), "{path}: {head}");
    }
    let (head, page) = ask(&phone, "GET /{t}/ HTTP/1.1\r\n\r\n", b"");
    assert!(head.starts_with("HTTP/1.1 200") && head.contains("Content-Security-Policy"));
    assert!(String::from_utf8(page).unwrap().contains("lang=\"en\""));
    let code = phone.code().unwrap();
    assert!(phone.is_connected() && code.url.contains(&code.secret));
    phone.close();
    assert!(
        phone.code().is_none()
            && ask_at(code.place, &format!("GET /{}/ HTTP/1.1\r\n\r\n", code.secret), b"")
                .is_none_or(|a| a.0.contains("404"))
    );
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
    let code = phone.code().unwrap();
    let mut stream = TcpStream::connect(code.place).unwrap();
    let head = format!("POST /{}/file?name=x.bin HTTP/1.1\r\nContent-Length: 100\r\n\r\nabc", code.secret);
    stream.write_all(head.as_bytes()).unwrap();
    stream.shutdown(std::net::Shutdown::Write).unwrap();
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
    let phone = start(dir.path());
    let ask_live = "GET /{t}/live HTTP/1.1\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n";
    assert!(ask(&phone, ask_live, b"").0.contains("403") && !phone.is_watched());
    phone.set_remote(true);
    assert!(phone.is_remote() && phone.code().unwrap().url.ends_with("/screen"));
    assert!(ask(&phone, "GET /{t}/screen HTTP/1.1\r\n\r\n", b"").0.contains("200"));
    let connect = || {
        let code = phone.code().unwrap();
        let mut stream = TcpStream::connect(code.place).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        stream.write_all(ask_live.replace("{t}", &code.secret).as_bytes()).unwrap();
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
    phone.set_remote(false);
    let _ = second.read_to_end(&mut rest);
    let begun = std::time::Instant::now();
    while phone.is_watched() {
        assert!(begun.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(20));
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
    let program = Program { files: files.to_vec(), may_search: may_search.clone(), orders: Arc::default() };
    let phone = start_with(dir.path(), Box::new(program));
    assert!(get(&phone, "find?q=film").0.contains("400"));
    may_search.store(true, Ordering::Relaxed);
    let (_, found) = get(&phone, "find?q=film%201");
    assert!(
        found.contains(r#""id":1,"name":"film 1.mp4""#) && found.contains(r#""kind":"video""#),
        "{found}"
    );
    let (_, found) = get(&phone, "find?q=");
    assert!(
        found.contains(r#""id":1,"#) && found.contains(r#""id":2,"#) && !found.contains("gone"),
        "{found}"
    );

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

#[test]
fn downloads_are_started_from_the_phone() {
    let dir = tempfile::tempdir().unwrap();
    let orders = Arc::new(Mutex::new(Vec::new()));
    let program = Program { files: Vec::new(), may_search: Arc::default(), orders: orders.clone() };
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

#[test]
fn a_trusted_phone_comes_back() {
    let dir = tempfile::tempdir().unwrap();
    let phone = start(dir.path());
    assert!(get(&phone, "state").1.contains("\"trust\":false"));
    assert!(post(&phone, "trust?name=iPhone", b"").contains("400") && phone.trust().phones().is_empty());
    phone.set_allowed(&home(), true).unwrap();
    assert!(get(&phone, "state").1.contains("\"trust\":true"));
    // Nobody can come back yet, so nothing waits for them.
    assert!(phone.shared.door.lock().is_none());

    let invite = || {
        let (head, body) = ask(&phone, "POST /{t}/trust?name=iPhone HTTP/1.1\r\n\r\n", b"");
        let body = String::from_utf8(body).unwrap();
        assert!(head.contains("200"), "{head} {body}");
        let place = phone.shared.door.lock().as_ref().unwrap().place;
        assert!(body.contains(&format!("\"http://127.0.0.1:{}\"", place.port())), "{body}");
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
    assert!(state(place, &secret) && !state(place, &code.secret) && !state(code.place, &secret));
    phone.close();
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
        let answer = ask_at(place, &format!("GET /{}/state HTTP/1.1\r\n\r\n", code.secret), b"");
        answer.is_some_and(|(head, _)| head.contains("200"))
    };
    assert!(state([127, 0, 0, 1]) && !state([127, 0, 0, 2]));
    // One for an address that this PC does not have any more ends as well.
    phone.open(Ipv4Addr::new(192, 0, 2, 7)).unwrap();
    let port = phone.code().unwrap().place.port();
    phone.close();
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
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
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
    // Asks Windows; there may be no network at all.
    for (address, network) in network::current() {
        assert!(!address.is_unspecified() && !network.id.is_empty());
    }
}
