//! Looking inside files: text in any common encoding, and Office documents.

use std::fs::File;
use std::io::Read;

use regex_automata::meta::Regex;
use regex_automata::util::syntax;

use super::pdf;
use crate::filters::Kind;
use crate::toolbox::walk::is_local;

/// Enough to recognise text, and small enough to ask a server for in one go.
const FIRST: usize = 64 * 1024;
const CHUNK: usize = 1024 * 1024;
/// Carried over between chunks, for matches across the border.
const OVERLAP: usize = 4 * 1024;
/// UTF-16 files and documents are unpacked in memory.
const MOST_UNPACKED: u64 = 64 * 1024 * 1024;

/// ا to ي in Windows-1256, the old encoding of Arabic text files.
const ARABIC_1256: [(char, u8); 37] = [
    ('ء', 0xC1),
    ('آ', 0xC2),
    ('أ', 0xC3),
    ('ؤ', 0xC4),
    ('إ', 0xC5),
    ('ئ', 0xC6),
    ('ا', 0xC7),
    ('ب', 0xC8),
    ('ة', 0xC9),
    ('ت', 0xCA),
    ('ث', 0xCB),
    ('ج', 0xCC),
    ('ح', 0xCD),
    ('خ', 0xCE),
    ('د', 0xCF),
    ('ذ', 0xD0),
    ('ر', 0xD1),
    ('ز', 0xD2),
    ('س', 0xD3),
    ('ش', 0xD4),
    ('ص', 0xD5),
    ('ض', 0xD6),
    ('ط', 0xD8),
    ('ظ', 0xD9),
    ('ع', 0xDA),
    ('غ', 0xDB),
    ('ـ', 0xDC),
    ('ف', 0xDD),
    ('ق', 0xDE),
    ('ك', 0xDF),
    ('ل', 0xE1),
    ('م', 0xE3),
    ('ن', 0xE4),
    ('ه', 0xE5),
    ('و', 0xE6),
    ('ى', 0xEC),
    ('ي', 0xED),
];

#[derive(Clone)]
pub struct Text {
    regex: Regex,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// Counted from 1; 0 in documents, which have no lines.
    pub line: usize,
    pub text: String,
}

/// Letters that count as the same, as in names.
fn variants(c: char) -> &'static str {
    match c {
        'ا' | 'أ' | 'إ' | 'آ' | 'ٱ' => "اأإآٱ",
        'ى' | 'ي' | 'ی' => "ىيی",
        'ة' | 'ه' | 'ھ' => "ةهھ",
        'ك' | 'ک' => "كک",
        _ => "",
    }
}

fn is_arabic(c: char) -> bool {
    matches!(c, '\u{0600}'..='\u{06FF}')
}

impl Text {
    /// `None` when the text is too short to be worth reading every file for.
    pub fn new(text: &str) -> Option<Self> {
        let text = text.trim().trim_matches('"').trim();
        if text.chars().count() < 2 {
            return None;
        }
        let (mut modern, mut old) = (String::from("(?i:"), Some(String::from("(?i-u:")));
        for word_at in text.split_whitespace().enumerate() {
            let (at, word) = word_at;
            if at > 0 {
                modern.push_str(r"\s+");
                old.iter_mut().for_each(|o| o.push_str(r"\s+"));
            }
            for c in word.chars() {
                let same = variants(c);
                if same.is_empty() {
                    modern.push_str(&format!(r"\x{{{:X}}}", u32::from(c)));
                } else {
                    modern.push('[');
                    modern.push_str(same);
                    modern.push(']');
                }
                if is_arabic(c) {
                    // Vowel marks and tatweel may or may not be written.
                    modern.push_str(r"[\x{64B}-\x{65F}\x{670}\x{640}]*");
                }
                old = old.and_then(|mut o| {
                    if c.is_ascii() {
                        o.push_str(&format!(r"\x{:02X}", c as u32));
                        return Some(o);
                    }
                    let bytes: String = ARABIC_1256
                        .iter()
                        .filter(|(letter, _)| *letter == c || same.contains(*letter))
                        .map(|(_, byte)| format!(r"\x{byte:02X}"))
                        .collect();
                    o.push_str(&format!(r"[{bytes}][\xDC\xF0-\xF3\xF5\xF6\xF8\xFA]*"));
                    (!bytes.is_empty()).then_some(o)
                });
            }
        }
        modern.push(')');
        // Plain ASCII looks the same in both.
        if let Some(old) = old.filter(|_| !text.is_ascii()) {
            modern.push_str(&format!("|{old})"));
        }
        let regex = Regex::builder().syntax(syntax::Config::new().utf8(false)).build(&modern).ok()?;
        Some(Self { regex })
    }

