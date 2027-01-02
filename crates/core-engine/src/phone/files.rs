//! The drives and folders of this PC, for a phone that may see all of them,
//! and changes there, for one that may do that as well.

use std::collections::HashMap;
use std::ffi::c_void;
use std::io::ErrorKind;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant, UNIX_EPOCH};

use crossbeam_channel::unbounded;
use parking_lot::Mutex;
use rayon::prelude::*;
use windows_sys::Win32::Foundation::{ERROR_NOT_SAME_DEVICE, ERROR_SHARING_VIOLATION, HANDLE};
use windows_sys::Win32::Storage::FileSystem::{
    COPY_FILE_FAIL_IF_EXISTS, CopyFileExW, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM, GetDriveTypeW,
    GetVolumeInformationW,
};
use windows_sys::Win32::System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SetThreadErrorMode};

use super::http::{Request, json};
use super::serve::media_type;
use super::zip::Zip;
use super::{Shared, edit};
use crate::desk::{free_name, free_place, name_of, safe_name};
use crate::filters::Kind;
use crate::folder::{self, Order, Query, What, contents};
use crate::os;

/// More than anybody scrolls through on a phone.
const MOST_LISTED: usize = 20_000;
const MOST_HITS: usize = 500;
/// Files whose size and date are read for one question.
const MOST_READ: usize = 400_000;
/// A drive that is asleep or far away must not hold up the others.
const DRIVE_PATIENCE: Duration = Duration::from_millis(1500);
const READ_PATIENCE: Duration = Duration::from_secs(4);
const COUNT_PATIENCE: Duration = Duration::from_secs(8);
/// Files in one ZIP file, or in one copy.
const MOST_TOGETHER: usize = 200_000;
const LONGEST_PREVIEW: usize = 400 * 1024;
const LONGEST_SUBTITLES: usize = 4 * 1024 * 1024;
/// A finished job is shown for this long.
const SHOW_JOB: Duration = Duration::from_secs(12);
const MOST_JOBS: usize = 8;

/// These run something when they are opened.
const PROGRAMS: [&str; 30] = [
    "exe",
    "com",
    "scr",
    "bat",
    "cmd",
    "ps1",
    "psm1",
    "vbs",
    "vbe",
    "js",
    "jse",
    "wsf",
    "wsh",
    "msi",
    "msp",
    "reg",
    "lnk",
    "url",
    "hta",
    "cpl",
    "jar",
    "py",
    "pyw",
    "pif",
    "appx",
    "msix",
    "appinstaller",
    "scf",
    "chm",
    "application",
];

/// Besides pictures, sound and films, only these are opened on the screen of
/// the PC: anything else may run something.
const OPENED: [&str; 33] = [
    "pdf", "txt", "md", "log", "csv", "tsv", "json", "xml", "yaml", "yml", "toml", "ini", "srt", "vtt",
    "html", "htm", "svg", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "odp", "rtf", "epub",
    "zip", "rar", "7z", "tif", "tiff",
];

/// Passwords, keys, and what the browsers and this program know: no phone gets
/// to see these. Each below the folder that a variable names.
const PRIVATE: [(&str, &str); 22] = [
    ("LOCALAPPDATA", "RustyDash"),
    ("APPDATA", "RustyDash"),
    ("USERPROFILE", ".ssh"),
    ("USERPROFILE", ".gnupg"),
    ("USERPROFILE", ".aws"),
    ("USERPROFILE", ".azure"),
    ("USERPROFILE", ".kube"),
    ("USERPROFILE", ".git-credentials"),
    ("USERPROFILE", ".netrc"),
    ("USERPROFILE", "_netrc"),
    ("APPDATA", "gnupg"),
    ("APPDATA", r"Microsoft\Credentials"),
    ("APPDATA", r"Microsoft\Protect"),
    ("APPDATA", r"Microsoft\Vault"),
    ("LOCALAPPDATA", r"Microsoft\Credentials"),
    ("LOCALAPPDATA", r"Microsoft\Vault"),
    ("LOCALAPPDATA", r"Google\Chrome\User Data"),
    ("LOCALAPPDATA", r"Microsoft\Edge\User Data"),
    ("LOCALAPPDATA", r"BraveSoftware\Brave-Browser\User Data"),
    ("LOCALAPPDATA", r"Chromium\User Data"),
    ("APPDATA", "Opera Software"),
    ("APPDATA", r"Mozilla\Firefox\Profiles"),
];

static PRIVATE_KEYS: LazyLock<Vec<String>> = LazyLock::new(|| {
    PRIVATE.iter().filter_map(|(root, below)| Some(key(&whole(&variable(root)?.join(below))))).collect()
});

pub type Answer = Result<String, String>;

fn is_in(path: &str, folder: &str) -> bool {
    let folder = folder.trim_end_matches('\\');
    path.strip_prefix(folder).is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
}

fn key(path: &Path) -> String {
    let text = path.to_string_lossy();
    text.strip_prefix(r"\\?\").unwrap_or(&text).trim_end_matches('\\').to_lowercase()
}

/// Where this really is, whatever short names and links are in the way.
fn real(path: &Path) -> PathBuf {
    let Some((parent, name)) = path.parent().zip(path.file_name()) else { return path.into() };
    std::fs::canonicalize(parent).map_or_else(|_| path.into(), |parent| parent.join(name))
}

/// The same, and a link to a folder is that folder.
fn whole(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| real(path))
}

