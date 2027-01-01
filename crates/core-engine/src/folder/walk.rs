//! Reading a whole folder tree with many threads.
//!
//! On a network share nearly all the time goes into waiting for answers, so many
//! folders are asked for at once. Each request fetches as many entries as fit,
//! together with size and date, so nothing has to be looked up afterwards.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Instant, SystemTime};

use parking_lot::{Condvar, Mutex, RwLock};
use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FIND_FIRST_EX_LARGE_FETCH, FindClose,
    FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FindNextFileW, GetDriveTypeW, WIN32_FIND_DATAW,
};

use crate::filters::Kind;
use crate::os;

/// Online-only files (OneDrive and the like) are downloaded when read.
const NOT_LOCAL: u32 = 0x1000 | 0x0004_0000 | 0x0040_0000;
const TAG_SYMLINK: u32 = 0xA000_000C;
const TAG_JUNCTION: u32 = 0xA000_0003;
const DRIVE_REMOTE: u32 = 4;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Entry {
    name_at: u32,
    name_length: u16,
    pub kind: Kind,
    /// False for files that would have to be downloaded first.
    pub is_local: bool,
    pub folder: u32,
    pub size: u64,
    /// 100 ns steps since 1601, as Windows counts.
    pub modified: u64,
}

#[derive(Serialize, Deserialize)]
pub struct Folder {
    /// Below the root; empty for the root itself.
    pub path: Box<str>,
    pub depth: u16,
}

/// Everything found so far. Names share one buffer to keep millions of them small.
#[derive(Default, Serialize, Deserialize)]
pub struct Catalog {
    names: String,
    pub entries: Vec<Entry>,
    pub folders: Vec<Folder>,
}

impl Catalog {
    pub fn name(&self, entry: &Entry) -> &str {
        &self.names[entry.name_at as usize..][..usize::from(entry.name_length)]
    }

    /// Add an entry; false when there is no room for more names.
    pub fn push(&mut self, name: &str, entry: Entry) -> bool {
        let (Ok(name_at), Ok(name_length)) = (u32::try_from(self.names.len()), u16::try_from(name.len()))
        else {
            return false;
        };
        self.names.push_str(name);
        self.entries.push(Entry { name_at, name_length, ..entry });
        true
    }
}

struct Listed {
    name: String,
    is_folder: bool,
    /// A link: shown, but not followed.
    is_link: bool,
    is_local: bool,
    size: u64,
    modified: u64,
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<u32>,
    /// Folders waiting or being read.
    open: usize,
}

pub struct Walk {
    pub root: String,
    pub subfolders: bool,
    pub is_remote: bool,
    pub catalog: RwLock<Catalog>,
    queue: Mutex<Queue>,
    changed: Condvar,
    cancelled: AtomicBool,
    done: AtomicBool,
    /// Why the root itself could not be read.
    pub problem: Mutex<Option<String>>,
    pub unreadable: AtomicUsize,
    /// The connection or the drive went away, so a part is missing.
    lost: Mutex<Option<String>>,
    pub began: SystemTime,
    started: Instant,
    /// How long reading took, once it is done.
    pub milliseconds: AtomicU64,
}

/// Stops the threads when dropped.
pub struct Running(pub Arc<Walk>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.cancelled.store(true, Ordering::Relaxed);
        self.0.changed.notify_all();
    }
}

pub fn is_remote(root: &str) -> bool {
    if root.starts_with(r"\\") {
        return true;
    }
    let drive = os::wide(root.get(..3).unwrap_or(root));
    // SAFETY: a NUL-terminated string.
    unsafe { GetDriveTypeW(drive.as_ptr()) == DRIVE_REMOTE }
}

/// `\\server` without a share.
fn server_only(root: &str) -> Option<&str> {
    root.strip_prefix(r"\\").filter(|rest| !rest.is_empty() && !rest.contains('\\'))
}

pub fn join(root: &str, relative: &str) -> String {
    if relative.is_empty() { root.into() } else { format!("{}\\{relative}", root.trim_end_matches('\\')) }
}

/// Paths longer than 260 characters need this form.
pub fn extended(path: &str) -> String {
    match path.strip_prefix(r"\\") {
        Some(rest) if !rest.starts_with(['?', '.']) => format!(r"\\?\UNC\{rest}"),
        Some(_) => path.into(),
        None => format!(r"\\?\{path}"),
    }
}

