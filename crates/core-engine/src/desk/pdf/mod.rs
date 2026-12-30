//! Tools for PDF files. Everything happens on this PC, and every result is a
//! new file next to the original.

mod draw;
mod images;
mod pages;
pub mod render;
mod shrink;
mod word;

use std::path::{Path, PathBuf};

use lopdf::Document;

use super::rename::latin_digits;
use super::{Control, Field, Finished, Form, Sheet, Watch, free_name, kind_of, name_of, write_new};
use crate::filters::Kind;
use crate::os;

pub use images::{WIDTHS, placed_picture, placement, usual_spot};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Op {
    Merge,
    Split,
    Compress,
    Organize,
    Extract,
    Delete,
    Rotate,
    ToImages,
    FromImages,
    ToText,
    Sign,
    Watermark,
    Number,
    Protect,
    Unlock,
    Crop,
    Repair,
}

pub struct Info {
    pub title: &'static str,
    pub about: &'static str,
    /// Other words to find it by.
    pub words: &'static [&'static str],
    pub verb: &'static str,
    /// Added to the name of the result.
    suffix: &'static str,
}

const fn info(
    title: &'static str,
    about: &'static str,
    words: &'static [&'static str],
    verb: &'static str,
    suffix: &'static str,
) -> Info {
    Info { title, about, words, verb, suffix }
}

impl Op {
    pub const ALL: [Self; 17] = [
        Self::Merge,
        Self::Split,
        Self::Compress,
        Self::Organize,
        Self::Sign,
        Self::ToImages,
        Self::FromImages,
        Self::ToText,
        Self::Extract,
        Self::Delete,
        Self::Rotate,
        Self::Watermark,
        Self::Number,
        Self::Protect,
        Self::Unlock,
        Self::Crop,
        Self::Repair,
    ];

