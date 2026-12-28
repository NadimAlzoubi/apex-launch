//! NTFS change journal (USN) reader.
//!
//! Administrators read the journal directly. Standard users go through
//! `FSCTL_READ_UNPRIVILEGED_USN_JOURNAL` (Windows 10 1709 and later). Windows
//! blanks the file names there but keeps the folder ids, so those changes are
//! reported per folder. When neither works, the indexer falls back to
//! directory watching.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::io;
use std::ptr::{null, null_mut};

use super::Change;
use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_HANDLE_EOF, GENERIC_READ, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ExtendedFileIdType, FILE_FLAG_BACKUP_SEMANTICS, FILE_ID_128, FILE_ID_DESCRIPTOR,
    FILE_ID_DESCRIPTOR_0, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE, FileIdType,
    GetFinalPathNameByHandleW, OPEN_EXISTING, OpenFileById,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{
    FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_UNPRIVILEGED_USN_JOURNAL, FSCTL_READ_USN_JOURNAL,
    READ_USN_JOURNAL_DATA_V1, USN_JOURNAL_DATA_V0, USN_REASON_FILE_CREATE, USN_REASON_FILE_DELETE,
    USN_REASON_RENAME_NEW_NAME, USN_REASON_RENAME_OLD_NAME,
};

const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
const REASONS: u32 =
    USN_REASON_FILE_CREATE | USN_REASON_FILE_DELETE | USN_REASON_RENAME_OLD_NAME | USN_REASON_RENAME_NEW_NAME;

/// A position in one volume's journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checkpoint {
    pub journal_id: u64,
    pub next_usn: i64,
}

/// NTFS uses 64-bit file ids; ReFS may use 128-bit ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileId {
    Short(i64),
    Long([u8; 16]),
}

#[derive(Debug, PartialEq, Eq)]
struct Record {
    parent: FileId,
    /// Empty when read without administrator rights.
    name: String,
}

struct Handle(HANDLE);

// SAFETY: Win32 file handles may be used from any thread.
unsafe impl Send for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is owned by this value and closed only here.
        unsafe { CloseHandle(self.0) };
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn open(path: &str, access: u32) -> io::Result<Handle> {
    let path = wide(path);
    // SAFETY: `path` is NUL-terminated and outlives the call.
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            access,
            SHARE_ALL,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE { Err(io::Error::last_os_error()) } else { Ok(Handle(handle)) }
}

pub struct Journal {
    volume: Handle,
    /// `D:\` opened as a folder; `OpenFileById` needs it to find the volume.
    root: Handle,
    read_code: u32,
    checkpoint: Checkpoint,
    /// File id -> folder path. Cleared whenever a folder may have moved.
    folders: HashMap<FileId, Option<String>>,
    buffer: Vec<u64>,
}

impl Journal {
    /// Open the journal of drive `letter`, positioned at its end.
    pub fn open(letter: char) -> io::Result<Self> {
        let device = format!(r"\\.\{letter}:");
        let (volume, read_code) = match open(&device, GENERIC_READ) {
            Ok(volume) => (volume, FSCTL_READ_USN_JOURNAL),
            Err(_) => (open(&device, FILE_TRAVERSE)?, FSCTL_READ_UNPRIVILEGED_USN_JOURNAL),
        };
        let data = query(&volume)?;
        let mut journal = Self {
            volume,
            root: open(&format!("{letter}:\\"), 0)?,
            read_code,
            checkpoint: Checkpoint { journal_id: data.UsnJournalID, next_usn: data.NextUsn },
            folders: HashMap::new(),
            buffer: vec![0; 8192],
        };
        // Prove that reading is permitted before anyone relies on it.
        journal.read_batch()?;
        Ok(journal)
    }

    pub fn is_privileged(&self) -> bool {
        self.read_code == FSCTL_READ_USN_JOURNAL
    }

    pub fn checkpoint(&self) -> Checkpoint {
        self.checkpoint
    }

    /// Continue from an earlier position. Fails if the journal was recreated
    /// or has already discarded that position, so a full scan is needed.
    pub fn resume(&mut self, from: Checkpoint) -> io::Result<()> {
        let data = query(&self.volume)?;
        if from.journal_id != data.UsnJournalID
            || from.next_usn < data.FirstUsn
            || from.next_usn > data.NextUsn
        {
            return Err(io::Error::other("the change journal no longer covers the saved position"));
        }
        self.checkpoint = from;
        Ok(())
    }

