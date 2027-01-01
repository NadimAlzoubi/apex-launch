//! The unfinished file, and the record that says which parts of it are there.
//!
//! A record is written beside the old one, forced to the disk and then put in
//! its place in one step: after a power cut there is the old or the new one,
//! never half of one. The data it speaks about reaches the disk first.

use std::fs::{File, OpenOptions};
use std::io::{Error, ErrorKind, Result, Write};
use std::os::windows::fs::FileExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::probe::Identity;
use crate::desk::free_name;
use crate::{hash, os, seal};

/// What follows is encrypted: an address can contain a password or a key.
const MAGIC: &[u8] = b"rustydash-download-2\n";
/// Before that, and with the first name of the program.
const OLD_MAGIC: &[u8] = b"apex-download-1\n";
const EXTENSION: &str = "download";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub url: String,
    /// What the finished file will be called, if that is still free then.
    pub name: String,
    pub folder: PathBuf,
    /// The unfinished file.
    pub part: PathBuf,
    pub identity: Identity,
    pub missing: Vec<(u64, u64)>,
    pub sha256: Option<hash::Digest>,
}

impl Record {
    fn is_sound(&self) -> bool {
        let size = self.identity.size.unwrap_or(u64::MAX);
        let in_order = self.missing.windows(2).all(|w| w[0].1 <= w[1].0);
        in_order && self.missing.iter().all(|(from, to)| from < to && *to <= size)
    }

    pub fn done(&self) -> u64 {
        let missing: u64 = self.missing.iter().map(|(from, to)| to - from).sum();
        self.identity.size.map_or(0, |size| size.saturating_sub(missing))
    }

    /// The unfinished file is there as it was left.
    pub fn has_part(&self) -> bool {
        let length = std::fs::metadata(&self.part).ok().filter(|m| m.is_file()).map(|m| m.len());
        length.is_some() && length == self.identity.size
    }
}

/// The place of one record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place(PathBuf);

impl Place {
    pub fn new(folder: &Path) -> Self {
        let mut number = [0; 8];
        if os::random(&mut number).is_err() {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
            number = (now.unwrap_or_default().as_nanos() as u64).to_le_bytes();
        }
        Self(folder.join(format!("{:016x}.{EXTENSION}", u64::from_le_bytes(number))))
    }

    pub fn save(&self, record: &Record) -> Result<()> {
        let bytes = postcard::to_stdvec(record).map_err(Error::other)?;
        let sealed = seal::protect(&bytes).ok_or_else(|| Error::other("Windows cannot encrypt"))?;
        let bytes = [MAGIC, &sealed].concat();
        if let Some(folder) = self.0.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let new = self.0.with_extension("new");
        let mut file = File::create(&new)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        // A virus scanner may hold the old one for a moment.
        let mut tries = 0;
        loop {
            match std::fs::rename(&new, &self.0) {
                Err(_) if tries < 10 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                result => return result,
            }
        }
    }

    pub fn load(&self) -> Option<Record> {
        let bytes = std::fs::read(&self.0).ok()?;
        let bytes = match bytes.strip_prefix(MAGIC) {
            Some(sealed) => seal::unprotect(sealed)?,
            None => bytes.strip_prefix(OLD_MAGIC)?.to_vec(),
        };
        let record: Record = postcard::from_bytes(&bytes).ok()?;
        record.is_sound().then_some(record)
    }

    pub fn remove(&self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// All records of earlier runs, the oldest first.
pub fn records(folder: &Path) -> Vec<(Place, Record)> {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path());
    let mut files: Vec<PathBuf> = files.filter(|p| p.extension().is_some_and(|e| e == EXTENSION)).collect();
    files.sort_by_cached_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
    files.into_iter().filter_map(|p| Place(p).load_with_place()).collect()
}

impl Place {
    fn load_with_place(self) -> Option<(Self, Record)> {
        let record = self.load()?;
        Some((self, record))
    }
}

/// The unfinished file. Every connection writes at its own position.
pub struct Sink(File);

impl Sink {
    /// A new file with a free name, as long as the finished one will be.
    pub fn create(folder: &Path, name: &str, size: Option<u64>) -> Result<(PathBuf, Self)> {
        std::fs::create_dir_all(folder)?;
        loop {
            let path = free_name(folder, name, "part");
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => {
                    let sink = Self(file);
                    if let Err(error) = sink.stretch(size) {
                        drop(sink);
                        let _ = std::fs::remove_file(&path);
                        return Err(error);
                    }
                    return Ok((path, sink));
                }
                // Somebody was faster.
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
    }

    fn stretch(&self, size: Option<u64>) -> Result<()> {
        if let Some(size) = size {
            os::allow_holes(&self.0);
            self.0.set_len(size)?;
        }
        Ok(())
    }

    pub fn open(path: &Path) -> Result<Self> {
        OpenOptions::new().write(true).open(path).map(Self)
    }

    pub fn write(&self, mut at: u64, mut data: &[u8]) -> Result<()> {
        while !data.is_empty() {
            match self.0.seek_write(data, at) {
                Ok(0) => return Err(ErrorKind::WriteZero.into()),
                Ok(count) => {
                    at += count as u64;
                    data = &data[count..];
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Force what was written to the disk.
    pub fn sync(&self) -> Result<()> {
        self.0.sync_data()
    }

    pub fn cut(&self, size: u64) -> Result<()> {
        self.0.set_len(size)?;
        self.0.sync_all()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_survive_and_damaged_ones_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let place = Place::new(dir.path());
        let mut record = Record {
            url: "https://a.example/ملف.zip".into(),
            name: "ملف.zip".into(),
            folder: dir.path().into(),
            part: dir.path().join("ملف.zip.part"),
            identity: Identity { size: Some(100), tag: Some("\"x\"".into()), modified: None },
            missing: vec![(10, 20), (50, 100)],
            sha256: Some([7; 32]),
        };
        place.save(&record).unwrap();
        record.missing = vec![(15, 20)];
        place.save(&record).unwrap();
        assert_eq!(records(dir.path()), [(place.clone(), record.clone())]);
        assert_eq!((record.done(), record.has_part()), (95, false));
        let bytes = std::fs::read(&place.0).unwrap();
        assert!(!bytes.windows(9).any(|w| w == b"a.example"), "the address is not readable");
        // As older versions wrote it.
        std::fs::write(&place.0, postcard::to_extend(&record, OLD_MAGIC.to_vec()).unwrap()).unwrap();
        assert_eq!(place.load().as_ref(), Some(&record));

        record.missing = vec![(50, 200)];
        place.save(&record).unwrap();
        assert_eq!(place.load(), None);
        let bytes = std::fs::read(&place.0).unwrap();
        std::fs::write(&place.0, &bytes[..bytes.len() / 2]).unwrap();
        assert!(records(dir.path()).is_empty());
    }

    #[test]
    fn writing_out_of_order() {
        let dir = tempfile::tempdir().unwrap();
        let (path, sink) = Sink::create(dir.path(), "a.bin", Some(6)).unwrap();
        assert_eq!(path, dir.path().join("a.bin.part"));
        sink.write(3, b"def").unwrap();
        sink.write(0, b"abc").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"abcdef");
        let (second, _) = Sink::create(dir.path(), "a.bin", None).unwrap();
        assert_ne!(second, path);
    }
}