/// For a path without links in it.
fn is_private(path: &Path) -> bool {
    let key = key(path);
    PRIVATE_KEYS.iter().any(|private| is_in(&key, private))
}

fn refuse_private(path: &Path) -> Result<(), String> {
    if is_private(&whole(path)) { Err("This stays on the computer".into()) } else { Ok(()) }
}

fn variable(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute())
}

/// A folder of a drive, from what the phone sent.
fn folder_from(text: &str) -> Result<PathBuf, String> {
    let path = folder::root(text).ok_or("This folder does not exist")?;
    let bytes = path.as_bytes();
    // No servers, which this PC would then log on to, and no devices.
    let is_on_drive = bytes.len() > 2 && bytes[0].is_ascii_alphabetic() && &bytes[1..3] == br":\";
    if !is_on_drive || path[2..].contains(':') {
        return Err("This folder does not exist".into());
    }
    let path = PathBuf::from(path);
    refuse_private(&path)?;
    Ok(path)
}

pub fn explain(error: &std::io::Error) -> String {
    match error.kind() {
        ErrorKind::PermissionDenied => "Windows does not allow this".into(),
        ErrorKind::NotFound => "It does not exist any more".into(),
        ErrorKind::StorageFull => "Not enough room on this drive".into(),
        ErrorKind::AlreadyExists => "This name is taken".into(),
        _ if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) => {
            "Another program is using it".into()
        }
        _ => error.to_string(),
    }
}

fn with_name(why: &str, path: &Path) -> String {
    format!("{why}: {}", name_of(path))
}

fn allowed(is_allowed: bool, what: &str) -> Result<(), String> {
    if is_allowed { Ok(()) } else { Err(format!("{what} is switched off on the computer")) }
}

/// The file or folder that a number stands for, if this phone may still see it.
pub fn by_number(shared: &Shared, number: Option<u64>) -> Option<PathBuf> {
    let (path, is_indexed) = shared.found.lock().get(number?)?;
    let may = shared.host.may_browse() || (is_indexed && shared.host.may_search());
    (may && refuse_private(&path).is_ok()).then(|| path.to_path_buf())
}

fn chosen(request: &Request, shared: &Shared) -> Result<Vec<PathBuf>, String> {
    let ids = request.parameter("ids").unwrap_or_default();
    let paths: Option<Vec<PathBuf>> = ids.split(',').map(|id| by_number(shared, id.parse().ok())).collect();
    paths.ok_or_else(|| "It does not exist any more".into())
}

// --- looking

/// What the page does with a file when it is tapped.
fn view(path: &Path, kind: Kind, name: &str) -> &'static str {
    match media_type(path).map(|t| t.split('/').next().unwrap_or_default()) {
        Some("image") => "image",
        Some("video") => "video",
        Some("audio") => "audio",
        _ if kind == Kind::Pdf => "pdf",
        _ if crate::sqlite::has_name(name) => "data",
        // Changed as it is; of every other document, only the text is shown.
        _ if kind == Kind::Code || has_text(name) => "edit",
        _ => edit::office(name).unwrap_or(if kind == Kind::Document && contents::is_searchable(kind, name) {
            "text"
        } else {
            ""
        }),
    }
}

fn has_text(name: &str) -> bool {
    let extension = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    const PLAIN: [&str; 30] = [
        "txt",
        "md",
        "markdown",
        "rst",
        "tex",
        "csv",
        "tsv",
        "log",
        "ini",
        "inf",
        "cfg",
        "conf",
        "config",
        "properties",
        "srt",
        "vtt",
        "ass",
        "svg",
        "env",
        "nfo",
        "reg",
        "vbs",
        "gitignore",
        "editorconfig",
        "diff",
        "patch",
        "ics",
        "vcf",
        "m3u",
        "m3u8",
    ];
    extension.is_some_and(|e| PLAIN.contains(&&*e))
}

fn kind_name(kind: Kind, name: &str) -> &'static str {
    match kind {
        Kind::Folder => "folder",
        Kind::App => "app",
        Kind::Pdf => "pdf",
        Kind::Document => "doc",
        Kind::Code => "code",
        Kind::Image => "image",
        Kind::Audio => "audio",
        Kind::Video => "video",
        Kind::Archive => "zip",
        Kind::Other if is_program(name) => "app",
        Kind::Other => "other",
    }
}

fn is_opened(path: &Path) -> bool {
    let extension = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase());
    media_type(path).is_some() || extension.is_some_and(|e| OPENED.contains(&&*e))
}

fn is_program(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, e)| PROGRAMS.contains(&&*e.to_ascii_lowercase()))
}

struct Item {
    path: PathBuf,
    is_folder: bool,
    size: u64,
    /// Seconds since 1970.
    modified: u64,
    is_hidden: bool,
}

