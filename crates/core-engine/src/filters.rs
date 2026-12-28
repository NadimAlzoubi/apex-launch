//! File kinds and the `pdf:` / `code:` / `dir:` query filters.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Kind {
    App,
    Folder,
    Pdf,
    Document,
    Code,
    Image,
    Audio,
    Video,
    Archive,
    Other,
}

impl Kind {
    pub fn of_file(name: &str) -> Self {
        let Some((_, extension)) = name.rsplit_once('.') else { return Self::Other };
        // Every known extension is short ASCII; lowercase it without allocating.
        let mut buffer = [0u8; 8];
        let Some(slot) = buffer.get_mut(..extension.len()) else { return Self::Other };
        slot.copy_from_slice(extension.as_bytes());
        slot.make_ascii_lowercase();
        match &*slot {
            b"pdf" => Self::Pdf,
            b"doc" | b"docx" | b"docm" | b"odt" | b"rtf" | b"txt" | b"md" | b"xls" | b"xlsx" | b"xlsm"
            | b"ods" | b"csv" | b"tsv" | b"ppt" | b"pptx" | b"odp" | b"epub" | b"one" | b"msg" | b"eml"
            | b"tex" => Self::Document,
            b"rs" | b"c" | b"h" | b"cc" | b"cpp" | b"cxx" | b"hpp" | b"cs" | b"java" | b"kt" | b"go"
            | b"py" | b"rb" | b"php" | b"js" | b"mjs" | b"cjs" | b"jsx" | b"ts" | b"tsx" | b"vue"
            | b"svelte" | b"html" | b"htm" | b"css" | b"scss" | b"less" | b"json" | b"jsonc" | b"toml"
            | b"yaml" | b"yml" | b"xml" | b"xaml" | b"sql" | b"sh" | b"bash" | b"ps1" | b"psm1" | b"bat"
            | b"cmd" | b"lua" | b"swift" | b"dart" | b"scala" | b"r" | b"m" | b"asm" | b"zig" | b"ex"
            | b"exs" | b"hs" | b"proto" | b"tf" | b"ipynb" | b"csproj" | b"sln" => Self::Code,
            b"png" | b"jpg" | b"jpeg" | b"gif" | b"webp" | b"bmp" | b"svg" | b"ico" | b"tif" | b"tiff"
            | b"heic" | b"avif" | b"psd" | b"raw" => Self::Image,
            b"mp3" | b"wav" | b"flac" | b"ogg" | b"m4a" | b"aac" | b"wma" | b"opus" => Self::Audio,
            b"mp4" | b"mkv" | b"avi" | b"mov" | b"wmv" | b"webm" | b"m4v" | b"mpg" | b"mpeg" => Self::Video,
            b"zip" | b"7z" | b"rar" | b"tar" | b"gz" | b"bz2" | b"xz" | b"zst" | b"iso" | b"cab" => {
                Self::Archive
            }
            _ => Self::Other,
        }
    }
}

/// What a query is restricted to. Empty means "everything".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filter {
    pub kinds: Vec<Kind>,
    pub extensions: Vec<String>,
}

impl Filter {
    pub fn is_empty(&self) -> bool {
        self.kinds.is_empty() && self.extensions.is_empty()
    }

    pub fn accepts(&self, kind: Kind, name: &str) -> bool {
        if self.is_empty() {
            return true;
        }
        self.kinds.contains(&kind)
            || (kind != Kind::Folder
                && name
                    .rsplit_once('.')
                    .is_some_and(|(_, ext)| self.extensions.iter().any(|e| e.eq_ignore_ascii_case(ext))))
    }
}

fn kind_filter(name: &str) -> Option<&'static [Kind]> {
    Some(match name {
        "pdf" => &[Kind::Pdf],
        "code" => &[Kind::Code],
        "dir" | "folder" => &[Kind::Folder],
        "doc" => &[Kind::Document, Kind::Pdf],
        "img" | "image" => &[Kind::Image],
        "audio" | "music" => &[Kind::Audio],
        "video" => &[Kind::Video],
        "zip" | "archive" => &[Kind::Archive],
        "app" => &[Kind::App],
        _ => return None,
    })
}

/// Split filters out of a query. They may appear anywhere: `pdf:invoice`,
/// `invoice pdf:` and `ext:rs,toml main` all work.
pub fn parse(input: &str) -> (Filter, String) {
    let mut filter = Filter::default();
    let mut words = Vec::new();
    for token in input.split_whitespace() {
        let Some((prefix, rest)) = token.split_once(':') else {
            words.push(token);
            continue;
        };
        let prefix = prefix.to_ascii_lowercase();
        if prefix == "ext" && !rest.is_empty() {
            filter.extensions.extend(
                rest.split(',').map(|e| e.trim_start_matches('.').to_owned()).filter(|e| !e.is_empty()),
            );
        } else if let Some(kinds) = kind_filter(&prefix) {
            filter.kinds.extend_from_slice(kinds);
            if !rest.is_empty() {
                words.push(rest);
            }
        } else {
            words.push(token);
        }
    }
    (filter, words.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_files() {
        assert_eq!(Kind::of_file("Report.PDF"), Kind::Pdf);
        assert_eq!(Kind::of_file("main.rs"), Kind::Code);
        assert_eq!(Kind::of_file("صورة.jpg"), Kind::Image);
        assert_eq!(Kind::of_file("README"), Kind::Other);
        assert_eq!(Kind::of_file("odd.averyveryverylongextension"), Kind::Other);
        assert_eq!(Kind::of_file("ملف.تقرير"), Kind::Other);
    }

    #[test]
    fn filters_anywhere_in_the_query() {
        let (filter, text) = parse("pdf:invoice 2026");
        assert_eq!((filter.kinds.as_slice(), text.as_str()), (&[Kind::Pdf][..], "invoice 2026"));
        let (filter, text) = parse("router CODE:");
        assert_eq!((filter.kinds.as_slice(), text.as_str()), (&[Kind::Code][..], "router"));
        let (filter, text) = parse("dir: تقارير");
        assert_eq!((filter.kinds.as_slice(), text.as_str()), (&[Kind::Folder][..], "تقارير"));
    }

    #[test]
    fn paths_and_unknown_prefixes_stay_text() {
        let (filter, text) = parse(r"c:\users todo:fix");
        assert!(filter.is_empty());
        assert_eq!(text, r"c:\users todo:fix");
    }

    #[test]
    fn extension_filter() {
        let (filter, text) = parse("ext:rs,.toml main");
        assert_eq!(text, "main");
        assert!(filter.accepts(Kind::Code, "main.RS"));
        assert!(filter.accepts(Kind::Code, "Cargo.toml"));
        assert!(!filter.accepts(Kind::Code, "main.py"));
        assert!(!filter.accepts(Kind::Folder, "main.rs"));
    }
}