    /// The first place in a file. `buffer` is reused between files.
    pub fn find_in(
        &self,
        path: &str,
        name: &str,
        size: u64,
        buffer: &mut Vec<u8>,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<Place> {
        let mut file = File::open(path).ok()?;
        if has_extension(name, "pdf") {
            if size > MOST_UNPACKED {
                return None;
            }
            buffer.clear();
            file.read_to_end(buffer).ok()?;
            let text = pdf::text(buffer, usize::MAX, cancelled)?;
            return self.place(text.as_bytes(), 0).map(|p| Place { line: 0, ..p });
        }
        if let Some(parts) = document_parts(name) {
            if size > MOST_UNPACKED {
                return None;
            }
            buffer.clear();
            file.read_to_end(buffer).ok()?;
            return unzip(buffer, parts).iter().find_map(|xml| {
                let text = plain(xml);
                self.place(text.as_bytes(), 0).map(|p| Place { line: 0, ..p })
            });
        }
        buffer.clear();
        file.by_ref().take(FIRST as u64).read_to_end(buffer).ok()?;
        if let Some(big_endian) = utf16(buffer) {
            if size > MOST_UNPACKED {
                return None;
            }
            file.read_to_end(buffer).ok()?;
            let units =
                buffer[2..].as_chunks::<2>().0.iter().map(|pair| {
                    if big_endian { u16::from_be_bytes(*pair) } else { u16::from_le_bytes(*pair) }
                });
            let text: String = char::decode_utf16(units).map(|c| c.unwrap_or('\u{FFFD}')).collect();
            return self.place(text.as_bytes(), 0);
        }
        if buffer.contains(&0) {
            return None; // a program, a picture, a database
        }
        let mut lines = 0;
        loop {
            if let Some(place) = self.place(buffer, lines) {
                return Some(place);
            }
            if cancelled() {
                return None;
            }
            let keep = buffer.len().saturating_sub(OVERLAP);
            lines += buffer[..keep].iter().filter(|b| **b == b'\n').count();
            buffer.drain(..keep);
            if file.by_ref().take(CHUNK as u64).read_to_end(buffer).ok()? == 0 {
                return None;
            }
        }
    }

    fn place(&self, bytes: &[u8], lines_before: usize) -> Option<Place> {
        let found = self.regex.find(bytes)?;
        let start = bytes[..found.start()].iter().rposition(|b| *b == b'\n').map_or(0, |at| at + 1);
        let end =
            bytes[found.end()..].iter().position(|b| *b == b'\n').map_or(bytes.len(), |at| found.end() + at);
        let line = lines_before + bytes[..found.start()].iter().filter(|b| **b == b'\n').count() + 1;
        // Long lines are shown from a little before the match.
        let from = start.max(found.start().saturating_sub(60));
        let to = end.min(found.end().saturating_add(240)).max(found.end());
        let text = decode(&bytes[from..to]);
        // Cut in the middle of a letter at worst; those bytes show as U+FFFD.
        let text = text.trim_matches(|c: char| c == '\u{FFFD}' || c.is_whitespace());
        let dots = if from > start { "…" } else { "" };
        Some(Place { line, text: format!("{dots}{text}") })
    }
}

/// UTF-8, or Windows-1256 when it is clearly not.
fn decode(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    if text.matches('\u{FFFD}').count() <= 6 {
        return text.into_owned();
    }
    let old =
        |b: u8| ARABIC_1256.iter().find(|(_, byte)| *byte == b).map_or('\u{FFFD}', |(letter, _)| *letter);
    bytes
        .iter()
        .map(|b| if b.is_ascii() { char::from(*b) } else { old(*b) })
        .filter(|c| *c != '\u{FFFD}')
        .collect()
}

/// `Some(true)` for big-endian.
fn utf16(bytes: &[u8]) -> Option<bool> {
    match bytes {
        [0xFF, 0xFE, ..] => Some(false),
        [0xFE, 0xFF, ..] => Some(true),
        _ => None,
    }
}

/// The beginning of the text in a file, about `limit` bytes. `None` when it has
/// none, or when reading it would download it first.
pub fn preview(path: &str, kind: Kind, limit: usize, cancelled: &dyn Fn() -> bool) -> Option<String> {
    let name = path.rsplit('\\').next()?;
    let mut file = File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !is_searchable(kind, name) || !metadata.is_file() || !is_local(&metadata) {
        return None;
    }
    let is_pdf = has_extension(name, "pdf");
    let parts = document_parts(name);
    let mut bytes = Vec::new();
    let mut text = if is_pdf || parts.is_some() {
        if metadata.len() > MOST_UNPACKED {
            return None;
        }
        file.read_to_end(&mut bytes).ok()?;
        match parts {
            Some(parts) => {
                let mut text = String::new();
                for xml in unzip(&bytes, parts) {
                    text += &plain(&xml);
                    if text.len() > limit || cancelled() {
                        break;
                    }
                }
                text
            }
            None => pdf::text(&bytes, limit, cancelled)?,
        }
    } else {
        file.take(limit as u64).read_to_end(&mut bytes).ok()?;
        if let Some(big_endian) = utf16(&bytes) {
            let pairs = bytes[2..].as_chunks::<2>().0.iter();
            let units =
                pairs.map(|p| if big_endian { u16::from_be_bytes(*p) } else { u16::from_le_bytes(*p) });
            char::decode_utf16(units).map(|c| c.unwrap_or('\u{FFFD}')).collect()
        } else if bytes.contains(&0) {
            return None;
        } else {
            let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
            decode(bytes).trim_end_matches('\u{FFFD}').to_owned()
        }
    };
    text.truncate(text.floor_char_boundary(limit));
    (!text.trim().is_empty()).then_some(text)
}

/// The whole text of a PDF file.
#[cfg(feature = "tool-pdf")]
pub(crate) fn pdf_text(data: &[u8]) -> Option<String> {
    pdf::text(data, usize::MAX, &|| false).filter(|t| !t.trim().is_empty())
}

/// False for a file that is only in the cloud and would be downloaded first.
pub fn is_available(metadata: &std::fs::Metadata) -> bool {
    is_local(metadata)
}

/// Files that cannot contain searchable text are not even opened.
pub fn is_searchable(kind: Kind, name: &str) -> bool {
    const NEVER: [&str; 26] = [
        "exe", "dll", "sys", "msi", "bin", "dat", "db", "lib", "obj", "o", "pdb", "class", "jar", "pyc",
        "so", "ttf", "otf", "woff", "woff2", "eot", "vmdk", "vhd", "vhdx", "doc", "xls", "ppt",
    ];
    match kind {
        Kind::App | Kind::Folder | Kind::Audio | Kind::Video | Kind::Archive => false,
        Kind::Image => has_extension(name, "svg"),
        _ => !NEVER.iter().any(|e| has_extension(name, e)),
    }
}

fn has_extension(name: &str, extension: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, e)| e.eq_ignore_ascii_case(extension))
}