impl Item {
    fn new(path: PathBuf, facts: &std::fs::Metadata) -> Self {
        // A link to a folder is used like one.
        let is_folder = facts.is_dir() || (facts.is_symlink() && path.is_dir());
        let since = facts.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
        Self {
            is_folder,
            size: if is_folder { 0 } else { facts.len() },
            modified: since.map_or(0, |t| t.as_secs()),
            is_hidden: facts.file_attributes() & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0,
            path,
        }
    }

    fn read(path: &Path) -> Option<Self> {
        Some(Self::new(path.into(), &std::fs::metadata(path).ok()?))
    }

    /// `with_folder` for lists from many folders.
    fn write(&self, number: u64, with_folder: bool) -> String {
        let name = name_of(&self.path);
        let kind = if self.is_folder { Kind::Folder } else { Kind::of_file(&name) };
        let view = if self.is_folder { "" } else { view(&self.path, kind, &name) };
        let folder = self.path.parent().filter(|_| with_folder).map(|p| p.to_string_lossy().into_owned());
        format!(
            "{{\"id\":{number},\"name\":{},\"kind\":\"{}\",\"view\":\"{view}\",\"size\":{},\"time\":{}{}{}{}}}",
            json(&name),
            kind_name(kind, &name),
            self.size,
            self.modified,
            if self.is_hidden { ",\"hidden\":true" } else { "" },
            if self.is_folder || is_opened(&self.path) { "" } else { ",\"stays\":true" },
            folder.map_or(String::new(), |f| format!(",\"folder\":{}", json(&f))),
        )
    }
}

/// `is_indexed`: phones that may only search may also have these.
fn list(shared: &Shared, items: &[Item], with_folder: bool, is_indexed: bool, more: &str) -> String {
    let mut found = shared.found.lock();
    // In its own folder it is named, though nobody gets in.
    let items = items.iter().filter(|i| !with_folder || !is_private(&i.path));
    let items: Vec<String> = items.map(|i| i.write(found.number(&i.path, is_indexed), with_folder)).collect();
    format!("{{\"list\":[{}]{more}}}", items.join(","))
}

/// Label, type, and how full it is.
fn drive(path: &str) -> String {
    let (root, mut label) = (os::wide(path), [0u16; 64]);
    // SAFETY: the path is NUL-terminated, the buffer has the length given, and
    // every other result is left out. The mode is only for this short thread:
    // no "insert a disk" window on the PC.
    let (kind, is_ready) = unsafe {
        SetThreadErrorMode(SEM_FAILCRITICALERRORS, null_mut());
        let kind = GetDriveTypeW(root.as_ptr());
        let is_ready = GetVolumeInformationW(
            root.as_ptr(),
            label.as_mut_ptr(),
            label.len() as u32,
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
            0,
        );
        (kind, is_ready != 0)
    };
    let (free, size) = if is_ready { os::room(Path::new(path)) } else { (0, 0) };
    let kind = match kind {
        2 => "stick",
        4 => "network",
        5 => "disc",
        _ => "disk",
    };
    let label = json(&os::narrow(&label));
    format!(
        "{{\"path\":{},\"label\":{label},\"kind\":\"{kind}\",\"free\":{free},\"size\":{size}}}",
        json(path)
    )
}

/// Where browsing begins: the user's own folders, and the drives.
pub fn places(shared: &Shared) -> Answer {
    allowed(shared.host.may_browse(), "Browsing")?;
    let (sender, receiver) = unbounded();
    let letters = crate::browse::drives();
    for (at, path) in letters.iter().cloned().enumerate() {
        let sender = sender.clone();
        std::thread::spawn(move || sender.send((at, drive(&path))));
    }
    drop(sender);
    let until = Instant::now() + DRIVE_PATIENCE;
    let mut drives: Vec<Option<String>> = vec![None; letters.len()];
    while let Ok((at, text)) = receiver.recv_deadline(until) {
        drives[at] = Some(text);
    }
    let drives = drives.into_iter().zip(&letters).map(|(known, path)| {
        known.unwrap_or_else(|| format!("{{\"path\":{},\"label\":\"\",\"kind\":\"slow\"}}", json(path)))
    });
    let mut places = shared.host.places();
    places.push(("inbox", shared.inbox.clone()));
    let places = places.iter().filter(|(_, path)| path.is_dir());
    let places =
        places.map(|(key, path)| format!("{{\"key\":\"{key}\",\"path\":{}}}", json(&path.to_string_lossy())));
    Ok(format!(
        "{{\"places\":[{}],\"drives\":[{}]}}",
        places.collect::<Vec<_>>().join(","),
        drives.collect::<Vec<_>>().join(",")
    ))
}

/// What is in one folder. The phone sorts and filters it.
pub fn folder(request: &Request, shared: &Shared) -> Answer {
    allowed(shared.host.may_browse(), "Browsing")?;
    let path = folder_from(&request.parameter("path").unwrap_or_default())?;
    let entries = std::fs::read_dir(&path).map_err(|e| explain(&e))?;
    let mut items = Vec::new();
    let mut is_cut = false;
    for entry in entries.flatten() {
        if items.len() == MOST_LISTED {
            is_cut = true;
            break;
        }
        // Comes with the name; nothing more is read.
        if let Ok(facts) = entry.metadata() {
            items.push(Item::new(entry.path(), &facts));
        }
    }
    let (free, _) = os::room(&path);
    let parent = path.parent().map_or("null".into(), |p| json(&p.to_string_lossy()));
    let can_change = shared.host.may_change() && guard_place(&path, shared).is_ok();
    let path = json(&path.to_string_lossy());
    let more = format!(
        ",\"path\":{path},\"parent\":{parent},\"free\":{free},\"cut\":{is_cut},\"change\":{can_change}"
    );
    Ok(list(shared, &items, false, false, &more))
}

