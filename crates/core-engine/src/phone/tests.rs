use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpStream};

use super::serve::part_of;
use super::*;
use crate::desk::safe_name;

fn start(folder: &std::path::Path) -> Phone {
    Phone::start(Ipv4Addr::LOCALHOST, folder.join("in"), false, || {}).unwrap()
}

fn ask(phone: &Phone, request: &str, body: &[u8]) -> (String, Vec<u8>) {
    let mut stream = TcpStream::connect(phone.place).unwrap();
    stream.write_all(request.replace("{t}", &phone.shared.token).as_bytes()).unwrap();
    stream.write_all(body).unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).unwrap();
    let end = answer.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    (String::from_utf8(answer[..end].to_vec()).unwrap(), answer[end + 4..].to_vec())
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
    assert!(phone.is_connected() && phone.url.contains(&phone.shared.token));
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
    let mut stream = TcpStream::connect(phone.place).unwrap();
    let head =
        format!("POST /{}/file?name=x.bin HTTP/1.1\r\nContent-Length: 100\r\n\r\nabc", phone.shared.token);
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
    let mut phone = start(dir.path());
    let ask_live = "GET /{t}/live HTTP/1.1\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n";
    assert!(ask(&phone, ask_live, b"").0.contains("403") && !phone.is_watched());
    phone.set_remote(true);
    assert!(phone.is_remote() && phone.url.ends_with("/screen"));
    assert!(ask(&phone, "GET /{t}/screen HTTP/1.1\r\n\r\n", b"").0.contains("200"));
    let connect = || {
        let mut stream = TcpStream::connect(phone.place).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        stream.write_all(ask_live.replace("{t}", &phone.shared.token).as_bytes()).unwrap();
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
    let place = phone.place;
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
