//! Work on files that needs more than one line of input: choose files, set a
//! few options, see what will happen, run. A [`Form`] holds all of it; the app
//! only draws it and calls [`Form::run`] on a background thread.
//!
//! Nothing here changes or replaces an existing file, except renaming, which
//! can be undone.

pub mod rename;

#[cfg(feature = "tool-pdf")]
pub mod pdf;

use std::path::{Path, PathBuf};

use crate::filters::Kind;

/// More would only be a mistake, such as choosing the wrong folder.
pub const MOST_FILES: usize = 5000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Job {
    Rename,
    #[cfg(feature = "tool-pdf")]
    Pdf(pdf::Op),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Control {
    Choice(&'static [&'static str], usize),
    /// What was typed, and a hint for the empty field.
    Text(String, &'static str),
    /// Typed, but not shown.
    Secret(String),
    Switch(bool),
    /// A file to choose, such as a signature.
    File(Option<PathBuf>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub control: Control,
    /// Only there while that choice is one of these.
    pub only: Option<(&'static str, &'static [usize])>,
}

impl Field {
    fn new(key: &'static str, label: &'static str, control: Control) -> Self {
        Self { key, label, control, only: None }
    }

    #[cfg(feature = "tool-pdf")]
    fn only(mut self, key: &'static str, choices: &'static [usize]) -> Self {
        self.only = Some((key, choices));
        self
    }
}

/// A page in its new place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sheet {
    /// Counted from 0.
    pub page: u32,
    /// Quarter turns clockwise, on top of what the page has.
    pub turn: u8,
}

/// Where a signature goes: its middle, as a part of the page as it is seen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spot {
    pub page: u32,
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Form {
    pub job: Job,
    pub files: Vec<PathBuf>,
    pub fields: Vec<Field>,
    /// The pages in their new order, for organizing.
    pub sheets: Vec<Sheet>,
    pub spot: Option<Spot>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Finished {
    pub message: String,
    /// What was made, for opening and sending.
    pub outputs: Vec<PathBuf>,
}

/// How a running job talks to the app.
pub struct Watch<'a> {
    /// Done so far, and how much there is.
    pub report: &'a (dyn Fn(usize, usize) + Sync),
    pub cancelled: &'a (dyn Fn() -> bool + Sync),
    /// For the list that makes undo possible.
    pub data: &'a Path,
}

pub const CANCELLED: &str = "Cancelled";

impl Watch<'_> {
    #[cfg(feature = "tool-pdf")]
    fn step(&self, done: usize, all: usize) -> Result<(), String> {
        if (self.cancelled)() {
            return Err(CANCELLED.into());
        }
        (self.report)(done, all);
        Ok(())
    }
}

impl Job {
    pub fn title(self) -> &'static str {
        match self {
            Self::Rename => "Rename files",
            #[cfg(feature = "tool-pdf")]
            Self::Pdf(op) => op.info().title,
        }
    }

    /// Can this file be used here?
    #[cfg_attr(not(feature = "tool-pdf"), allow(unused_variables))]
    pub fn takes(self, file: &Path) -> bool {
        match self {
            Self::Rename => true,
            #[cfg(feature = "tool-pdf")]
            Self::Pdf(op) => op.takes(file),
        }
    }

    /// Whether the order of the files means anything.
    pub fn is_ordered(self) -> bool {
        match self {
            Self::Rename => true,
            #[cfg(feature = "tool-pdf")]
            Self::Pdf(op) => matches!(op, pdf::Op::Merge | pdf::Op::FromImages),
        }
    }

    /// Only one file at a time.
    pub fn is_single(self) -> bool {
        match self {
            Self::Rename => false,
            #[cfg(feature = "tool-pdf")]
            Self::Pdf(op) => op.is_single(),
        }
    }

    /// The label of the button that starts it.
    pub fn verb(self) -> &'static str {
        match self {
            Self::Rename => "Rename",
            #[cfg(feature = "tool-pdf")]
            Self::Pdf(op) => op.info().verb,
        }
    }
}