/// By name, in the index or below one folder. The filters are parameters,
/// because the index knows neither sizes nor dates.
pub fn find(request: &Request, shared: &Shared) -> Answer {
    let host = &shared.host;
    allowed(host.may_search() || host.may_browse(), "Search")?;
    let number = |name: &str| request.parameter(name).and_then(|n| n.parse::<u64>().ok());
    let text = request.parameter("q").unwrap_or_default();
    let (least, most, days) = (number("min"), number("max"), number("days"));
    let order = match request.parameter("sort").as_deref() {
        Some("new") => Order::Newest,
        Some("large") => Order::Largest,
        Some("name") => Order::Name,
        _ => Order::Match,
    };
    let kinds = request.parameter("kind").unwrap_or_default();
    let kinds = kinds.split(',').filter(|k| !k.is_empty() && k.bytes().all(|b| b.is_ascii_lowercase()));
    let mut words: Vec<String> = kinds.map(|k| format!("{k}:")).collect();
    if let Some(below) = request.parameter("path") {
        allowed(host.may_browse(), "Browsing")?;
        let below = folder_from(&below)?;
        if least.is_some() || most.is_some() {
            words.push(format!("size:{}-{}", least.unwrap_or(0), most.unwrap_or(1 << 60)));
        }
        words.extend(days.map(|d| format!("date:{d}d")));
        words.push(text);
        let query = Query {
            root: below.to_string_lossy().into_owned(),
            text: words.join(" "),
            what: What::All,
            subfolders: true,
            contents: request.parameter("inside").is_some(),
            order,
            limit: MOST_HITS,
        };
        let looked = host.look(query, request.parameter("again").is_some())?;
        if let Some(why) = looked.problem {
            return Err(why);
        }
        let items: Vec<Item> = looked.paths.par_iter().filter_map(|p| Item::read(p)).collect();
        let more = format!(",\"busy\":{},\"seen\":{}", looked.is_running, looked.seen);
        return Ok(list(shared, &items, true, false, &more));
    }
    let has_facts = least.is_some() || most.is_some() || days.is_some();
    if text.trim().is_empty() && words.is_empty() && !has_facts {
        return Ok(list(shared, &[], true, true, ""));
    }
    let needs_all = has_facts || order != Order::Match;
    words.push(text);
    let mut paths = host.find(&words.join(" "), if needs_all { MOST_READ } else { MOST_HITS + 1 });
    let mut is_cut = paths.len() == if needs_all { MOST_READ } else { MOST_HITS + 1 };
    if needs_all {
        // Should time run out, then not before the user's own files.
        let own: Vec<String> =
            host.places().iter().map(|(_, path)| path.to_string_lossy().into_owned()).collect();
        paths.sort_by_cached_key(|path| {
            let path = path.to_string_lossy();
            !own.iter().any(|folder| crate::index::is_within(&path, folder))
        });
    }
    let until = Instant::now() + READ_PATIENCE;
    let now = UNIX_EPOCH.elapsed().map_or(0, |t| t.as_secs());
    let after = days.map_or(0, |d| now.saturating_sub(d.saturating_mul(24 * 60 * 60)));
    let is_late = AtomicBool::new(false);
    let fits = |path: &PathBuf| {
        if Instant::now() > until {
            is_late.store(true, Ordering::Relaxed);
            return None;
        }
        // The index may be a moment behind.
        let item = Item::read(path)?;
        let has_size = (least.is_none() && most.is_none())
            || (!item.is_folder && (least.unwrap_or(0)..=most.unwrap_or(u64::MAX)).contains(&item.size));
        (has_size && item.modified >= after).then_some(item)
    };
    let mut items: Vec<Item> = paths.par_iter().filter_map(fits).collect();
    match order {
        Order::Match => {}
        Order::Newest => items.sort_by_key(|i| std::cmp::Reverse(i.modified)),
        Order::Largest => items.sort_by_key(|i| std::cmp::Reverse(i.size)),
        Order::Name => items.sort_by_cached_key(|i| name_of(&i.path).to_lowercase()),
    }
    is_cut |= items.len() > MOST_HITS || is_late.into_inner();
    items.truncate(MOST_HITS);
    Ok(list(shared, &items, true, true, &format!(",\"cut\":{is_cut}")))
}

/// Text to read on the phone, from documents and PDF files too.
pub fn text(path: &Path) -> Answer {
    let name = name_of(path);
    let until = Instant::now() + READ_PATIENCE;
    let late = || Instant::now() > until;
    let text = contents::preview(&path.to_string_lossy(), Kind::of_file(&name), LONGEST_PREVIEW, &late);
    let text = text.ok_or("There is no text in this file")?;
    Ok(format!("{{\"text\":{},\"cut\":{}}}", json(&text), text.len() + 4 >= LONGEST_PREVIEW))
}

