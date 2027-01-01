//! Files and folders as one ZIP file that is made while it is being sent.
//!
//! Nothing is compressed: films and photos would not get smaller, and this way
//! the length is known before the first byte, so that the phone can show how far
//! it is and notices when something is missing. Files are packed as Deflate
//! blocks that only store, because some phones cannot unpack a ZIP file with
//! plain stored files whose checksum comes afterwards.

use std::fs::File;
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::path::{Path, PathBuf};

use crate::folder::dos_time;

/// The most one Deflate block can store.
const BLOCK: u64 = 0xFFFF;
/// From here on a number needs the larger form, ZIP64.
const LARGE: u64 = 0xFFFF_FFFF;

struct Member {
    /// With `/` between folders, and at the end of one.
    name: String,
    from: Source,
    size: u64,
    time: u32,
}

enum Source {
    Folder,
    File(PathBuf),
    Text(Vec<u8>),
}

#[derive(Default)]
pub struct Zip {
    members: Vec<Member>,
}

const fn table() -> [u32; 256] {
    let mut table = [0; 256];
    let mut at = 0;
    while at < 256 {
        let (mut crc, mut bit) = (at as u32, 0);
        while bit < 8 {
            crc = if crc & 1 == 1 { crc >> 1 ^ 0xEDB8_8320 } else { crc >> 1 };
            bit += 1;
        }
        table[at] = crc;
        at += 1;
    }
    table
}

static TABLE: [u32; 256] = table();

fn add_to_crc(crc: u32, data: &[u8]) -> u32 {
    data.iter().fold(crc, |crc, byte| crc >> 8 ^ TABLE[usize::from(crc as u8 ^ byte)])
}

impl Member {
    fn is_folder(&self) -> bool {
        matches!(self.from, Source::Folder)
    }

    fn packed(&self) -> u64 {
        if self.is_folder() { 0 } else { self.size + 5 * self.size.div_ceil(BLOCK).max(1) }
    }

    fn is_large(&self) -> bool {
        self.packed() >= LARGE
    }

    /// What the heads here and at the end have in common, up to the lengths.
    fn facts(&self, is_large: bool, crc: u32, sizes: (u32, u32)) -> Vec<u8> {
        let mut out = Vec::with_capacity(26);
        // The checksum follows the data; names are UTF-8.
        let flags: u16 = if self.is_folder() { 0x800 } else { 0x808 };
        let method: u16 = if self.is_folder() { 0 } else { 8 };
        for number in [if is_large { 45 } else { 20 }, flags, method] {
            out.extend(number.to_le_bytes());
        }
        for number in [self.time, crc, sizes.0, sizes.1] {
            out.extend(number.to_le_bytes());
        }
        out.extend((self.name.len() as u16).to_le_bytes());
        out
    }

    fn head(&self) -> Vec<u8> {
        let is_large = self.is_large();
        let size = if is_large { u32::MAX } else { 0 };
        let mut out = b"PK\x03\x04".to_vec();
        out.extend(self.facts(is_large, 0, (size, size)));
        let extra: &[u8] = if is_large { &[1, 0, 16, 0] } else { &[] };
        out.extend((if is_large { 20u16 } else { 0 }).to_le_bytes());
        out.extend(self.name.as_bytes());
        out.extend(extra);
        out.resize(out.len() + if is_large { 16 } else { 0 }, 0);
        out
    }

    /// The checksum and sizes, after the data.
    fn tail(&self, crc: u32) -> Vec<u8> {
        if self.is_folder() {
            return Vec::new();
        }
        let mut out = b"PK\x07\x08".to_vec();
        out.extend(crc.to_le_bytes());
        for size in [self.packed(), self.size] {
            if self.is_large() {
                out.extend(size.to_le_bytes());
            } else {
                out.extend((size as u32).to_le_bytes());
            }
        }
        out
    }

    /// The line in the directory at the end of the file.
    fn line(&self, crc: u32, offset: u64) -> Vec<u8> {
        let mut extra = Vec::new();
        let mut short = |number: u64, is_large: bool| {
            if is_large {
                extra.extend(number.to_le_bytes());
                u32::MAX
            } else {
                number as u32
            }
        };
        let is_large = self.is_large();
        let size = short(self.size, is_large);
        let packed = short(self.packed(), is_large);
        let offset = short(offset, offset >= LARGE);
        let needs_45 = !extra.is_empty();
        let mut out = b"PK\x01\x02\x2D\0".to_vec();
        out.extend(self.facts(needs_45, crc, (packed, size)));
        out.extend((if needs_45 { extra.len() as u16 + 4 } else { 0 }).to_le_bytes());
        // No remark, first disk, no inner attributes.
        out.extend([0; 6]);
        out.extend((if self.is_folder() { 0x10u32 } else { 0 }).to_le_bytes());
        out.extend(offset.to_le_bytes());
        out.extend(self.name.as_bytes());
        if needs_45 {
            out.extend(1u16.to_le_bytes());
            out.extend((extra.len() as u16).to_le_bytes());
            out.extend(extra);
        }
        out
    }

    fn whole(&self) -> u64 {
        (self.head().len() + self.tail(0).len()) as u64 + self.packed()
    }
}