impl Form {
    pub fn new(job: Job) -> Self {
        let fields = match job {
            Job::Rename => rename::fields(),
            #[cfg(feature = "tool-pdf")]
            Job::Pdf(op) => op.fields(),
        };
        Self { job, files: Vec::new(), fields, sheets: Vec::new(), spot: None }
    }

    /// Add files, and what is directly inside folders. Returns how many were
    /// of no use here.
    pub fn add(&mut self, paths: impl IntoIterator<Item = PathBuf>) -> usize {
        let mut refused = 0;
        for path in paths {
            let is_folder = path.is_dir();
            let found = if is_folder { files_in(&path) } else { vec![path] };
            for file in found {
                if !self.job.takes(&file) {
                    // Other files in a folder are no surprise.
                    refused += usize::from(!is_folder);
                } else if self.job.is_single() {
                    if self.files.first() != Some(&file) {
                        self.files = vec![file];
                        (self.sheets, self.spot) = (Vec::new(), None);
                    }
                    if is_folder {
                        break;
                    }
                } else if self.files.len() < MOST_FILES && !self.files.contains(&file) {
                    self.files.push(file);
                }
            }
        }
        refused
    }

    pub fn is_shown(&self, field: &Field) -> bool {
        field.only.is_none_or(|(key, choices)| choices.contains(&self.choice(key)))
    }

    pub fn field(&self, key: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.key == key)
    }

    pub fn choice(&self, key: &str) -> usize {
        match self.field(key).map(|f| &f.control) {
            Some(Control::Choice(_, at)) => *at,
            _ => 0,
        }
    }

    pub fn text(&self, key: &str) -> &str {
        match self.field(key).map(|f| &f.control) {
            Some(Control::Text(text, _) | Control::Secret(text)) => text,
            _ => "",
        }
    }

    pub fn is_on(&self, key: &str) -> bool {
        matches!(self.field(key).map(|f| &f.control), Some(Control::Switch(true)))
    }

    pub fn file(&self, key: &str) -> Option<&Path> {
        match self.field(key).map(|f| &f.control) {
            Some(Control::File(file)) => file.as_deref(),
            _ => None,
        }
    }

    pub fn set(&mut self, key: &str, control: Control) {
        if let Some(field) = self.fields.iter_mut().find(|f| f.key == key) {
            field.control = control;
        }
    }

    pub fn set_text(&mut self, key: &str, text: &str) {
        if let Some(field) = self.fields.iter_mut().find(|f| f.key == key)
            && let Control::Text(value, _) | Control::Secret(value) = &mut field.control
        {
            text.clone_into(value);
        }
    }

    /// Do it. Slow; call from a background thread.
    pub fn run(&self, watch: &Watch) -> Result<Finished, String> {
        if self.files.is_empty() {
            return Err("Add files first".into());
        }
        // A strange file may trip up a library; that must only end this job.
        let work = std::panic::AssertUnwindSafe(|| match self.job {
            Job::Rename => rename::run(self, watch),
            #[cfg(feature = "tool-pdf")]
            Job::Pdf(op) => pdf::run(op, self, watch),
        });
        std::panic::catch_unwind(work).unwrap_or_else(|_| Err("This file could not be processed".into()))
    }
}

/// The visible files directly in a folder, in the order people expect.
fn files_in(folder: &Path) -> Vec<PathBuf> {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN_OR_SYSTEM: u32 = 2 | 4;
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.metadata().is_ok_and(|m| m.is_file() && m.file_attributes() & HIDDEN_OR_SYSTEM == 0))
        .map(|e| e.path())
        .collect();
    sort_by_name(&mut found);
    found
}

pub fn sort_by_name(files: &mut [PathBuf]) {
    files.sort_by_cached_key(|p| natural(&name_of(p)));
}