/// Files next to a film with the same name: `Film.srt`, `Film.ar.srt`.
pub fn subtitles(path: &Path, shared: &Shared) -> Answer {
    // Whoever may have the film may have them, too.
    let is_indexed = shared.found.lock().is_indexed(path);
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
    let mut found = Vec::new();
    for entry in path.parent().and_then(|p| std::fs::read_dir(p).ok()).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let lower = name.to_lowercase();
        let Some(middle) = lower
            .strip_prefix(&*stem)
            .and_then(|r| r.strip_suffix(".srt").or_else(|| r.strip_suffix(".vtt")))
        else {
            continue;
        };
        if middle.is_empty() || middle.starts_with(['.', '-', '_', ' ']) {
            let number = shared.found.lock().number(&entry.path(), is_indexed);
            let label = middle.trim_matches(['.', '-', '_', ' ']);
            found.push(format!("{{\"id\":{number},\"name\":{}}}", json(label)));
        }
    }
    Ok(format!("[{}]", found.join(",")))
}

/// Subtitles in the only form that browsers know.
pub fn web_subtitles(path: &Path) -> Option<String> {
    let text = contents::preview(&path.to_string_lossy(), Kind::Document, LONGEST_SUBTITLES, &|| false)?;
    if text.starts_with("WEBVTT") {
        return Some(text);
    }
    let lines = text.lines().map(|l| if l.contains("-->") { l.replace(',', ".") } else { l.to_owned() });
    Some(format!("WEBVTT\n\n{}\n", lines.collect::<Vec<_>>().join("\n")))
}

// --- several files at once

/// Everything in some files and folders. Links are not followed, and what is
/// private stays out.
#[derive(Default)]
struct Tree {
    /// Path below the first folder, and its source.
    parts: Vec<Part>,
    bytes: u64,
    /// Links, and what cannot be read.
    left_out: Vec<PathBuf>,
}

struct Part {
    top: usize,
    below: PathBuf,
    is_folder: bool,
    size: u64,
    /// As Windows counts.
    modified: u64,
}

impl Tree {
    /// `goes_on` is asked before every folder.
    fn read(tops: &[PathBuf], goes_on: &dyn Fn() -> bool) -> Result<Self, String> {
        let mut tree = Self::default();
        for (top, path) in tops.iter().enumerate() {
            let facts = std::fs::symlink_metadata(path).map_err(|e| with_name(&explain(&e), path))?;
            let mut waiting = vec![(PathBuf::new(), facts)];
            let here = whole(path);
            while let Some((below, facts)) = waiting.pop() {
                let source = if below.as_os_str().is_empty() { path.clone() } else { path.join(&below) };
                let is_folder = facts.is_dir();
                if !goes_on() {
                    return Err("Stopped".into());
                }
                if tree.parts.len() >= MOST_TOGETHER {
                    return Err("Too many files at once".into());
                }
                if is_private(&here.join(&below)) {
                    tree.left_out.push(source);
                    continue;
                }
                if is_folder {
                    match std::fs::read_dir(&source) {
                        Ok(entries) => waiting.extend(
                            entries
                                .flatten()
                                .filter_map(|e| Some((below.join(e.file_name()), e.metadata().ok()?))),
                        ),
                        Err(_) => {
                            tree.left_out.push(source);
                            continue;
                        }
                    }
                } else if !facts.is_file() {
                    tree.left_out.push(source);
                    continue;
                }
                let size = if is_folder { 0 } else { facts.len() };
                tree.bytes += size;
                tree.parts.push(Part { top, below, is_folder, size, modified: facts.last_write_time() });
            }
        }
        Ok(tree)
    }
}

/// Number and size of everything below.
pub fn count(request: &Request, shared: &Shared) -> Answer {
    let paths = chosen(request, shared)?;
    let until = Instant::now() + COUNT_PATIENCE;
    let tree = Tree::read(&paths, &|| Instant::now() < until);
    let folder = paths.first().and_then(|p| p.parent()).map(|p| p.to_string_lossy().into_owned());
    let folder = json(&folder.unwrap_or_default());
    let Ok(tree) = tree else { return Ok(format!("{{\"folder\":{folder}}}")) };
    let folders = tree.parts.iter().filter(|p| p.is_folder).count();
    let files = tree.parts.len() - folders;
    Ok(format!("{{\"folder\":{folder},\"files\":{files},\"folders\":{folders},\"size\":{}}}", tree.bytes))
}

