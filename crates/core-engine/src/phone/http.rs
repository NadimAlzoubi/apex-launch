//! Just enough HTTP for one web page: a request is read, answered, and the
//! connection closed.

use std::io::{Read, Write};
use std::time::Instant;

const LONGEST_HEAD: usize = 16 * 1024;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    /// Without the query.
    pub path: String,
    pub query: String,
    /// Of the body.
    pub length: Option<u64>,
    /// `bytes=from-to`
    pub range: Option<(Option<u64>, Option<u64>)>,
    /// Of a WebSocket.
    pub key: Option<String>,
    /// The part of the body that arrived with the head.
    pub body: Vec<u8>,
}

impl Request {
    /// Gives up at `until`, however often a few more bytes arrive.
    pub fn read(from: &mut impl Read, until: Instant) -> Option<Self> {
        let mut data = Vec::new();
        let mut part = [0; 4096];
        let end = loop {
            let count = from.read(&mut part).ok().filter(|c| *c > 0)?;
            // The end may lie across two parts.
            let start = data.len().saturating_sub(3);
            data.extend_from_slice(&part[..count]);
            if let Some(at) = data[start..].windows(4).position(|w| w == b"\r\n\r\n") {
                break start + at;
            }
            if data.len() > LONGEST_HEAD || Instant::now() > until {
                return None;
            }
        };
        let mut request = Self::parse(std::str::from_utf8(&data[..end]).ok()?)?;
        request.body = data.split_off(end + 4);
        Some(request)
    }

    fn parse(head: &str) -> Option<Self> {
        let mut lines = head.split("\r\n");
        let mut first = lines.next()?.split(' ');
        let (method, target, version) = (first.next()?, first.next()?, first.next()?);
        if !version.starts_with("HTTP/1.") || !target.starts_with('/') {
            return None;
        }
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let mut request =
            Self { method: method.into(), path: path.into(), query: query.into(), ..Self::default() };
        for line in lines {
            let (name, value) = line.split_once(':')?;
            let value = value.trim();
            if name.eq_ignore_ascii_case("content-length") {
                // Two different lengths are an attack, or nonsense.
                if request.length.is_some() {
                    return None;
                }
                request.length = Some(value.parse().ok()?);
            } else if name.eq_ignore_ascii_case("transfer-encoding") {
                return None;
            } else if name.eq_ignore_ascii_case("sec-websocket-key") {
                request.key = Some(value.into());
            } else if name.eq_ignore_ascii_case("range") {
                request.range = parse_range(value);
            }
        }
        Some(request)
    }

    pub fn parameter(&self, name: &str) -> Option<String> {
        let pairs = self.query.split('&').filter_map(|p| p.split_once('='));
        pairs.into_iter().find(|(n, _)| *n == name).map(|(_, value)| decode(value))
    }
}

fn parse_range(value: &str) -> Option<(Option<u64>, Option<u64>)> {
    let (from, to) = value.strip_prefix("bytes=")?.split_once('-')?;
    let number = |t: &str| if t.is_empty() { Some(None) } else { t.parse().ok().map(Some) };
    let range = (number(from)?, number(to)?);
    (range != (None, None)).then_some(range)
}

/// `%D9%85` back to letters.
pub fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let (mut out, mut at) = (Vec::with_capacity(bytes.len()), 0);
    while at < bytes.len() {
        let digit = |i: usize| char::from(*bytes.get(i)?).to_digit(16);
        if bytes[at] == b'%'
            && let (Some(high), Some(low)) = (digit(at + 1), digit(at + 2))
        {
            out.push((high * 16 + low) as u8);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out += &format!("%{byte:02X}");
        }
    }
    out
}

pub fn json(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            // `<` so that it is harmless even inside a page.
            c if c.is_control() || matches!(c, '<' | '\u{2028}' | '\u{2029}') => {
                out += &format!("\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out + "\""
}

/// The head of an answer. `more` are further lines, each with its `\r\n`.
pub fn head(status: &str, kind: &str, length: u64, more: &str) -> String {
    let more = format!("Cache-Control: no-store\r\n{more}");
    any_head(status, kind, length, &more)
}

/// For a picture whose address changes when the picture does.
pub fn answer_to_keep(to: &mut impl Write, kind: &str, body: &[u8]) {
    let head = any_head("200 OK", kind, body.len() as u64, "Cache-Control: private, max-age=604800\r\n");
    let _ = to.write_all(head.as_bytes()).and_then(|()| to.write_all(body)).and_then(|()| to.flush());
}

fn any_head(status: &str, kind: &str, length: u64, more: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {length}\r\nConnection: close\r\n\
         X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n\
         X-Frame-Options: DENY\r\n{more}\r\n"
    )
}

pub fn answer(to: &mut impl Write, status: &str, kind: &str, body: &[u8]) {
    answer_page(to, status, kind, body, "'self' wss:");
}

/// `reach`: where the page may connect to.
pub fn answer_page(to: &mut impl Write, status: &str, kind: &str, body: &[u8], reach: &str) {
    let policy = format!(
        "Content-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; \
         style-src 'unsafe-inline'; img-src 'self' blob: data:; media-src 'self'; \
         connect-src {reach}; base-uri 'none'; form-action 'none'\r\n"
    );
    let _ = to.write_all(head(status, kind, body.len() as u64, &policy).as_bytes());
    let _ = to.write_all(body);
    let _ = to.flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn read(from: &mut impl Read) -> Option<Request> {
        Request::read(from, Instant::now() + Duration::from_secs(60))
    }

    #[test]
    fn requests() {
        let text = "POST /x/file?name=%D9%85%20a.txt&n=2 HTTP/1.1\r\nHost: a\r\ncontent-length: 3\r\n\r\nabc";
        let request = read(&mut text.as_bytes()).unwrap();
        assert_eq!((&*request.method, &*request.path, request.length), ("POST", "/x/file", Some(3)));
        assert_eq!(request.parameter("name").as_deref(), Some("م a.txt"));
        assert_eq!((request.parameter("m"), &*request.body), (None, &b"abc"[..]));
        for bad in [
            "",
            "GET / HTTP/1.1\r\n",
            "GET x HTTP/1.1\r\n\r\n",
            "GET / HTTP/2\r\n\r\n",
            "POST / HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\n",
            "POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n",
            "POST / HTTP/1.1\r\nContent-Length: -1\r\n\r\n",
        ] {
            assert_eq!(read(&mut bad.as_bytes()), None, "{bad}");
        }
        assert_eq!(read(&mut "x".repeat(100_000).as_bytes()), None);
        // One byte after the other, for ever.
        let begun = Instant::now();
        let mut slow = std::io::repeat(b'x').take(u64::MAX);
        struct Slow<'a>(&'a mut dyn Read);
        impl Read for Slow<'_> {
            fn read(&mut self, to: &mut [u8]) -> std::io::Result<usize> {
                std::thread::sleep(Duration::from_millis(5));
                self.0.read(&mut to[..1])
            }
        }
        assert_eq!(Request::read(&mut Slow(&mut slow), begun + Duration::from_millis(50)), None);
        assert!(begun.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn small_parts() {
        assert_eq!(parse_range("bytes=0-1"), Some((Some(0), Some(1))));
        assert_eq!(parse_range("bytes=-5"), Some((None, Some(5))));
        assert_eq!(parse_range("bytes=-"), None);
        assert_eq!(decode("%4"), "%4");
        assert_eq!(decode(&encode("ملف 1%.pdf")), "ملف 1%.pdf");
        assert_eq!(json("a\"\\\n<"), r#""a\"\\\u000a\u003c""#);
    }
}