impl Walk {
    fn new(root: String, subfolders: bool, catalog: Catalog, queue: Queue) -> Self {
        Self {
            is_remote: is_remote(&root),
            root,
            subfolders,
            catalog: RwLock::new(catalog),
            done: AtomicBool::new(queue.open == 0),
            queue: Mutex::new(queue),
            changed: Condvar::new(),
            cancelled: AtomicBool::new(false),
            problem: Mutex::new(None),
            unreadable: AtomicUsize::new(0),
            lost: Mutex::new(None),
            began: SystemTime::now(),
            started: Instant::now(),
            milliseconds: AtomicU64::new(0),
        }
    }

    /// Something that was read before, and remembered.
    pub fn finished(root: String, catalog: Catalog, unreadable: usize) -> Self {
        let walk = Self::new(root, true, catalog, Queue::default());
        walk.unreadable.store(unreadable, Ordering::Relaxed);
        walk
    }

    pub fn start(root: String, subfolders: bool) -> Running {
        let catalog = Catalog { folders: vec![Folder { path: "".into(), depth: 0 }], ..Catalog::default() };
        let queue = Queue { waiting: VecDeque::from([0]), open: 1 };
        let walk = Arc::new(Self::new(root, subfolders, catalog, queue));
        let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
        let threads = match (subfolders, walk.is_remote) {
            (false, _) => 1,
            (_, true) => 32,
            (_, false) => (cores * 2).clamp(4, 16),
        };
        let first = walk.clone();
        // One thread asks for the root. A server that does not answer then holds
        // up that one, not all of them.
        std::thread::spawn(move || {
            first.read_next();
            for _ in 1..threads {
                if first.is_done() {
                    break;
                }
                let other = first.clone();
                std::thread::spawn(move || while other.read_next() {});
            }
            while first.read_next() {}
        });
        Running(walk)
    }

    /// Why a part is missing that was there, if the folder went away meanwhile.
    pub fn lost(&self) -> Option<String> {
        let lost = self.lost.lock().clone();
        lost.or_else(|| {
            if server_only(&self.root).is_some() {
                return None;
            }
            // Without its drive, every folder is only "not found".
            std::fs::metadata(extended(&self.root)).err().map(|e| match e.raw_os_error() {
                Some(code) => os::describe(code as u32),
                None => e.to_string(),
            })
        })
    }

    pub fn is_done(&self) -> bool {
        self.done.load(Ordering::Acquire)
    }

    /// Read one folder; false when there is nothing left to do.
    fn read_next(&self) -> bool {
        let id = {
            let mut queue = self.queue.lock();
            loop {
                if self.cancelled.load(Ordering::Relaxed) || queue.open == 0 {
                    return false;
                }
                if let Some(id) = queue.waiting.pop_front() {
                    break id;
                }
                self.changed.wait(&mut queue);
            }
        };
        let relative = self.catalog.read().folders[id as usize].path.clone();
        let mut trouble = 0;
        let listed = match server_only(&self.root) {
            Some(server) if id == 0 => shares(server),
            _ => list(&join(&self.root, &relative), &self.cancelled, &mut trouble),
        };
        if let Err(code) = listed {
            trouble = code;
        }
        if is_lost(trouble) {
            self.lost.lock().get_or_insert_with(|| os::describe(trouble));
        }
        let found = match listed {
            Ok(listed) => self.add(id, &relative, listed),
            Err(code) if id == 0 => {
                *self.problem.lock() = Some(os::describe(code));
                Vec::new()
            }
            Err(_) => {
                self.unreadable.fetch_add(1, Ordering::Relaxed);
                Vec::new()
            }
        };
        let mut queue = self.queue.lock();
        queue.open = queue.open + found.len() - 1;
        let more = found.len();
        queue.waiting.extend(found);
        if queue.open == 0 {
            self.milliseconds.store(self.started.elapsed().as_millis() as u64, Ordering::Relaxed);
            self.done.store(true, Ordering::Release);
            self.changed.notify_all();
        } else if more > 1 {
            self.changed.notify_all();
        }
        true
    }

    /// Store the contents of one folder; returns the folders to read next.
    fn add(&self, id: u32, relative: &str, listed: Vec<Listed>) -> Vec<u32> {
        let mut next = Vec::new();
        let mut catalog = self.catalog.write();
        let depth = catalog.folders[id as usize].depth + 1;
        for item in listed {
            let entry = Entry {
                name_at: 0,
                name_length: 0,
                kind: if item.is_folder { Kind::Folder } else { Kind::of_file(&item.name) },
                is_local: item.is_local,
                folder: id,
                size: item.size,
                modified: item.modified,
            };
            if !catalog.push(&item.name, entry) {
                break;
            }
            if item.is_folder && !item.is_link && self.subfolders {
                let path = if relative.is_empty() { item.name } else { format!("{relative}\\{}", item.name) };
                next.push(catalog.folders.len() as u32);
                catalog.folders.push(Folder { path: path.into(), depth });
            }
        }
        next
    }
}