/// The name of the file, and what will be in it.
pub fn zip(request: &Request, shared: &Shared, goes_on: &dyn Fn() -> bool) -> Result<(String, Zip), String> {
    let paths = chosen(request, shared)?;
    let mut tree = Tree::read(&paths, goes_on)?;
    // Two files of the same name can come from different folders.
    let mut names: HashMap<String, usize> = HashMap::new();
    let tops: Vec<String> = paths
        .iter()
        .map(|path| {
            let name = name_of(path);
            let count = names.entry(name.to_lowercase()).or_default();
            *count += 1;
            match name.rsplit_once('.') {
                _ if *count == 1 => name,
                Some((stem, extension)) if path.is_file() => format!("{stem} ({count}).{extension}"),
                _ => format!("{name} ({count})"),
            }
        })
        .collect();
    let mut zip = Zip::default();
    for part in &tree.parts {
        let name = if part.below.as_os_str().is_empty() {
            tops[part.top].clone()
        } else {
            format!("{}\\{}", tops[part.top], part.below.display())
        };
        let source = if part.below.as_os_str().is_empty() {
            paths[part.top].clone()
        } else {
            paths[part.top].join(&part.below)
        };
        if part.is_folder {
            zip.folder(&name, part.modified);
        } else if std::fs::File::open(&source).is_ok() {
            zip.file(&name, &source, part.size, part.modified);
        } else {
            tree.left_out.push(source);
        }
    }
    if !tree.left_out.is_empty() {
        let list: Vec<String> = tree.left_out.iter().map(|p| p.display().to_string()).collect();
        zip.text("NOT INCLUDED.txt", list.join("\r\n"));
    }
    let name = match &*paths {
        [one] => {
            tops[0].rsplit_once('.').filter(|_| one.is_file()).map_or(&*tops[0], |(stem, _)| stem).into()
        }
        _ => format!("{} {}", name_of(paths[0].parent().unwrap_or(&paths[0])), os::Moment::now().date()),
    };
    Ok((safe_name(&format!("{name}.zip")), zip))
}

// --- changes

/// Copying, moving or deleting, which can take a while.
pub struct Job {
    id: u64,
    what: &'static str,
    /// Of the first one, and how many more.
    name: String,
    more: usize,
    done: AtomicU64,
    total: AtomicU64,
    is_stopped: AtomicBool,
    end: Mutex<Option<(Instant, Option<String>)>>,
}

impl Job {
    fn goes_on(&self) -> bool {
        !self.is_stopped.load(Ordering::Relaxed)
    }
}

pub fn jobs(shared: &Shared) -> String {
    let jobs = shared.jobs.lock();
    let jobs = jobs.iter().filter_map(|job| {
        let end = job.end.lock();
        // What went wrong is shown longer.
        let (state, why) = match &*end {
            None => ("active", ""),
            Some((at, None)) if at.elapsed() < SHOW_JOB => ("finished", ""),
            Some((at, Some(why))) if at.elapsed() < 5 * SHOW_JOB => ("failed", &**why),
            Some(_) => return None,
        };
        Some(format!(
            "{{\"id\":{},\"what\":\"{}\",\"name\":{},\"more\":{},\"state\":\"{state}\",\"why\":{},\"done\":{},\"total\":{}}}",
            job.id,
            job.what,
            json(&job.name),
            job.more,
            json(why),
            job.done.load(Ordering::Relaxed),
            job.total.load(Ordering::Relaxed),
        ))
    });
    format!("[{}]", jobs.collect::<Vec<_>>().join(","))
}

/// Nothing of Windows, of installed programs or of this one, and none of the
/// folders that everything else is in.
pub fn guard(path: &Path, shared: &Shared) -> Result<(), String> {
    let refuse = || Err(with_name("This is not changed from the phone", path));
    let Ok(facts) = std::fs::symlink_metadata(path) else {
        return Err(with_name("It does not exist any more", path));
    };
    let is_system = facts.file_attributes() & FILE_ATTRIBUTE_SYSTEM != 0;
    if path.parent().is_none() || is_system || facts.is_symlink() {
        return refuse();
    }
    guard_place(path, shared)?;
    let here = key(&real(path));
    let mut kept: Vec<PathBuf> = shared.host.places().into_iter().map(|(_, path)| path).collect();
    kept.extend(
        ["USERPROFILE", "PUBLIC", "APPDATA", "LOCALAPPDATA", "ProgramData", "OneDrive"]
            .into_iter()
            .filter_map(variable),
    );
    kept.extend(std::env::current_exe());
    if kept.iter().any(|kept| is_in(&key(&real(kept)), &here)) { refuse() } else { Ok(()) }
}

/// Whether a file or folder may be here, which need not exist yet. Closed are
/// Windows, the programs with all their settings, and every place from which
/// something is run without being asked: at the next logon, for example, or
/// when a terminal is opened.
pub fn guard_place(place: &Path, shared: &Shared) -> Result<(), String> {
    let here = key(&whole(place));
    let is_below = |folder: &Path| is_in(&here, &key(&whole(folder)));
    // Tests and trial runs work in there.
    if cfg!(debug_assertions) && is_below(&std::env::temp_dir()) {
        return Ok(());
    }
    let closed = [
        "SystemRoot",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "ProgramData",
        "APPDATA",
        "LOCALAPPDATA",
    ];
    let documents = shared.host.places().into_iter().filter(|(name, _)| *name == "documents");
    let scripts = documents.flat_map(|(_, path)| [path.join("PowerShell"), path.join("WindowsPowerShell")]);
    // `.ssh`, `.gitconfig`, `.bashrc` and the like.
    let is_setting = variable("USERPROFILE").is_some_and(|home| {
        here.strip_prefix(&key(&whole(&home))).is_some_and(|rest| rest.starts_with(r"\."))
    });
    if is_setting || closed.into_iter().filter_map(variable).chain(scripts).any(|c| is_below(&c)) {
        return Err(with_name("This is not changed from the phone", place));
    }
    Ok(())
}