    pub fn info(self) -> &'static Info {
        match self {
            Self::Merge => {
                const {
                    &info(
                        "Merge PDF files",
                        "Several files become one",
                        &["merge", "join", "combine", "دمج", "جمع"],
                        "Merge",
                        "merged",
                    )
                }
            }
            Self::Split => {
                const {
                    &info(
                        "Split a PDF file",
                        "One file per page, or per part",
                        &["split", "تقسيم", "فصل"],
                        "Split",
                        "pages",
                    )
                }
            }
            Self::Compress => {
                const {
                    &info(
                        "Compress PDF files",
                        "Smaller, for email and messages",
                        &["compress", "shrink", "small", "ضغط", "تصغير"],
                        "Compress",
                        "compressed",
                    )
                }
            }
            Self::Organize => {
                const {
                    &info(
                        "Organize pages",
                        "Move, turn and remove pages by their pictures",
                        &["organize", "reorder", "sort", "ترتيب", "تنظيم"],
                        "Save",
                        "organized",
                    )
                }
            }
            Self::Extract => {
                const {
                    &info(
                        "Extract pages",
                        "Some pages as a new file",
                        &["extract", "استخراج"],
                        "Extract",
                        "extract",
                    )
                }
            }
            Self::Delete => {
                const {
                    &info(
                        "Remove pages",
                        "A copy without some pages",
                        &["delete", "remove", "حذف", "ازالة"],
                        "Remove",
                        "shortened",
                    )
                }
            }
            Self::Rotate => {
                const {
                    &info(
                        "Rotate pages",
                        "Turn all pages, or some",
                        &["rotate", "turn", "تدوير"],
                        "Rotate",
                        "rotated",
                    )
                }
            }
            Self::ToImages => {
                const {
                    &info(
                        "PDF to pictures",
                        "Every page as JPG or PNG",
                        &["jpg", "png", "image", "picture", "صور", "صورة"],
                        "Convert",
                        "pictures",
                    )
                }
            }
            Self::FromImages => {
                const {
                    &info(
                        "Pictures to PDF",
                        "JPG, PNG and BMP, one per page",
                        &["jpg", "png", "image", "picture", "scan", "صور", "صورة"],
                        "Create",
                        "pictures",
                    )
                }
            }
            Self::ToText => {
                const {
                    &info(
                        "PDF to Word",
                        "The text, without layout and pictures",
                        &["word", "text", "docx", "txt", "وورد", "نص"],
                        "Convert",
                        "text",
                    )
                }
            }
            Self::Sign => {
                const {
                    &info(
                        "Sign or stamp",
                        "Put a picture of your signature on a page",
                        &["sign", "signature", "stamp", "logo", "توقيع", "ختم"],
                        "Sign",
                        "signed",
                    )
                }
            }
            Self::Watermark => {
                const {
                    &info(
                        "Add a watermark",
                        "Text across every page",
                        &["watermark", "علامة", "مائية"],
                        "Add",
                        "marked",
                    )
                }
            }
            Self::Number => {
                const {
                    &info(
                        "Number the pages",
                        "Page numbers at the edge",
                        &["number", "numbers", "ترقيم", "ارقام"],
                        "Number",
                        "numbered",
                    )
                }
            }
            Self::Protect => {
                const {
                    &info(
                        "Protect with a password",
                        "AES-256; opens only with the password",
                        &["protect", "lock", "encrypt", "password", "حماية", "كلمة", "تشفير"],
                        "Protect",
                        "protected",
                    )
                }
            }
            Self::Unlock => {
                const {
                    &info(
                        "Remove the password",
                        "For files whose password you know",
                        &["unlock", "decrypt", "password", "فك", "الغاء"],
                        "Unlock",
                        "unlocked",
                    )
                }
            }
            Self::Crop => {
                const {
                    &info(
                        "Crop the margins",
                        "Cut the same edge off every page",
                        &["crop", "trim", "margin", "قص", "هوامش"],
                        "Crop",
                        "cropped",
                    )
                }
            }
            Self::Repair => {
                const {
                    &info(
                        "Repair a PDF file",
                        "Rebuild a file that does not open",
                        &["repair", "fix", "اصلاح"],
                        "Repair",
                        "repaired",
                    )
                }
            }
        }
    }

    pub fn is_single(self) -> bool {
        matches!(self, Self::Split | Self::Organize | Self::Extract | Self::Delete | Self::Sign)
    }

    /// Shows the pages, to choose or arrange them.
    pub fn shows_pages(self) -> bool {
        self.is_single()
    }

    pub fn takes(self, file: &Path) -> bool {
        if self == Self::FromImages { images::is_image(file) } else { kind_of(file) == Kind::Pdf }
    }

    pub fn fields(self) -> Vec<Field> {
        let choice = |key, label, names| Field::new(key, label, Control::Choice(names, 0));
        let picked = |key, label, names, at| Field::new(key, label, Control::Choice(names, at));
        let text = |key, label, value: &str, hint| Field::new(key, label, Control::Text(value.into(), hint));
        let switch = |key, label, on| Field::new(key, label, Control::Switch(on));
        let some_pages = || text("pages", "Pages", "", "All, or 1-3, 5, 8-");
        match self {
            Self::Merge => vec![switch("marks", "A bookmark for every file", true)],
            Self::Split => vec![
                choice("how", "Split", &["Every page", "Every few pages", "Into parts"]),
                text("every", "Pages per file", "2", "2").only("how", &[1]),
                text("ranges", "Parts", "", "1-3, 4-10, 11-").only("how", &[2]),
            ],
            Self::Compress => vec![picked(
                "level",
                "Compression",
                &["Light, best quality", "Medium", "Strong, smallest"],
                1,
            )],
            Self::Organize | Self::Repair => Vec::new(),
            Self::Extract | Self::Delete => vec![text("pages", "Pages", "", "Click pages below, or 1-3, 5")],
            Self::Rotate => vec![choice("turn", "Turn", &["Right", "Left", "Upside down"]), some_pages()],
            Self::ToImages => vec![
                choice("format", "File type", &["JPG", "PNG"]),
                picked("dpi", "Quality", &["Screen", "Good", "Print"], 1),
                some_pages(),
            ],
            Self::FromImages => vec![choice("paper", "Page size", &["A4", "As the picture"])],
            Self::ToText => vec![choice("format", "File type", &["Word (.docx)", "Text (.txt)"])],
            Self::Sign => vec![
                Field::new("picture", "Signature or stamp", Control::File(None)),
                picked("size", "Size", &["Small", "Medium", "Large"], 1),
                switch("clear", "Remove the white background", true),
                switch("all", "On every page", false),
            ],
            Self::Watermark => vec![
                text("text", "Text", "", "Copy, Draft, your name…"),
                choice("place", "Place", &["Diagonal", "Middle", "Top", "Bottom"]),
                choice("color", "Color", &["Gray", "Red", "Blue"]),
                picked("strength", "Strength", &["Faint", "Medium", "Clear"], 1),
                some_pages(),
            ],
            Self::Number => vec![
                choice("edge", "Edge", &["Bottom", "Top"]),
                picked("side", "Side", &["Left", "Middle", "Right"], 1),
                choice("style", "Style", &["1", "1 / 9", "- 1 -"]),
                text("first", "First number", "1", "1"),
                some_pages(),
            ],
            Self::Protect => vec![
                Field::new("password", "Password", Control::Secret(String::new())),
                Field::new("again", "Password again", Control::Secret(String::new())),
                switch("print", "Allow printing", true),
                switch("copy", "Allow copying text", true),
            ],
            Self::Unlock => vec![Field::new("password", "Password", Control::Secret(String::new()))],
            Self::Crop => vec![
                text("top", "Top, mm", "10", "0"),
                text("bottom", "Bottom, mm", "10", "0"),
                text("left", "Left, mm", "10", "0"),
                text("right", "Right, mm", "10", "0"),
            ],
        }
    }
}