    /// What was created, deleted or renamed since the last call, in order and
    /// without repeats.
    pub fn changes(&mut self) -> io::Result<Vec<Change>> {
        let mut changes = Vec::new();
        let mut seen = HashSet::new();
        self.folders.clear();
        loop {
            let before = self.checkpoint.next_usn;
            for record in self.read_batch()? {
                let volume_hint = self.root.0;
                let folder = self
                    .folders
                    .entry(record.parent)
                    .or_insert_with(|| folder_path(volume_hint, record.parent));
                if let Some(folder) = folder {
                    let change = if record.name.is_empty() {
                        Change::Folder(folder.clone())
                    } else {
                        Change::Path(super::join(folder, &record.name))
                    };
                    if seen.insert(change.clone()) {
                        changes.push(change);
                    }
                }
            }
            if self.checkpoint.next_usn == before {
                return Ok(changes);
            }
        }
    }

    fn read_batch(&mut self) -> io::Result<Vec<Record>> {
        let request = READ_USN_JOURNAL_DATA_V1 {
            StartUsn: self.checkpoint.next_usn,
            ReasonMask: REASONS,
            ReturnOnlyOnClose: 0,
            Timeout: 0,
            BytesToWaitFor: 0,
            UsnJournalID: self.checkpoint.journal_id,
            MinMajorVersion: 2,
            MaxMajorVersion: 3,
        };
        let mut returned = 0;
        // SAFETY: both buffers are valid for the sizes passed, and the u64
        // output buffer satisfies the alignment of USN records.
        let ok = unsafe {
            DeviceIoControl(
                self.volume.0,
                self.read_code,
                (&raw const request).cast::<c_void>(),
                size_of_val(&request) as u32,
                self.buffer.as_mut_ptr().cast(),
                size_of_val(self.buffer.as_slice()) as u32,
                &mut returned,
                null_mut(),
            )
        };
        if ok == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_HANDLE_EOF as i32) {
                return Ok(Vec::new());
            }
            return Err(error);
        }
        let bytes: Vec<u8> =
            self.buffer.iter().flat_map(|w| w.to_le_bytes()).take(returned as usize).collect();
        let (next_usn, records) = parse_records(&bytes);
        if let Some(next_usn) = next_usn {
            self.checkpoint.next_usn = next_usn;
        }
        Ok(records)
    }
}

fn query(volume: &Handle) -> io::Result<USN_JOURNAL_DATA_V0> {
    let mut data = USN_JOURNAL_DATA_V0::default();
    let mut returned = 0;
    // SAFETY: `data` is a valid output buffer of the size passed.
    let ok = unsafe {
        DeviceIoControl(
            volume.0,
            FSCTL_QUERY_USN_JOURNAL,
            null(),
            0,
            (&raw mut data).cast(),
            size_of_val(&data) as u32,
            &mut returned,
            null_mut(),
        )
    };
    if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(data) }
}

/// Current path of a folder id; `None` when it is gone or not accessible.
fn folder_path(volume_hint: HANDLE, id: FileId) -> Option<String> {
    let (kind, value) = match id {
        FileId::Short(id) => (FileIdType, FILE_ID_DESCRIPTOR_0 { FileId: id }),
        FileId::Long(id) => {
            (ExtendedFileIdType, FILE_ID_DESCRIPTOR_0 { ExtendedFileId: FILE_ID_128 { Identifier: id } })
        }
    };
    let descriptor =
        FILE_ID_DESCRIPTOR { dwSize: size_of::<FILE_ID_DESCRIPTOR>() as u32, Type: kind, Anonymous: value };
    // SAFETY: the descriptor is fully initialised and the hint handle is open.
    let handle =
        unsafe { OpenFileById(volume_hint, &descriptor, 0, SHARE_ALL, null(), FILE_FLAG_BACKUP_SEMANTICS) };
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }
    let handle = Handle(handle);
    let mut buffer = vec![0u16; 1024];
    loop {
        // SAFETY: the buffer length passed matches the allocation.
        let length =
            unsafe { GetFinalPathNameByHandleW(handle.0, buffer.as_mut_ptr(), buffer.len() as u32, 0) }
                as usize;
        if length == 0 {
            return None;
        }
        if length < buffer.len() {
            let path = String::from_utf16(&buffer[..length]).ok()?;
            return Some(path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned());
        }
        buffer.resize(length + 1, 0);
    }
}

fn number<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..at + N)?.try_into().ok()
}

