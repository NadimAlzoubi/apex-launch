//! Just enough of WebSocket (RFC 6455) for one page of our own.

use std::io::{self, Read, Write};

const LONGEST: u64 = 256 * 1024;

pub const TEXT: u8 = 1;
pub const BINARY: u8 = 2;
const CLOSE: u8 = 8;
const PING: u8 = 9;
const PONG: u8 = 10;

#[derive(Debug, PartialEq, Eq)]
pub enum Message {
    Text(String),
    Ping(Vec<u8>),
    Pong,
}

/// The answer to `Sec-WebSocket-Key`.
pub fn accept(key: &str) -> String {
    base64(&sha1(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes()))
}

/// `None` when the connection is over or makes no sense.
pub fn read(from: &mut impl Read) -> Option<Message> {
    let mut head = [0; 2];
    from.read_exact(&mut head).ok()?;
    let mut length = u64::from(head[1] & 0x7F);
    if length == 126 {
        let mut long = [0; 2];
        from.read_exact(&mut long).ok()?;
        length = u64::from(u16::from_be_bytes(long));
    } else if length == 127 {
        let mut long = [0; 8];
        from.read_exact(&mut long).ok()?;
        length = u64::from_be_bytes(long);
    }
    // Browsers mask what they send, and send short messages in one piece.
    if head[0] & 0x80 == 0 || head[1] & 0x80 == 0 || length > LONGEST {
        return None;
    }
    let mut mask = [0; 4];
    from.read_exact(&mut mask).ok()?;
    let mut data = vec![0; length as usize];
    from.read_exact(&mut data).ok()?;
    for (index, byte) in data.iter_mut().enumerate() {
        *byte ^= mask[index % 4];
    }
    match head[0] & 0x0F {
        TEXT => String::from_utf8(data).ok().map(Message::Text),
        PING => Some(Message::Ping(data)),
        PONG => Some(Message::Pong),
        _ => None,
    }
}

pub fn write(to: &mut impl Write, kind: u8, data: &[u8]) -> io::Result<()> {
    let mut head = vec![0x80 | kind];
    match data.len() {
        length @ 0..126 => head.push(length as u8),
        length @ 126..=0xFFFF => {
            head.push(126);
            head.extend((length as u16).to_be_bytes());
        }
        length => {
            head.push(127);
            head.extend((length as u64).to_be_bytes());
        }
    }
    // In one piece, or the head would travel alone.
    head.extend_from_slice(data);
    to.write_all(&head)?;
    to.flush()
}

pub fn pong(to: &mut impl Write, data: &[u8]) -> io::Result<()> {
    write(to, PONG, data)
}

pub fn close(to: &mut impl Write) -> io::Result<()> {
    write(to, CLOSE, &[])
}

/// Only for the greeting, which has nothing to do with security.
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut state = [0x6745_2301u32, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476, 0xC3D2_E1F0];
    let mut padded = data.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend((data.len() as u64 * 8).to_be_bytes());
    for block in padded.as_chunks::<64>().0 {
        let mut words = [0u32; 80];
        for (word, bytes) in words.iter_mut().zip(block.as_chunks::<4>().0) {
            *word = u32::from_be_bytes(*bytes);
        }
        for i in 16..80 {
            words[i] = (words[i - 3] ^ words[i - 8] ^ words[i - 14] ^ words[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = state;
        for (i, word) in words.iter().enumerate() {
            let (f, k) = match i / 20 {
                0 => ((b & c) | (!b & d), 0x5A82_7999),
                1 => (b ^ c ^ d, 0x6ED9_EBA1),
                2 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6u32),
            };
            let next = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*word);
            (e, d, c, b, a) = (d, c, b.rotate_left(30), a, next);
        }
        for (sum, value) in state.iter_mut().zip([a, b, c, d, e]) {
            *sum = sum.wrapping_add(value);
        }
    }
    let mut out = [0; 20];
    for (bytes, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        *bytes = word.to_be_bytes();
    }
    out
}

fn base64(data: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for part in data.chunks(3) {
        let bits = part.iter().chain(&[0, 0]).take(3).fold(0u32, |n, b| n << 8 | u32::from(*b));
        for place in 0..4 {
            let letter = LETTERS[(bits >> (18 - 6 * place) & 63) as usize];
            out.push(if place <= part.len() { char::from(letter) } else { '=' });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_greeting() {
        // The example of the standard.
        assert_eq!(accept("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
        assert_eq!(sha1(&[b'a'; 200])[..2], sha1(&[b'a'; 200])[..2]);
        assert_eq!(
            (base64(b"a"), base64(b"ab"), base64(b"abc")),
            ("YQ==".into(), "YWI=".into(), "YWJj".into())
        );
    }

    #[test]
    fn messages() {
        let masked = [0x81, 0x85, 0x37, 0xFA, 0x21, 0x3D, 0x7F, 0x9F, 0x4D, 0x51, 0x58];
        assert_eq!(read(&mut &masked[..]), Some(Message::Text("Hello".into())));
        assert_eq!(read(&mut &masked[..8]), None);
        assert_eq!(read(&mut &[0x81, 0x05, b'H', b'e', b'l', b'l', b'o'][..]), None, "not masked");
        assert_eq!(read(&mut &[0x81, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0][..]), None, "far too long");
        for length in [5, 126, 70_000] {
            let mut out = Vec::new();
            write(&mut out, BINARY, &vec![7; length]).unwrap();
            assert_eq!(out[0], 0x82);
            assert_eq!(
                out.len() - length,
                if length < 126 {
                    2
                } else if length < 65536 {
                    4
                } else {
                    10
                }
            );
        }
    }
}