/// The end of the whole file.
fn end(count: u64, start: u64, length: u64) -> Vec<u8> {
    let mut out = Vec::new();
    if count >= 0xFFFF || start >= LARGE || length >= LARGE {
        out.extend(b"PK\x06\x06");
        out.extend(44u64.to_le_bytes());
        out.extend([45, 0, 45, 0]);
        out.extend([0; 8]);
        for number in [count, count, length, start] {
            out.extend(number.to_le_bytes());
        }
        out.extend(b"PK\x06\x07\0\0\0\0");
        out.extend((start + length).to_le_bytes());
        out.extend(1u32.to_le_bytes());
    }
    let count = count.min(0xFFFF) as u16;
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend(count.to_le_bytes());
    out.extend(count.to_le_bytes());
    out.extend((length.min(LARGE) as u32).to_le_bytes());
    out.extend((start.min(LARGE) as u32).to_le_bytes());
    out.extend([0, 0]);
    out
}

impl Zip {
    pub fn folder(&mut self, name: &str, modified: u64) {
        let name = format!("{}/", name.replace('\\', "/"));
        self.members.push(Member { name, from: Source::Folder, size: 0, time: dos_time(modified) });
    }

    pub fn file(&mut self, name: &str, path: &Path, size: u64, modified: u64) {
        let (name, from) = (name.replace('\\', "/"), Source::File(path.into()));
        self.members.push(Member { name, from, size, time: dos_time(modified) });
    }

    pub fn text(&mut self, name: &str, text: String) {
        let (size, from) = (text.len() as u64, Source::Text(text.into_bytes()));
        self.members.push(Member { name: name.into(), from, size, time: dos_time(0) });
    }

    /// Of the finished file.
    pub fn length(&self) -> u64 {
        let (mut offset, mut directory) = (0, 0);
        for member in &self.members {
            directory += member.line(0, offset).len() as u64;
            offset += member.whole();
        }
        offset + directory + end(self.members.len() as u64, offset, directory).len() as u64
    }

    /// `goes_on` is asked before every block. A file that cannot be read, or
    /// that became shorter, is an error: the phone must not get half of it.
    pub fn write(&self, to: &mut dyn Write, goes_on: &mut dyn FnMut() -> bool) -> Result<()> {
        let (mut offset, mut directory) = (0, Vec::new());
        let mut buffer = vec![0; BLOCK as usize];
        for member in &self.members {
            to.write_all(&member.head())?;
            let mut file;
            let mut text;
            let source: Option<&mut dyn Read> = match &member.from {
                Source::Folder => None,
                Source::File(path) => {
                    file = File::open(path)?;
                    Some(&mut file)
                }
                Source::Text(bytes) => {
                    text = &**bytes;
                    Some(&mut text)
                }
            };
            let mut crc = u32::MAX;
            if let Some(source) = source {
                let mut left = member.size;
                loop {
                    if !goes_on() {
                        return Err(ErrorKind::Interrupted.into());
                    }
                    let block = &mut buffer[..left.min(BLOCK) as usize];
                    source.read_exact(block)?;
                    left -= block.len() as u64;
                    let length = (block.len() as u16).to_le_bytes();
                    to.write_all(&[u8::from(left == 0), length[0], length[1], !length[0], !length[1]])?;
                    crc = add_to_crc(crc, block);
                    to.write_all(block)?;
                    if left == 0 {
                        break;
                    }
                }
            }
            to.write_all(&member.tail(!crc))?;
            directory.extend(member.line(!crc, offset));
            offset += member.whole();
        }
        to.write_all(&directory)?;
        to.write_all(&end(self.members.len() as u64, offset, directory.len() as u64))?;
        to.flush().map_err(|e| Error::new(e.kind(), e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_length_is_known_before() {
        let dir = tempfile::tempdir().unwrap();
        let mut zip = Zip::default();
        zip.folder("صور", 0);
        for size in [0usize, 1, 65_535, 65_536, 200_000] {
            let path = dir.path().join(format!("{size}.xml"));
            std::fs::write(&path, vec![size as u8; size]).unwrap();
            zip.file(&format!(r"صور\{size}.xml"), &path, size as u64, 0);
        }
        zip.text("note.txt", "x".into());
        let mut out = Vec::new();
        zip.write(&mut out, &mut || true).unwrap();
        assert_eq!(out.len() as u64, zip.length());
        // The reader for Office files wants the same format.
        let parts = crate::folder::contents::unzip(&out, &["صور/"]);
        assert_eq!(parts.iter().map(Vec::len).collect::<Vec<_>>(), [0, 1, 65_535, 65_536, 200_000]);
        assert!(parts[4].iter().all(|b| *b == 200_000u32 as u8));
        assert_eq!(!add_to_crc(u32::MAX, b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn a_file_that_shrank_is_not_sent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a");
        std::fs::write(&path, "123").unwrap();
        let mut zip = Zip::default();
        zip.file("a", &path, 4, 0);
        assert!(zip.write(&mut Vec::new(), &mut || true).is_err());
        assert!(zip.write(&mut Vec::new(), &mut || false).is_err());
    }

    #[test]
    fn large_numbers_use_the_larger_form() {
        let mut zip = Zip::default();
        zip.file("a", Path::new("a"), 5_000_000_000, 0);
        zip.file("b", Path::new("b"), 1, 0);
        let first = zip.members[0].whole();
        assert_eq!(first, (30 + 1 + 20 + 24) as u64 + 5_000_000_000 + 5 * 76_296);
        // b lies beyond 4 GB, so its place needs the larger form as well.
        assert_eq!(zip.members[1].line(0, first).len(), 46 + 1 + 4 + 8);
        assert_eq!(end(2, first, 100).len(), 56 + 20 + 22);
        assert_eq!(end(2, 100, 100).len(), 22);
    }
}