pub fn may_change(shared: &Shared) -> Result<(), String> {
    allowed(shared.host.may_browse() && shared.host.may_change(), "Changing files")
}

/// The folder that something is to be put into.
pub fn target(request: &Request, shared: &Shared) -> Result<PathBuf, String> {
    may_change(shared)?;
    let folder = folder_from(&request.parameter("to").unwrap_or_default())?;
    if !folder.is_dir() {
        return Err("This folder does not exist".into());
    }
    guard_place(&folder, shared)?;
    Ok(folder)
}

pub fn new_name(request: &Request) -> Result<String, String> {
    let name = request.parameter("name").unwrap_or_default();
    if name.trim().is_empty() { Err("The name is missing".into()) } else { Ok(safe_name(&name)) }
}

pub fn make_folder(request: &Request, shared: &Shared) -> Result<(), String> {
    let place = target(request, shared)?.join(new_name(request)?);
    guard_place(&place, shared)?;
    std::fs::create_dir(place).map_err(|e| explain(&e))
}

pub fn rename(request: &Request, shared: &Shared) -> Result<(), String> {
    may_change(shared)?;
    let paths = chosen(request, shared)?;
    let [path] = &*paths else { return Err("It does not exist any more".into()) };
    guard(path, shared)?;
    let (old, new) = (name_of(path), new_name(request)?);
    let place = path.with_file_name(&new);
    guard_place(&place, shared)?;
    // `a.txt` to `A.txt` is the same file.
    if old.to_lowercase() != new.to_lowercase() && place.symlink_metadata().is_ok() {
        return Err("This name is taken".into());
    }
    std::fs::rename(path, place).map_err(|e| explain(&e))
}