/// Decode an FSCTL output buffer: the next USN, then packed records.
fn parse_records(bytes: &[u8]) -> (Option<i64>, Vec<Record>) {
    let next_usn = number(bytes, 0).map(i64::from_le_bytes);
    let mut records = Vec::new();
    let mut rest = bytes.get(8..).unwrap_or_default();
    while let Some(length) = number(rest, 0).map(u32::from_le_bytes) {
        let length = length as usize;
        if length < 8 {
            break;
        }
        let Some(record) = rest.get(..length) else { break };
        records.extend(parse_record(record));
        rest = &rest[length..];
    }
    (next_usn, records)
}

fn parse_record(record: &[u8]) -> Option<Record> {
    // V2 and V3 differ in the width of the two file ids at offset 8.
    let (parent, names_at) = match u16::from_le_bytes(number(record, 4)?) {
        2 => (FileId::Short(i64::from_le_bytes(number(record, 16)?)), 56),
        3 => (FileId::Long(number(record, 24)?), 72),
        _ => return None,
    };
    let name_length = u16::from_le_bytes(number(record, names_at)?) as usize;
    let name_offset = u16::from_le_bytes(number(record, names_at + 2)?) as usize;
    let units: Vec<u16> = record
        .get(name_offset..name_offset + name_length)?
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    // An unreadable name is treated like a blank one: re-list the folder.
    Some(Record { parent, name: String::from_utf16(&units).unwrap_or_default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(version: u16, name: &str) -> Vec<u8> {
        let header = if version == 2 { 60 } else { 76 };
        let name: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let length = (header + name.len()).next_multiple_of(8);
        let mut bytes = vec![0u8; length];
        bytes[..4].copy_from_slice(&(length as u32).to_le_bytes());
        bytes[4..6].copy_from_slice(&version.to_le_bytes());
        bytes[if version == 2 { 16 } else { 24 }] = 7;
        bytes[header - 4..header - 2].copy_from_slice(&(name.len() as u16).to_le_bytes());
        bytes[header - 2..header].copy_from_slice(&(header as u16).to_le_bytes());
        bytes[header..header + name.len()].copy_from_slice(&name);
        bytes
    }

    #[test]
    fn parses_both_record_versions() {
        let mut buffer = 42i64.to_le_bytes().to_vec();
        buffer.extend(record(2, "تقرير.pdf"));
        buffer.extend(record(3, "b"));
        buffer.extend(record(2, ""));
        let (next, records) = parse_records(&buffer);
        assert_eq!(next, Some(42));
        let mut long = [0; 16];
        long[0] = 7;
        assert_eq!(
            records,
            [
                Record { parent: FileId::Short(7), name: "تقرير.pdf".into() },
                Record { parent: FileId::Long(long), name: "b".into() },
                Record { parent: FileId::Short(7), name: String::new() },
            ]
        );
    }

    #[test]
    fn malformed_buffers_do_not_panic() {
        assert_eq!(parse_records(&[]).0, None);
        let mut buffer = 1i64.to_le_bytes().to_vec();
        buffer.extend(record(2, "name"));
        for length in 0..buffer.len() {
            parse_records(&buffer[..length]);
        }
        let mut corrupt = buffer.clone();
        corrupt[8..12].copy_from_slice(&0u32.to_le_bytes());
        assert!(parse_records(&corrupt).1.is_empty());
        buffer[8 + 56..8 + 58].copy_from_slice(&u16::MAX.to_le_bytes());
        assert!(parse_records(&buffer).1.is_empty());
    }

    /// Uses the real journal of the temp drive; skips itself where unavailable.
    #[test]
    fn reports_real_changes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let root = root.to_str().unwrap().trim_start_matches(r"\\?\");
        let mut journal = match Journal::open(root.chars().next().unwrap()) {
            Ok(journal) => journal,
            Err(e) => return eprintln!("skipped: no USN journal access ({e})"),
        };
        eprintln!("journal opened, privileged: {}", journal.is_privileged());
        std::fs::create_dir(dir.path().join("folder")).unwrap();
        std::fs::write(dir.path().join("folder/old.txt"), "x").unwrap();
        std::fs::rename(dir.path().join("folder/old.txt"), dir.path().join("folder/new.txt")).unwrap();
        let changes = journal.changes().unwrap();
        let folder = format!("{root}\\folder");
        let expected = if journal.is_privileged() {
            vec![
                Change::Path(folder.clone()),
                Change::Path(format!("{folder}\\old.txt")),
                Change::Path(format!("{folder}\\new.txt")),
            ]
        } else {
            vec![Change::Folder(root.to_owned()), Change::Folder(folder)]
        };
        for change in expected {
            assert!(changes.contains(&change), "{change:?} missing from {changes:?}");
        }
    }
}