/// Where the text is inside an Office or OpenDocument file.
fn document_parts(name: &str) -> Option<&'static [&'static str]> {
    const TYPES: [(&[&str], &[&str]); 4] = [
        (
            &["docx", "docm"],
            &["word/document", "word/header", "word/footer", "word/footnotes", "word/comments"],
        ),
        (&["xlsx", "xlsm"], &["xl/sharedStrings", "xl/worksheets/sheet"]),
        (&["pptx", "pptm"], &["ppt/slides/slide", "ppt/notesSlides/notesSlide"]),
        (&["odt", "ods", "odp"], &["content.xml"]),
    ];
    TYPES.iter().find(|(names, _)| names.iter().any(|e| has_extension(name, e))).map(|(_, parts)| *parts)
}

/// The XML files whose name starts with one of `parts`.
pub(crate) fn unzip(zip: &[u8], parts: &[&str]) -> Vec<Vec<u8>> {
    let u16_at = |at: usize| zip.get(at..at + 2).map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])));
    let u32_at =
        |at: usize| zip.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let mut found = Vec::new();
    let mut unpacked = 0;
    // The list of files is at the end, behind a comment of up to 64 KB.
    let tail = zip.len().saturating_sub(66_000);
    let Some(end) = zip[tail..].windows(4).rposition(|w| w == b"PK\x05\x06").map(|at| tail + at) else {
        return found;
    };
    let mut read = || -> Option<()> {
        let mut at = u32_at(end + 16)?;
        for _ in 0..u16_at(end + 10)? {
            if zip.get(at..at + 4)? != b"PK\x01\x02" {
                return None;
            }
            let (method, packed, size) = (u16_at(at + 10)?, u32_at(at + 20)?, u32_at(at + 24)?);
            let (name, extra, comment) = (u16_at(at + 28)?, u16_at(at + 30)?, u16_at(at + 32)?);
            let local = u32_at(at + 42)?;
            let file = zip.get(at + 46..at + 46 + name)?;
            at += 46 + name + extra + comment;
            let wanted = file.ends_with(b".xml") && parts.iter().any(|p| file.starts_with(p.as_bytes()));
            unpacked += if wanted { size } else { 0 };
            if !wanted || unpacked > MOST_UNPACKED as usize {
                continue;
            }
            let data = local + 30 + u16_at(local + 26)? + u16_at(local + 28)?;
            let data = zip.get(data..data.checked_add(packed)?)?;
            match method {
                0 => found.push(data.to_vec()),
                8 => found.extend(miniz_oxide::inflate::decompress_to_vec_with_limit(data, size).ok()),
                _ => {}
            }
        }
        Some(())
    };
    let _ = read();
    found
}