/// Tools for a query such as `merge` or `دمج`; all of them for an empty one.
pub fn matching(query: &str) -> Vec<Op> {
    let ranker = crate::rank::Ranker::new(query);
    if ranker.is_empty() {
        return Op::ALL.to_vec();
    }
    let mut found: Vec<(Op, u32)> = Op::ALL
        .into_iter()
        .filter_map(|op| {
            let info = op.info();
            let words = info.words.iter().filter_map(|w| ranker.keyword(w)).max();
            let title = ranker.keyword(info.title).map(|s| s.saturating_sub(20));
            Some((op, words.max(title)?))
        })
        .collect();
    found.sort_by_key(|(_, score)| std::cmp::Reverse(*score));
    found.into_iter().map(|(op, _)| op).collect()
}

/// `1-3, 5, 8-` as pages counted from 0, in the order given. `None` when it
/// makes no sense or names no page of this file.
pub fn parse_pages(text: &str, count: u32) -> Option<Vec<u32>> {
    let mut pages = Vec::new();
    for part in parse_parts(text, count)? {
        pages.extend(part.filter(|p| !pages.contains(p)).collect::<Vec<_>>());
    }
    Some(pages)
}

fn parse_parts(text: &str, count: u32) -> Option<Vec<std::ops::Range<u32>>> {
    let text = latin_digits(text);
    let mut parts = Vec::new();
    for part in text.split([',', ';', ' ']).map(str::trim).filter(|p| !p.is_empty()) {
        let number = |t: &str, other: u32| if t.is_empty() { Some(other) } else { t.parse().ok() };
        let (from, to) = match part.split_once(['-', '–']) {
            Some((from, to)) if !(from.is_empty() && to.is_empty()) => (number(from, 1)?, number(to, count)?),
            Some(_) => return None,
            None => (part.parse().ok()?, part.parse().ok()?),
        };
        if from == 0 || from > to || from > count {
            return None;
        }
        parts.push(from - 1..to.min(count));
    }
    (!parts.is_empty()).then_some(parts)
}

/// The opposite, for showing what was clicked: `1-3, 5`.
pub fn write_pages(pages: &[u32]) -> String {
    let mut sorted = pages.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let runs = sorted.chunk_by(|a, b| a + 1 == *b).map(|run| match run {
        [one] => (one + 1).to_string(),
        [first, .., last] => format!("{}-{}", first + 1, last + 1),
        [] => String::new(),
    });
    runs.collect::<Vec<_>>().join(", ")
}

/// The pages in the field, or all when it is empty.
fn wanted(form: &Form, count: u32) -> Result<Vec<u32>, String> {
    let text = form.text("pages");
    if text.trim().is_empty() {
        return Ok((0..count).collect());
    }
    parse_pages(text, count).ok_or_else(|| format!("These pages are not in the file, which has {count}"))
}