/// Not about one folder, but about the way to all of them.
fn is_lost(code: u32) -> bool {
    /// Device not ready, unplugged or gone; network path, name or connection
    /// missing, deleted, timed out, unreachable or reset.
    const CODES: [u32; 16] = [21, 51, 53, 54, 55, 59, 64, 67, 121, 1167, 1222, 1231, 1232, 1233, 1235, 1236];
    CODES.contains(&code)
}

/// `trouble` is set when only the beginning could be read.
fn list(folder: &str, cancelled: &AtomicBool, trouble: &mut u32) -> Result<Vec<Listed>, u32> {
    let pattern = os::wide(&extended(&join(folder, "*")));
    let mut data = WIN32_FIND_DATAW::default();
    let mut listed = Vec::new();
    // SAFETY: `pattern` is NUL-terminated, `data` has the type that the info
    // level asks for, and the search handle is closed.
    unsafe {
        let search = FindFirstFileExW(
            pattern.as_ptr(),
            FindExInfoBasic,
            (&raw mut data).cast(),
            FindExSearchNameMatch,
            std::ptr::null(),
            FIND_FIRST_EX_LARGE_FETCH,
        );
        if search == INVALID_HANDLE_VALUE {
            // An empty drive has not even "." and "..".
            return match os::last_error() {
                ERROR_FILE_NOT_FOUND => Ok(listed),
                0 => Err(ERROR_ACCESS_DENIED),
                code => Err(code),
            };
        }
        let mut result = Ok(());
        loop {
            listed.extend(entry(&data));
            if cancelled.load(Ordering::Relaxed) {
                break;
            }
            if FindNextFileW(search, &mut data) == 0 {
                let code = os::last_error();
                if code != ERROR_NO_MORE_FILES {
                    *trouble = code;
                    if listed.is_empty() {
                        result = Err(code);
                    }
                }
                break;
            }
        }
        FindClose(search);
        result.map(|()| listed)
    }
}

fn entry(data: &WIN32_FIND_DATAW) -> Option<Listed> {
    let length = data.cFileName.iter().position(|c| *c == 0).unwrap_or(data.cFileName.len());
    // Names that are not valid Unicode cannot be typed or displayed.
    let name = String::from_utf16(&data.cFileName[..length]).ok().filter(|n| n != "." && n != "..")?;
    let attributes = data.dwFileAttributes;
    let is_link = attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        && matches!(data.dwReserved0, TAG_SYMLINK | TAG_JUNCTION);
    let pair = |high: u32, low: u32| u64::from(high) << 32 | u64::from(low);
    Some(Listed {
        name,
        is_folder: attributes & FILE_ATTRIBUTE_DIRECTORY != 0,
        is_link,
        is_local: attributes & NOT_LOCAL == 0,
        size: pair(data.nFileSizeHigh, data.nFileSizeLow),
        modified: pair(data.ftLastWriteTime.dwHighDateTime, data.ftLastWriteTime.dwLowDateTime),
    })
}

/// The visible disk shares of a server, as folders.
fn shares(server: &str) -> Result<Vec<Listed>, u32> {
    use windows_sys::Win32::NetworkManagement::NetManagement::NetApiBufferFree;
    use windows_sys::Win32::Storage::FileSystem::{NetShareEnum, SHARE_INFO_1};
    /// STYPE_DISKTREE; administrative shares have a high bit set as well.
    const DISK: u32 = 0;
    let name = os::wide(server);
    let mut buffer: *mut u8 = std::ptr::null_mut();
    let (mut read, mut total) = (0, 0);
    // SAFETY: the buffer is allocated by the call, holds `read` structures and
    // is released with the function made for it.
    unsafe {
        let code = NetShareEnum(
            name.as_ptr(),
            1,
            &mut buffer,
            u32::MAX,
            &mut read,
            &mut total,
            std::ptr::null_mut(),
        );
        if buffer.is_null() {
            return if code == 0 { Ok(Vec::new()) } else { Err(code) };
        }
        let found = std::slice::from_raw_parts(buffer.cast::<SHARE_INFO_1>(), read as usize);
        let listed = found
            .iter()
            .filter(|s| s.shi1_type == DISK)
            .map(|s| Listed {
                name: os::from_pointer(s.shi1_netname),
                is_folder: true,
                is_link: false,
                is_local: true,
                size: 0,
                modified: 0,
            })
            .collect();
        NetApiBufferFree(buffer.cast());
        if code == 0 { Ok(listed) } else { Err(code) }
    }
}
