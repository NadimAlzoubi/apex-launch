//! What to look for: the typed text plus the filters.

use globset::{GlobBuilder, GlobMatcher};
use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::Storage::FileSystem::{FileTimeToLocalFileTime, LocalFileTimeToFileTime};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime};

use super::walk::{Catalog, Entry};
use crate::filters::{self, Filter, Kind};
use crate::rank::{Ranker, fold};

const DAY: u64 = 24 * 60 * 60 * 10_000_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum What {
    #[default]
    All,
    Files,
    Folders,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Order {
    #[default]
    Match,
    Newest,
    Largest,
    Name,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    /// An absolute path, as from `folder::root`.
    pub root: String,
    /// May contain filters: `pdf:`, `ext:`, `size:>10mb`, `date:week`.
    pub text: String,
    pub what: What,
    pub subfolders: bool,
    /// Look for the text inside files instead of in their names.
    pub contents: bool,
    pub order: Order,
    pub limit: usize,
}

/// From, up to but not including.
type Range = (u64, u64);
const ANY: Range = (0, u64::MAX);

pub struct Conditions {
    what: What,
    filter: Filter,
    size: Range,
    modified: Range,
    /// The text without filters.
    pub text: String,
}

impl Conditions {
    pub fn new(query: &Query) -> Self {
        let (filter, rest) = filters::parse(&query.text);
        let mut this = Self {
            what: if query.contents { What::Files } else { query.what },
            filter,
            size: ANY,
            modified: ANY,
            text: String::new(),
        };
        let mut words = Vec::new();
        for word in rest.split_whitespace() {
            let (name, value) = word.split_once(':').unwrap_or((word, ""));
            // While a value is still being typed it restricts nothing.
            match &*name.to_ascii_lowercase() {
                "size" if word.len() > 4 => this.size = size_range(value).unwrap_or(this.size),
                "date" if word.len() > 4 => this.modified = date_range(value).unwrap_or(this.modified),
                _ => words.push(word),
            }
        }
        this.text = words.join(" ");
        this
    }

    /// Without text all matches are equal, so the filter says what matters.
    pub fn natural_order(&self) -> Order {
        match () {
            () if !self.text.is_empty() => Order::Match,
            () if self.size != ANY => Order::Largest,
            () if self.modified != ANY => Order::Newest,
            () => Order::Match,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
            && self.what == What::All
            && self.filter.is_empty()
            && self.size == ANY
            && self.modified == ANY
    }

    pub fn accept(&self, entry: &Entry, name: &str) -> bool {
        let is_folder = entry.kind == Kind::Folder;
        let within = |value: u64, (from, to): Range| value >= from && value < to;
        (match self.what {
            What::All => true,
            What::Files => !is_folder,
            What::Folders => is_folder,
        }) && self.filter.accepts(entry.kind, name)
            // Folders have no size of their own.
            && (self.size == ANY || (!is_folder && within(entry.size, self.size)))
            && (self.modified == ANY || within(entry.modified, self.modified))
    }
}

/// `>10mb`, `<1kb`, `1mb-5mb`, `10mb` (at least).
fn size_range(text: &str) -> Option<Range> {
    let bytes = |text: &str| -> Option<u64> {
        let text = text.to_ascii_lowercase();
        let digits = text.trim_end_matches(|c: char| c.is_ascii_alphabetic());
        let unit = match text[digits.len()..].trim_end_matches('b') {
            "" => 1.0,
            "k" => 1024.0,
            "m" => 1024.0 * 1024.0,
            "g" => 1024.0 * 1024.0 * 1024.0,
            "t" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
            _ => return None,
        };
        digits.parse::<f64>().ok().filter(|n| *n >= 0.0).map(|n| (n * unit) as u64)
    };
    if let Some(rest) = text.strip_prefix('<') {
        return Some((0, bytes(rest.trim_start_matches('='))?));
    }
    if let Some((from, to)) = text.split_once('-') {
        return Some((bytes(from)?, bytes(to)?.saturating_add(1)));
    }
    let is_above = text.starts_with('>') && !text.starts_with(">=");
    let from = bytes(text.trim_start_matches(['>', '=']))?;
    Some((from.saturating_add(u64::from(is_above)), u64::MAX))
}

/// `today`, `yesterday`, `week`, `month`, `year`, `30d`, `2026`, `2026-12`,
/// `2026-12-24`; `>` and `<` for after and before.
fn date_range(text: &str) -> Option<Range> {
    let mut now = SYSTEMTIME::default();
    // SAFETY: writes the structure it is given.
    unsafe { GetLocalTime(&mut now) };
    let today = day_start(now.wYear, now.wMonth, now.wDay)?;
    let days = |n: u64| Some((today.saturating_sub(n * DAY), u64::MAX));
    let text = text.to_ascii_lowercase();
    match &*text {
        "today" => return days(0),
        "yesterday" => return Some((today - DAY, today)),
        "week" => return days(7),
        "month" => return days(30),
        "year" => return days(365),
        _ => {}
    }
    if let Some(n) = text.strip_suffix('d') {
        return n.parse().ok().filter(|n| *n < 100_000).and_then(days);
    }
    let bare = text.trim_start_matches(['<', '>', '=']);
    let mut parts = bare.split(['-', '/']).map(|p| p.parse::<u16>().ok());
    let year = parts.next()?.filter(|y| (1980..2200).contains(y))?;
    let range = match (parts.next(), parts.next()) {
        (None, _) => (day_start(year, 1, 1)?, day_start(year + 1, 1, 1)?),
        (Some(month), None) => {
            let month = month?;
            let (y, m) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
            (day_start(year, month, 1)?, day_start(y, m, 1)?)
        }
        (Some(month), Some(day)) => {
            let start = day_start(year, month?, day?)?;
            (start, start + DAY)
        }
    };
    Some(match text.chars().next()? {
        '>' => (range.0, u64::MAX),
        '<' => (0, range.0),
        _ => range,
    })
}

fn number(time: FILETIME) -> u64 {
    u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)
}

/// Midnight on this PC's clock.
fn day_start(year: u16, month: u16, day: u16) -> Option<u64> {
    let time = SYSTEMTIME { wYear: year, wMonth: month, wDay: day, ..Default::default() };
    let (mut local, mut universal) = (FILETIME::default(), FILETIME::default());
    // SAFETY: reads and writes the structures it is given.
    let ok = unsafe {
        SystemTimeToFileTime(&time, &mut local) != 0 && LocalFileTimeToFileTime(&local, &mut universal) != 0
    };
    ok.then(|| number(universal))
}

/// On this PC's clock; `None` for "unknown".
fn moment(modified: u64) -> Option<SYSTEMTIME> {
    if modified == 0 {
        return None;
    }
    let time = FILETIME { dwLowDateTime: modified as u32, dwHighDateTime: (modified >> 32) as u32 };
    let (mut local, mut parts) = (FILETIME::default(), SYSTEMTIME::default());
    // SAFETY: reads and writes the structures it is given.
    let ok = unsafe {
        FileTimeToLocalFileTime(&time, &mut local) != 0 && FileTimeToSystemTime(&local, &mut parts) != 0
    };
    ok.then_some(parts)
}

/// `2026-12-24`, or nothing for "unknown".
pub fn date(modified: u64) -> String {
    let date = moment(modified).map(|t| format!("{:04}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay));
    date.unwrap_or_default()
}

/// Date and time as in a ZIP file, which begins with 1980.
#[cfg(feature = "tool-phone")]
pub(crate) fn dos_time(modified: u64) -> u32 {
    let Some(t) = moment(modified).filter(|t| (1980..2108).contains(&t.wYear)) else { return 0x21 << 16 };
    let date = u32::from(t.wYear - 1980) << 9 | u32::from(t.wMonth) << 5 | u32::from(t.wDay);
    date << 16 | u32::from(t.wHour) << 11 | u32::from(t.wMinute) << 5 | u32::from(t.wSecond / 2)
}

/// How names are compared. Cheap to clone per worker thread.
#[derive(Clone)]
pub enum Matcher {
    All,
    /// `"annual report"`: exactly this, anywhere in the name.
    Exact(String),
    /// `*.log`, `report-??.pdf`
    Pattern(GlobMatcher),
    Fuzzy(Box<Ranker>),
}

impl Matcher {
    pub fn new(text: &str) -> Self {
        let text = text.trim();
        if text.is_empty() {
            return Self::All;
        }
        if let Some(exact) = text.strip_prefix('"') {
            let exact = exact.trim_end_matches('"');
            return if exact.is_empty() { Self::All } else { Self::Exact(fold(exact).to_lowercase()) };
        }
        if text.contains(['*', '?']) {
            // Only the wildcards that Windows knows are special.
            let escaped: String = text
                .chars()
                .map(|c| if matches!(c, '[' | ']' | '{' | '}') { format!("[{c}]") } else { c.to_string() })
                .collect();
            if let Ok(glob) = GlobBuilder::new(&escaped).case_insensitive(true).build() {
                return Self::Pattern(glob.compile_matcher());
            }
        }
        Self::Fuzzy(Box::new(Ranker::new(text)))
    }

    pub fn score(&mut self, catalog: &Catalog, entry: &Entry) -> Option<u32> {
        let name = catalog.name(entry);
        match self {
            Self::All => Some(0),
            Self::Exact(text) => fold(name).to_lowercase().contains(&**text).then_some(100),
            Self::Pattern(glob) => glob.is_match(name).then_some(100),
            Self::Fuzzy(ranker) => ranker.score(name).or_else(|| {
                // Some of the words may name the folder instead.
                let words = ranker.words();
                let name = if words.is_empty() { return None } else { fold(name).to_lowercase() };
                let in_name = words.iter().filter(|w| name.contains(**w)).count();
                if in_name == 0 {
                    return None;
                }
                let folder = fold(&catalog.folders[entry.folder as usize].path).to_lowercase();
                words
                    .iter()
                    .all(|w| name.contains(*w) || folder.contains(*w))
                    .then_some(20 + 10 * in_name as u32)
            }),
        }
    }

    pub fn highlight(&mut self, name: &str) -> Vec<u32> {
        match self {
            Self::All | Self::Pattern(_) => Vec::new(),
            Self::Exact(text) => Ranker::new(text).highlight(name),
            Self::Fuzzy(ranker) => ranker.highlight(name),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conditions(text: &str) -> Conditions {
        Conditions::new(&Query {
            root: r"C:\".into(),
            text: text.into(),
            what: What::All,
            subfolders: true,
            contents: false,
            order: Order::Match,
            limit: 10,
        })
    }

    #[test]
    fn sizes() {
        const MB: u64 = 1024 * 1024;
        assert_eq!(size_range(">10mb"), Some((10 * MB + 1, u64::MAX)));
        assert_eq!(size_range(">=10mb"), Some((10 * MB, u64::MAX)));
        assert_eq!(size_range(">0"), Some((1, u64::MAX)));
        assert_eq!(size_range("1.5m"), Some((MB + MB / 2, u64::MAX)));
        assert_eq!(size_range("<1KB"), Some((0, 1024)));
        assert_eq!(size_range("1mb-2mb"), Some((MB, 2 * MB + 1)));
        for unfinished in ["", ">", "x", "10q", "-"] {
            assert_eq!(size_range(unfinished), None, "{unfinished}");
        }
    }

    #[test]
    fn dates() {
        let (start, end) = date_range("2026-12").unwrap();
        assert_eq!((date(start), date(end - DAY)), ("2026-12-01".into(), "2026-12-31".into()));
        assert_eq!(date(date_range("2024-02-29").unwrap().0), "2024-02-29");
        assert_eq!(date_range(">2026").unwrap(), (day_start(2026, 1, 1).unwrap(), u64::MAX));
        assert_eq!(date_range("<2026").unwrap(), (0, day_start(2026, 1, 1).unwrap()));
        let (today, _) = date_range("today").unwrap();
        assert_eq!(date_range("yesterday").unwrap(), (today - DAY, today));
        assert_eq!(date_range("7d"), date_range("week"));
        for unfinished in ["", "20", "2026-13", "2026-02-30", "d", ">"] {
            assert_eq!(date_range(unfinished), None, "{unfinished}");
        }
    }

    #[test]
    fn filters_leave_the_text() {
        let c = conditions("pdf: size:>1mb annual date:year report");
        assert_eq!(c.text, "annual report");
        assert!(c.size.0 == 1024 * 1024 + 1 && c.modified.0 > 0 && !c.filter.is_empty());
        assert!(conditions("").is_empty() && !conditions("size:0").text.contains("size"));
        // Half-typed filters are neither text nor a restriction.
        assert!(conditions("size: date:20").is_empty());
        assert_eq!(conditions("size matters").text, "size matters");
    }
}