/// XML without tags. Office splits words into several pieces, so only the end
/// of a paragraph or cell separates.
fn plain(xml: &[u8]) -> String {
    let xml = String::from_utf8_lossy(xml);
    let mut text = String::with_capacity(xml.len() / 4);
    let mut rest = &*xml;
    while let Some(at) = rest.find('<') {
        unescape(&rest[..at], &mut text);
        let Some(end) = rest[at..].find('>') else { return text };
        let tag = &rest[at + 1..at + end];
        let name = tag.trim_end_matches('/').split(' ').next().unwrap_or_default();
        match name {
            "/w:p" | "/a:p" | "/si" | "/text:p" | "/text:h" | "/c" | "w:br" | "a:br" => text.push('\n'),
            "w:tab" | "text:tab" | "text:s" => text.push(' '),
            _ => {}
        }
        rest = &rest[at + end + 1..];
    }
    text
}

fn unescape(text: &str, out: &mut String) {
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let known = [("&amp;", '&'), ("&lt;", '<'), ("&gt;", '>'), ("&quot;", '"'), ("&apos;", '\'')];
        match known.iter().find(|(name, _)| rest.starts_with(name)) {
            Some((name, c)) => {
                out.push(*c);
                rest = &rest[name.len()..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(needle: &str, name: &str, bytes: &[u8]) -> Option<Place> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        let text = Text::new(needle).unwrap();
        text.find_in(path.to_str().unwrap(), name, bytes.len() as u64, &mut Vec::new(), &|| false)
    }

    fn place(line: usize, text: &str) -> Option<Place> {
        Some(Place { line, text: text.into() })
    }

    #[test]
    fn finds_lines_ignoring_case_and_spacing() {
        let file = b"first\r\n  Total   Amount: 5 (net)\r\nlast";
        assert_eq!(find("total amount", "a.txt", file), place(2, "Total   Amount: 5 (net)"));
        assert_eq!(find("5 (net", "a.txt", file).unwrap().line, 2);
        assert_eq!(find("5.(net", "a.txt", file), None);
        assert!(Text::new("a").is_none() && Text::new(" \"\" ").is_none());
    }

    #[test]
    fn arabic_in_every_encoding() {
        let text = "سطر\nقائمة الأسعار الجديدة";
        assert_eq!(find("الاسعار", "a.txt", text.as_bytes()), place(2, "قائمة الأسعار الجديدة"));
        assert_eq!(find("أسعار", "a.txt", "الأَسْعَار".as_bytes()), place(1, "الأَسْعَار"));
        let utf16: Vec<u8> =
            "\u{FEFF}".encode_utf16().chain(text.encode_utf16()).flat_map(u16::to_le_bytes).collect();
        assert_eq!(find("الاسعار", "a.csv", &utf16), place(2, "قائمة الأسعار الجديدة"));
        let old: Vec<u8> = text
            .chars()
            .map(|c| ARABIC_1256.iter().find(|(l, _)| *l == c).map_or(c as u32 as u8, |(_, b)| *b))
            .collect();
        assert_eq!(find("الاسعار", "a.txt", &old), place(2, "قائمة الأسعار الجديدة"));
    }

    #[test]
    fn large_files_and_borders() {
        let mut file = b"0123456789abcde\n".repeat(FIRST / 16);
        file.truncate(FIRST - 3);
        let line = file.iter().filter(|b| **b == b'\n').count() + 1;
        file.extend_from_slice(b"needle in the middle\n");
        file.extend(b"tail\n".repeat(400_000));
        assert_eq!(find("needle in", "big.log", &file).unwrap().line, line);
        file.extend_from_slice(b"the very end");
        let lines = file.iter().filter(|b| **b == b'\n').count();
        assert_eq!(find("very end", "big.log", &file), place(lines + 1, "the very end"));
    }

    #[test]
    fn programs_are_skipped() {
        assert_eq!(find("needle", "a.xyz", b"MZ\0\0needle"), None);
        assert!(!is_searchable(Kind::Other, "a.DLL") && !is_searchable(Kind::Video, "a.mp4"));
        assert!(is_searchable(Kind::Other, "Makefile") && is_searchable(Kind::Document, "a.docx"));
    }

    /// A ZIP file with one stored or packed member.
    fn zip(name: &str, data: &[u8], pack: bool) -> Vec<u8> {
        let packed = if pack { miniz_oxide::deflate::compress_to_vec(data, 6) } else { data.to_vec() };
        let sizes = [(packed.len() as u32).to_le_bytes(), (data.len() as u32).to_le_bytes()].concat();
        let method = if pack { 8u16 } else { 0 }.to_le_bytes();
        let length = (name.len() as u16).to_le_bytes();
        let mut out = [&b"PK\x03\x04\x14\0\0\0"[..], &method, &[0; 8], &sizes, &length, &[0; 2]].concat();
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&packed);
        let list = out.len() as u32;
        out.extend(
            [&b"PK\x01\x02\x14\0\x14\0\0\0"[..], &method, &[0; 8], &sizes, &length, &[0; 16]].concat(),
        );
        out.extend_from_slice(name.as_bytes());
        let size = out.len() as u32 - list;
        out.extend(
            [&b"PK\x05\x06\0\0\0\0\x01\0\x01\0"[..], &size.to_le_bytes(), &list.to_le_bytes(), &[0; 2]]
                .concat(),
        );
        out
    }

    #[test]
    fn office_documents() {
        let xml = "<w:p><w:r><w:t>Con</w:t></w:r><w:r><w:t>tract &amp; annex</w:t></w:r></w:p><w:p><w:t>عقد إيجار</w:t></w:p>";
        for pack in [true, false] {
            let file = zip("word/document.xml", xml.as_bytes(), pack);
            assert_eq!(find("contract & annex", "a.docx", &file), place(0, "Contract & annex"));
            assert_eq!(find("عقد ايجار", "a.docx", &file), place(0, "عقد إيجار"));
            assert_eq!(find("annex عقد", "a.docx", &file).map(|p| p.line), Some(0));
            assert_eq!(find("w:t", "a.docx", &file), None);
        }
        assert_eq!(find("text", "broken.docx", b"PK\x05\x06 not a zip text"), None);
        assert_eq!(find("text", "empty.xlsx", b""), None);
    }

    #[test]
    fn previews_show_the_beginning() {
        let dir = tempfile::tempdir().unwrap();
        let show = |name: &str, data: &[u8], kind| {
            let path = dir.path().join(name);
            std::fs::write(&path, data).unwrap();
            preview(path.to_str().unwrap(), kind, 16, &|| false)
        };
        assert_eq!(
            show("a.txt", "\u{FEFF}سلام\nabcdefghijk".as_bytes(), Kind::Document).unwrap(),
            "سلام\nabcd"
        );
        assert_eq!(show("b.txt", b"\xFF\xFEh\0i\0", Kind::Document).unwrap(), "hi");
        assert_eq!(show("c.txt", b"a\0b", Kind::Document), None);
        assert_eq!(show("d.exe", b"text", Kind::Other), None);
        assert_eq!(show("e.pdf", b"%PDF-1.4 broken", Kind::Pdf), None);
        assert_eq!(preview(r"C:\no such file.txt", Kind::Document, 16, &|| false), None);
    }
}