fn stem_of(file: &Path) -> String {
    file.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

/// Where the result of one file goes.
fn place_for(file: &Path, op: Op, extension: &str) -> PathBuf {
    let stem = format!("{} - {}", stem_of(file), op.info().suffix);
    free_name(file.parent().unwrap_or(file), &stem, extension)
}

fn save(document: &mut Document, path: &Path) -> Result<(), String> {
    let mut data = Vec::new();
    document.save_modern(&mut data).map_err(|e| not_saved(&e))?;
    write(path, &data)
}

fn write(path: &Path, data: &[u8]) -> Result<(), String> {
    write_new(path, data).map_err(|e| match e.raw_os_error() {
        Some(code) => not_saved(&os::describe(code as u32)),
        None => not_saved(&e),
    })
}

fn not_saved(why: &dyn std::fmt::Display) -> String {
    format!("The file was not saved: {why}")
}

pub fn run(op: Op, form: &Form, watch: &Watch) -> Result<Finished, String> {
    let first = &form.files[0];
    match op {
        Op::Merge => merge(form, watch),
        Op::Split => split(form, watch),
        Op::FromImages => images::to_pdf(form, watch),
        Op::Extract | Op::Delete | Op::Organize => {
            watch.step(0, 1)?;
            let source = pages::load(first, "")?;
            let count = source.get_pages().len() as u32;
            let sheets = arranged(op, form, count)?;
            let mut result = pages::Assembler::default();
            result.add(&source, &sheets, op != Op::Extract);
            let output = place_for(first, op, "pdf");
            save(&mut result.finish(), &output)?;
            Ok(Finished {
                message: format!("Saved {}, {} pages", name_of(&output), sheets.len()),
                outputs: vec![output],
            })
        }
        _ => each(op, form, watch),
    }
}

/// Which pages remain, and how they are turned.
fn arranged(op: Op, form: &Form, count: u32) -> Result<Vec<Sheet>, String> {
    let sheet = |page| Sheet { page, turn: 0 };
    if op == Op::Organize {
        let sheets: Vec<_> = form.sheets.iter().copied().filter(|s| s.page < count).collect();
        let is_same = sheets.len() == count as usize
            && sheets.iter().enumerate().all(|(i, s)| s.page as usize == i && s.turn == 0);
        return match () {
            () if sheets.is_empty() => Err("No pages are left".into()),
            () if is_same => Err("Nothing was changed yet".into()),
            () => Ok(sheets),
        };
    }
    if form.text("pages").trim().is_empty() {
        return Err("Choose pages first".into());
    }
    let chosen = wanted(form, count)?;
    if op == Op::Extract {
        return Ok(chosen.into_iter().map(sheet).collect());
    }
    let left: Vec<_> = (0..count).filter(|p| !chosen.contains(p)).map(sheet).collect();
    if left.is_empty() { Err("No pages are left".into()) } else { Ok(left) }
}

fn merge(form: &Form, watch: &Watch) -> Result<Finished, String> {
    if form.files.len() < 2 {
        return Err("Add at least two files".into());
    }
    let mut result = pages::Assembler::default();
    for (index, file) in form.files.iter().enumerate() {
        watch.step(index, form.files.len())?;
        // A merged file that silently lacks a part would be worse than none.
        let source = pages::load(file, "").map_err(|e| format!("{}: {e}", name_of(file)))?;
        if form.is_on("marks") {
            result.bookmark(&stem_of(file));
        }
        let sheets: Vec<_> =
            (0..source.get_pages().len() as u32).map(|page| Sheet { page, turn: 0 }).collect();
        result.add(&source, &sheets, false);
    }
    let (output, count) = (place_for(&form.files[0], Op::Merge, "pdf"), result.count());
    save(&mut result.finish(), &output)?;
    Ok(Finished { message: format!("Saved {}, {count} pages", name_of(&output)), outputs: vec![output] })
}

fn split(form: &Form, watch: &Watch) -> Result<Finished, String> {
    let file = &form.files[0];
    let source = pages::load(file, "")?;
    let count = source.get_pages().len() as u32;
    let parts = match form.choice("how") {
        2 => parse_parts(form.text("ranges"), count).ok_or("Write the parts like this: 1-3, 4-10, 11-")?,
        how => {
            let size =
                if how == 0 { 1 } else { latin_digits(form.text("every")).trim().parse().unwrap_or(0) };
            if size == 0 {
                return Err("How many pages per file?".into());
            }
            (0..count).step_by(size as usize).map(|from| from..(from + size).min(count)).collect()
        }
    };
    if parts.len() < 2 && form.choice("how") != 2 {
        return Err("This would be the same file again".into());
    }
    let folder = place_for(file, Op::Split, "");
    std::fs::create_dir(&folder).map_err(|e| not_saved(&e))?;
    let digits = count.to_string().len();
    let mut outputs = Vec::new();
    let mut make = || -> Result<(), String> {
        for (index, part) in parts.iter().enumerate() {
            watch.step(index, parts.len())?;
            let mut result = pages::Assembler::default();
            let sheets: Vec<_> = part.clone().map(|page| Sheet { page, turn: 0 }).collect();
            result.add(&source, &sheets, false);
            let range = if part.len() == 1 {
                format!("{:0digits$}", part.end)
            } else {
                format!("{:0digits$}-{:0digits$}", part.start + 1, part.end)
            };
            let output = free_name(&folder, &format!("{} {range}", stem_of(file)), "pdf");
            save(&mut result.finish(), &output)?;
            outputs.push(output);
        }
        Ok(())
    };
    make().inspect_err(|_| discard(&folder))?;
    Ok(Finished { message: format!("Saved {} files in {}", outputs.len(), name_of(&folder)), outputs })
}

/// Remove a folder that this job made, after it failed or was stopped.
fn discard(folder: &Path) {
    let _ = std::fs::remove_dir_all(folder);
}

/// The tools that make one result per file.
fn each(op: Op, form: &Form, watch: &Watch) -> Result<Finished, String> {
    if op == Op::Protect {
        match (form.text("password"), form.text("again")) {
            ("", _) => return Err("Type a password".into()),
            (one, other) if one != other => return Err("The two passwords are different".into()),
            _ => {}
        }
    }
    let count = form.files.len();
    let (mut outputs, mut problems, mut notes) = (Vec::new(), Vec::new(), Vec::new());
    for (index, file) in form.files.iter().enumerate() {
        watch.step(index, count)?;
        // One file: count its pages instead.
        let quiet = |_, _| {};
        let inner = Watch { report: if count == 1 { watch.report } else { &quiet }, ..*watch };
        match one(op, file, form, &inner) {
            Ok((made, note)) => {
                outputs.extend(made);
                notes.push(note);
            }
            Err(problem) if problem == super::CANCELLED => return Err(problem),
            Err(problem) => {
                problems.push(if count == 1 { problem } else { format!("{}: {problem}", name_of(file)) })
            }
        }
    }
    let message = match (notes.as_slice(), problems.first()) {
        ([], Some(problem)) => return Err(problem.clone()),
        ([note], None) => note.clone(),
        (_, None) => format!("Saved {} files", outputs.len()),
        (_, Some(problem)) => format!("Saved {} files, {} failed. {problem}", outputs.len(), problems.len()),
    };
    Ok(Finished { message, outputs })
}

fn one(op: Op, file: &Path, form: &Form, watch: &Watch) -> Result<(Vec<PathBuf>, String), String> {
    let password = if op == Op::Unlock { form.text("password") } else { "" };
    if op == Op::ToImages {
        return images::from_pdf(file, form, watch);
    }
    if op == Op::ToText {
        let is_word = form.choice("format") == 0;
        let text = pages::text(file)?;
        let output = place_for(file, op, if is_word { "docx" } else { "txt" });
        // Windows programs still look for the mark.
        let data = if is_word { word::document(&text) } else { format!("\u{FEFF}{text}").into_bytes() };
        write(&output, &data)?;
        let message = format!("Saved {}", name_of(&output));
        return Ok((vec![output], message));
    }
    let mut document = pages::load(file, password)?;
    let count = document.get_pages().len() as u32;
    let before = std::fs::metadata(file).map_or(0, |m| m.len());
    match op {
        Op::Rotate => {
            let turn = [1, 3, 2][form.choice("turn").min(2)];
            pages::rotate(&mut document, &wanted(form, count)?, turn);
        }
        Op::Watermark => draw::watermark(&mut document, form, &wanted(form, count)?)?,
        Op::Number => draw::numbers(&mut document, form, &wanted(form, count)?)?,
        Op::Sign => images::sign(&mut document, form)?,
        Op::Crop => draw::crop(&mut document, form)?,
        Op::Compress => shrink::shrink(&mut document, form.choice("level"), watch)?,
        Op::Protect => pages::protect(&mut document, form)?,
        Op::Unlock if !document.was_encrypted() => return Err("This file has no password".into()),
        _ => {}
    }
    let mut data = Vec::new();
    document.save_modern(&mut data).map_err(|e| not_saved(&e))?;
    let after = data.len() as u64;
    if op == Op::Compress && after >= before {
        return Err("Already as small as it gets".into());
    }
    let output = place_for(file, op, "pdf");
    write(&output, &data)?;
    let message = if op == Op::Compress {
        format!("From {} to {}", os::size(before), os::size(after))
    } else {
        format!("Saved {}", name_of(&output))
    };
    Ok((vec![output], message))
}

#[cfg(test)]
mod tests;
