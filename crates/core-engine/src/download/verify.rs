//! Is the finished file the one that was promised?

use std::io::Read;
use std::path::Path;

use crate::hash::{Digest, Sha256};

const BLOCK: usize = 1 << 20;

/// The SHA-256 of a file, read in blocks; `None` when it was stopped.
pub fn sha256(
    path: &Path,
    report: &mut dyn FnMut(u64),
    stopped: &dyn Fn() -> bool,
) -> std::io::Result<Option<Digest>> {
    let failed = || std::io::Error::other("Windows cannot compute SHA-256");
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new().ok_or_else(failed)?;
    let mut block = vec![0; BLOCK];
    let mut done = 0;
    loop {
        if stopped() {
            return Ok(None);
        }
        match file.read(&mut block)? {
            0 => return hash.finish().map(Some).ok_or_else(failed),
            count => {
                if !hash.add(&block[..count]) {
                    return Err(failed());
                }
                done += count as u64;
                report(done);
            }
        }
    }
}

/// 64 hexadecimal digits, with or without `sha256:` in front.
pub fn parse(text: &str) -> Option<Digest> {
    let digits = match text.split_at_checked(7) {
        Some((name, digits)) if name.eq_ignore_ascii_case("sha256:") => digits,
        _ => text,
    };
    if digits.len() != 64 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut digest = Digest::default();
    for (at, byte) in digest.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&digits[at * 2..at * 2 + 2], 16).ok()?;
    }
    Some(digest)
}

pub fn hex(digest: &Digest) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digests() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), "abc").unwrap();
        let text = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let digest = sha256(file.path(), &mut |_| {}, &|| false).unwrap().unwrap();
        assert_eq!(hex(&digest), text);
        assert_eq!(parse(&format!("SHA256:{}", text.to_uppercase())), Some(digest));
        assert_eq!((parse("abc"), parse(&"é".repeat(32))), (None, None));
        assert_eq!(sha256(file.path(), &mut |_| {}, &|| true).unwrap(), None);
    }
}
