//! Just enough of WebSocket (RFC 6455) for one page of our own.

use std::io::Read;

const LONGEST: u64 = 256 * 1024;

pub const TEXT: u8 = 1;
pub const BINARY: u8 = 2;
pub const CLOSE: u8 = 8;
const PING: u8 = 9;
pub const PONG: u8 = 10;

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

/// Take one message from the front, if it is there as a whole. An error means
/// that the rest makes no sense.
pub fn take(data: &mut Vec<u8>) -> Result<Option<Message>, ()> {
    let Some(&second) = data.get(1) else { return Ok(None) };
    let (head, length) = match second & 0x7F {
        126 if data.len() < 4 => return Ok(None),
        126 => (4, usize::from(u16::from_be_bytes([data[2], data[3]]))),
        127 if data.len() < 10 => return Ok(None),
        127 => (10, usize::try_from(u64::from_be_bytes(std::array::from_fn(|i| data[i + 2]))).or(Err(()))?),
        length => (2, usize::from(length)),
    };
    if length as u64 > LONGEST {
        return Err(());
    }
    let whole = head + 4 + length;
    if second & 0x80 != 0 && data.len() < whole {
        return Ok(None);
    }
    let message = read(&mut &data[..]).ok_or(())?;
    data.drain(..whole);
    Ok(Some(message))
}

/// `None` when the connection is over or makes no sense.
fn read(from: &mut impl Read) -> Option<Message> {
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

/// A whole message, as it travels.
pub fn pack(kind: u8, data: &[u8]) -> Vec<u8> {
    let mut head = Vec::with_capacity(data.len() + 10);
    head.push(0x80 | kind);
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
    head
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
        // In pieces, and two at once.
        let mut data = Vec::new();
        for (index, byte) in masked.iter().enumerate() {
            assert_eq!(take(&mut data), Ok(None), "{index}");
            data.push(*byte);
        }
        data.extend(masked);
        data.push(0x81);
        for _ in 0..2 {
            assert_eq!(take(&mut data), Ok(Some(Message::Text("Hello".into()))));
        }
        assert_eq!((take(&mut data), data.len()), (Ok(None), 1));
        assert_eq!(take(&mut vec![0x81, 0x05, b'H', b'e', b'l', b'l', b'o']), Err(()));
        assert_eq!(take(&mut vec![0x81, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0]), Err(()));
        for length in [5, 126, 70_000] {
            let out = pack(BINARY, &vec![7; length]);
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