/// Open something in its own program, on the screen of the PC.
pub fn open(request: &Request, shared: &Shared) -> Result<(), String> {
    may_change(shared)?;
    let paths = chosen(request, shared)?;
    let path = paths.first().ok_or("It does not exist any more")?;
    if !path.is_dir() && !is_opened(path) {
        return Err(if is_program(&name_of(path)) {
            "Programs are not started from here".into()
        } else {
            "Files of this kind are opened only on the computer".into()
        });
    }
    shared.host.open(path)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Work {
    Copy,
    Move,
    Delete,
}

/// Begin to copy, move or delete.
pub fn begin(work: Work, request: &Request, shared: &Arc<Shared>) -> Answer {
    may_change(shared)?;
    let paths = chosen(request, shared)?;
    let to = if work == Work::Delete { None } else { Some(target(request, shared)?) };
    for path in &paths {
        if work != Work::Copy {
            guard(path, shared)?;
        }
        if let Some(to) = &to {
            guard_place(&to.join(name_of(path)), shared)?;
            if path.is_dir() && is_in(&key(&real(to)), &key(&real(path))) {
                return Err(with_name("A folder cannot go into itself", path));
            }
            if work == Work::Move && path.parent().is_some_and(|p| key(&real(p)) == key(&real(to))) {
                return Err(with_name("It is already in this folder", path));
            }
        } else {
            has_bin(path)?;
        }
    }
    let job = {
        let mut jobs = shared.jobs.lock();
        jobs.retain(|j| j.end.lock().as_ref().is_none_or(|(at, _)| at.elapsed() < 5 * SHOW_JOB));
        if jobs.iter().filter(|j| j.end.lock().is_none()).count() >= MOST_JOBS {
            return Err("Wait until the others are finished".into());
        }
        let job = Arc::new(Job {
            id: jobs.last().map_or(1, |j| j.id + 1),
            what: match work {
                Work::Copy => "copy",
                Work::Move => "move",
                Work::Delete => "delete",
            },
            name: name_of(&paths[0]),
            more: paths.len() - 1,
            done: AtomicU64::new(0),
            total: AtomicU64::new(0),
            is_stopped: AtomicBool::new(false),
            end: Mutex::default(),
        });
        jobs.push(job.clone());
        job
    };
    let id = job.id;
    std::thread::spawn(move || {
        let result = match &to {
            Some(to) => carry(&job, &paths, to, work == Work::Move),
            None => delete(&job, &paths),
        };
        *job.end.lock() = Some((Instant::now(), result.err()));
    });
    Ok(format!("{{\"job\":{id}}}"))
}

pub fn stop(request: &Request, shared: &Shared) -> Result<(), String> {
    let id = request.parameter("id").and_then(|id| id.parse().ok());
    if let Some(job) = shared.jobs.lock().iter().find(|j| Some(j.id) == id) {
        job.is_stopped.store(true, Ordering::Relaxed);
    }
    Ok(())
}

/// Windows deletes for good where there is no Recycle Bin.
fn has_bin(path: &Path) -> Result<(), String> {
    if os::has_bin(path) {
        Ok(())
    } else {
        Err("This drive has no Recycle Bin. Delete it on the computer".into())
    }
}

fn delete(job: &Job, paths: &[PathBuf]) -> Result<(), String> {
    job.total.store(paths.len() as u64, Ordering::Relaxed);
    for path in paths {
        if !job.goes_on() {
            return Err("Stopped".into());
        }
        if !os::recycle(path) {
            return Err(with_name("Not moved to the Recycle Bin", path));
        }
        job.done.fetch_add(1, Ordering::Relaxed);
    }
    Ok(())
}

/// Copy or move. Nothing that exists is ever replaced.
fn carry(job: &Job, paths: &[PathBuf], to: &Path, moves: bool) -> Result<(), String> {
    let place_for = |path: &Path| {
        let name = name_of(path);
        if path.is_dir() { free_name(to, &name, "") } else { free_place(to, &name) }
    };
    let mut rest = Vec::new();
    for path in paths {
        if moves && job.goes_on() {
            match std::fs::rename(path, place_for(path)) {
                Ok(()) => continue,
                Err(e) if e.raw_os_error() == Some(ERROR_NOT_SAME_DEVICE as i32) => {}
                // Windows calls it that for a folder on another drive.
                Err(e)
                    if e.kind() == ErrorKind::PermissionDenied
                        && path.is_dir()
                        && !is_same_drive(path, to) => {}
                Err(e) => return Err(with_name(&explain(&e), path)),
            }
        }
        rest.push(path.clone());
    }
    let tree = Tree::read(&rest, &|| job.goes_on())?;
    job.total.store(tree.bytes, Ordering::Relaxed);
    if os::room(to).0 < tree.bytes {
        return Err("Not enough room on this drive".into());
    }
    if let Some(path) = tree.left_out.first()
        && moves
    {
        return Err(with_name("Nothing was moved, because this cannot be read", path));
    }
    let places: Vec<PathBuf> = rest.iter().map(|p| place_for(p)).collect();
    for (at, (source, place)) in rest.iter().zip(&places).enumerate() {
        // Folders come before what is in them.
        for part in tree.parts.iter().filter(|p| p.top == at) {
            os::stay_awake();
            let is_top = part.below.as_os_str().is_empty();
            let from = if is_top { source.clone() } else { source.join(&part.below) };
            let to = if is_top { place.clone() } else { place.join(&part.below) };
            let result = if part.is_folder { std::fs::create_dir(&to) } else { copy(job, &from, &to) };
            if !job.goes_on() {
                return Err("Stopped".into());
            }
            result.map_err(|e| with_name(&explain(&e), &from))?;
        }
        if moves {
            // Only what has been copied may go.
            let now = Tree::read(std::slice::from_ref(source), &|| true)?;
            let of =
                |part: &Part| (part.below.clone(), part.size, if part.is_folder { 0 } else { part.modified });
            let before = tree.parts.iter().filter(|p| p.top == at);
            let mut before: Vec<_> = before.map(of).collect();
            let mut after: Vec<_> = now.parts.iter().map(of).collect();
            before.sort();
            after.sort();
            if before != after || !now.left_out.is_empty() {
                return Err(with_name("Copied, but not deleted here, because it changed meanwhile", source));
            }
            let gone =
                if source.is_dir() { std::fs::remove_dir_all(source) } else { std::fs::remove_file(source) };
            gone.map_err(|e| with_name(&explain(&e), source))?;
        }
    }
    if let Some(path) = tree.left_out.first() {
        return Err(with_name("Everything else was copied, but this cannot be read", path));
    }
    Ok(())
}

fn is_same_drive(a: &Path, b: &Path) -> bool {
    let letter = |p: &Path| key(&real(p)).chars().next();
    letter(a) == letter(b)
}

/// Called by Windows while it copies; `job` is the one from [`copy`].
unsafe extern "system" fn progress(
    _total: i64,
    done: i64,
    _: i64,
    _: i64,
    stream: u32,
    _: u32,
    _: HANDLE,
    _: HANDLE,
    data: *const c_void,
) -> u32 {
    const GO_ON: u32 = 0;
    const CANCEL: u32 = 1;
    // SAFETY: `copy` passes a pair that lives until `CopyFileExW` returns, and
    // Windows calls this only on that thread, before it returns.
    let (job, before) = unsafe { &*data.cast::<(&Job, u64)>() };
    // The contents; the others are small notes about the file.
    if stream == 1 {
        job.done.store(before + done.unsigned_abs(), Ordering::Relaxed);
    }
    if job.goes_on() { GO_ON } else { CANCEL }
}

/// With dates, attributes and the mark of files from the internet. Windows
/// removes an unfinished copy.
fn copy(job: &Job, from: &Path, to: &Path) -> std::io::Result<()> {
    // Without this, names are limited to 260 letters.
    let long = |path: &Path| {
        let text = path.to_string_lossy();
        os::wide(&if text.starts_with(r"\\") { text.into_owned() } else { format!(r"\\?\{text}") })
    };
    let (from, to) = (long(from), long(to));
    let data = (job, job.done.load(Ordering::Relaxed));
    // SAFETY: both paths are NUL-terminated, and `data` outlives the call; see
    // `progress` for its use.
    let is_copied = unsafe {
        CopyFileExW(
            from.as_ptr(),
            to.as_ptr(),
            Some(progress),
            (&raw const data).cast(),
            null::<i32>().cast_mut(),
            COPY_FILE_FAIL_IF_EXISTS,
        )
    };
    if is_copied == 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
}