pub fn name_of(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

pub fn kind_of(path: &Path) -> Kind {
    Kind::of_file(&name_of(path))
}

/// Compares numbers inside names by value: `scan2` before `scan10`.
pub fn natural(name: &str) -> Vec<(u64, String)> {
    let mut key = Vec::new();
    let mut rest = name;
    while !rest.is_empty() {
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let (number, tail) = rest.split_at(digits);
        let end = tail.find(|c: char| c.is_ascii_digit()).unwrap_or(tail.len());
        key.push((number.parse().unwrap_or(0), tail[..end].to_lowercase()));
        rest = &tail[end..];
    }
    key
}

/// A name that does not exist yet: `Scans.pdf`, `Scans (2).pdf`, … An empty
/// extension is for folders.
pub fn free_name(folder: &Path, stem: &str, extension: &str) -> PathBuf {
    let end = if extension.is_empty() { String::new() } else { format!(".{extension}") };
    let numbered = (2..).map(|n| folder.join(format!("{stem} ({n}){end}")));
    std::iter::once(folder.join(format!("{stem}{end}")))
        .chain(numbered)
        .find(|p| !p.exists())
        .expect("endless")
}

/// A name from elsewhere as a name that Windows can use, without any folder.
#[cfg(any(feature = "tool-phone", feature = "tool-download"))]
pub fn safe_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = last
        .chars()
        // Marks that turn text around can make `exe` look like `pdf`.
        .filter(|c| !matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'))
        .map(|c| if c.is_control() || r#"<>:"|?*"#.contains(c) { '_' } else { c })
        .collect();
    let clean = clean.trim_matches([' ', '.']);
    let (stem, extension) = clean.rsplit_once('.').unwrap_or((clean, ""));
    let stem: String = stem.chars().take(120).collect();
    let extension: String = extension.chars().take(20).collect();
    let name = if extension.is_empty() { stem.clone() } else { format!("{stem}.{extension}") };
    let device = name.split('.').next().unwrap_or_default().trim().to_lowercase();
    let is_device = matches!(&*device, "con" | "prn" | "aux" | "nul")
        || (device.len() == 4 && (device.starts_with("com") || device.starts_with("lpt")));
    match () {
        () if name.is_empty() => "file".into(),
        () if is_device => format!("_{name}"),
        () => name,
    }
}

/// A free place for a file with this full name.
#[cfg(any(feature = "tool-phone", feature = "tool-download"))]
pub fn free_place(folder: &Path, name: &str) -> PathBuf {
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, ""));
    free_name(folder, stem, extension)
}

/// As browsers do for downloads: Windows then warns before starting programs.
#[cfg(any(feature = "tool-phone", feature = "tool-download"))]
pub fn mark_as_foreign(path: &Path) {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    let _ = std::fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n");
}

/// Write a file that must not exist yet, or leave nothing behind.
pub fn write_new(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
    let written = std::io::Write::write_all(&mut file, data);
    if written.is_err() {
        drop(file);
        let _ = std::fs::remove_file(path);
    }
    written
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn quietly(form: &Form, data: &Path) -> Result<Finished, String> {
        form.run(&Watch { report: &|_, _| {}, cancelled: &|| false, data })
    }

    #[test]
    fn folders_bring_their_files_in_order() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["b10.txt", "b2.txt", "a.txt"] {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }
        std::fs::create_dir(dir.path().join("inner")).unwrap();
        let mut form = Form::new(Job::Rename);
        assert_eq!(form.add([dir.path().to_path_buf(), dir.path().join("a.txt")]), 0);
        let names: Vec<_> = form.files.iter().map(|f| name_of(f)).collect();
        assert_eq!(names, ["a.txt", "b2.txt", "b10.txt"]);
    }

    #[test]
    fn existing_files_are_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let first = free_name(dir.path(), "a", "pdf");
        write_new(&first, b"1").unwrap();
        assert!(write_new(&first, b"2").is_err());
        assert_eq!(std::fs::read(&first).unwrap(), b"1");
        assert!(free_name(dir.path(), "a", "pdf").ends_with("a (2).pdf"));
        assert!(free_name(dir.path(), "a", "").ends_with("a"));
    }
}
