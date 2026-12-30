//! The text of a PDF file, good enough to search and to preview.
//!
//! PDF files say where to paint which glyph, not what the text is. This puts
//! glyphs back into lines by position, right-to-left text into reading order,
//! and joined letter shapes back into letters. Scanned pages have no text, and
//! encrypted files are left alone.
//!
//! Files may be damaged or hostile: nothing here indexes without a check,
//! recursion and output are limited, and whatever is not understood is skipped.

use std::collections::{HashMap, HashSet};

use super::forms::FORMS;

const MOST_UNPACKED: usize = 64 * 1024 * 1024;
const MOST_TEXT: usize = 16 * 1024 * 1024;
const MOST_PAGES: usize = 20_000;
const DEEPEST: usize = 24;

#[derive(Debug, Clone, PartialEq)]
enum Value {
    Null,
    Number(f64),
    Text(Vec<u8>),
    Name(Vec<u8>),
    List(Vec<Value>),
    Dict(Dict),
    Ref(u32),
    /// An operator in a page, or a keyword.
    Word(Vec<u8>),
}

type Dict = HashMap<Vec<u8>, Value>;

impl Value {
    fn number(&self) -> Option<f64> {
        if let Self::Number(n) = self { Some(*n) } else { None }
    }

    fn name(&self) -> Option<&[u8]> {
        if let Self::Name(n) = self { Some(n) } else { None }
    }

    fn dict(&self) -> Option<&Dict> {
        if let Self::Dict(d) = self { Some(d) } else { None }
    }
}

struct Parser<'a> {
    data: &'a [u8],
    at: usize,
}

fn is_space(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}

fn is_delimiter(b: u8) -> bool {
    matches!(b, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

fn hex(b: u8) -> Option<u8> {
    char::from(b).to_digit(16).map(|d| d as u8)
}

impl<'a> Parser<'a> {
    fn new(data: &'a [u8], at: usize) -> Self {
        Self { data, at }
    }

    fn peek(&self) -> Option<u8> {
        self.data.get(self.at).copied()
    }

    fn skip_space(&mut self) {
        while let Some(b) = self.peek() {
            if b == b'%' {
                while self.peek().is_some_and(|b| b != b'\n' && b != b'\r') {
                    self.at += 1;
                }
            } else if is_space(b) {
                self.at += 1;
            } else {
                return;
            }
        }
    }

    /// The next value; `None` at the end or at a stray closing bracket.
    fn value(&mut self, depth: usize) -> Option<Value> {
        self.skip_space();
        if depth > DEEPEST {
            return None;
        }
        match self.peek()? {
            b'/' => {
                self.at += 1;
                Some(Value::Name(self.name()))
            }
            b'(' => Some(Value::Text(self.literal())),
            b'<' if self.data.get(self.at + 1) == Some(&b'<') => {
                self.at += 2;
                let mut dict = Dict::new();
                loop {
                    self.skip_space();
                    match self.peek() {
                        None => break,
                        Some(b'>') => {
                            self.at += 2;
                            break;
                        }
                        Some(b'/') => {
                            self.at += 1;
                            let key = self.name();
                            let Some(value) = self.reference_or_value(depth + 1) else { break };
                            dict.insert(key, value);
                        }
                        Some(_) => {
                            // Damaged; go on with whatever comes next.
                            self.value(depth + 1)?;
                        }
                    }
                }
                Some(Value::Dict(dict))
            }
            b'<' => {
                self.at += 1;
                let mut digits = Vec::new();
                while let Some(b) = self.peek() {
                    self.at += 1;
                    if b == b'>' {
                        break;
                    }
                    digits.extend(hex(b));
                }
                let pair = |p: &[u8]| p[0] << 4 | p.get(1).copied().unwrap_or(0);
                Some(Value::Text(digits.chunks(2).map(pair).collect()))
            }
            b'[' => {
                self.at += 1;
                let mut list = Vec::new();
                loop {
                    self.skip_space();
                    match self.peek() {
                        None => break,
                        Some(b']') => {
                            self.at += 1;
                            break;
                        }
                        Some(_) => match self.reference_or_value(depth + 1) {
                            Some(value) => list.push(value),
                            None => break,
                        },
                    }
                }
                Some(Value::List(list))
            }
            b')' | b'>' | b']' | b'{' | b'}' => {
                self.at += 1;
                Some(Value::Null)
            }
            _ => {
                let start = self.at;
                while self.peek().is_some_and(|b| !is_space(b) && !is_delimiter(b)) {
                    self.at += 1;
                }
                let word = &self.data[start..self.at];
                let text = std::str::from_utf8(word).unwrap_or_default();
                let looks_numeric = word.first().is_some_and(|b| b.is_ascii_digit() || b"+-.".contains(b));
                Some(match text.parse::<f64>() {
                    Ok(n) if looks_numeric && n.is_finite() => Value::Number(n),
                    _ => Value::Word(word.to_vec()),
                })
            }
        }
    }

    /// Inside dictionaries and lists, `12 0 R` is one value.
    fn reference_or_value(&mut self, depth: usize) -> Option<Value> {
        let value = self.value(depth)?;
        if let Value::Number(id) = value
            && id >= 0.0
            && id.fract() == 0.0
        {
            let back = self.at;
            if let Some(Value::Number(_)) = self.value(depth)
                && self.value(depth) == Some(Value::Word(b"R".to_vec()))
            {
                return Some(Value::Ref(id as u32));
            }
            self.at = back;
        }
        Some(value)
    }

    fn name(&mut self) -> Vec<u8> {
        let mut name = Vec::new();
        while let Some(b) = self.peek().filter(|b| !is_space(*b) && !is_delimiter(*b)) {
            self.at += 1;
            let code = (b == b'#').then(|| {
                let high = hex(*self.data.get(self.at)?)?;
                Some(high << 4 | hex(*self.data.get(self.at + 1)?)?)
            });
            if let Some(Some(code)) = code {
                name.push(code);
                self.at += 2;
            } else {
                name.push(b);
            }
        }
        name
    }

    fn literal(&mut self) -> Vec<u8> {
        self.at += 1;
        let (mut text, mut open) = (Vec::new(), 1);
        while let Some(b) = self.peek() {
            self.at += 1;
            match b {
                b'(' => open += 1,
                b')' => {
                    open -= 1;
                    if open == 0 {
                        break;
                    }
                }
                b'\\' => {
                    let Some(next) = self.peek() else { break };
                    self.at += 1;
                    match next {
                        b'n' => text.push(b'\n'),
                        b'r' => text.push(b'\r'),
                        b't' => text.push(b'\t'),
                        b'b' => text.push(8),
                        b'f' => text.push(12),
                        b'\r' => {
                            if self.peek() == Some(b'\n') {
                                self.at += 1;
                            }
                        }
                        b'\n' => {}
                        b'0'..=b'7' => {
                            let mut code = u32::from(next - b'0');
                            for _ in 0..2 {
                                let Some(d @ b'0'..=b'7') = self.peek() else { break };
                                code = code * 8 + u32::from(d - b'0');
                                self.at += 1;
                            }
                            text.push(code as u8);
                        }
                        other => text.push(other),
                    }
                    continue;
                }
                _ => {}
            }
            text.push(b);
        }
        text
    }
}

fn find(data: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    let rest = data.get(from..)?;
    let first = *needle.first()?;
    let mut at = 0;
    while let Some(next) = rest.get(at..)?.iter().position(|b| *b == first) {
        at += next;
        if rest[at..].starts_with(needle) {
            return Some(from + at);
        }
        at += 1;
    }
    None
}

struct File<'a> {
    data: &'a [u8],
    /// Where each object starts; the last one with a number counts.
    offsets: HashMap<u32, usize>,
    /// Objects that were packed together.
    packed: HashMap<u32, Value>,
    unpacked: usize,
}

impl<'a> File<'a> {
    fn open(data: &'a [u8]) -> Option<Self> {
        if find(data.get(..data.len().min(1024))?, b"%PDF-", 0).is_none()
            || find(data, b"/Encrypt", 0).is_some()
        {
            return None;
        }
        // The table of objects is often damaged, so look for the objects.
        let mut offsets = HashMap::new();
        let mut at = 0;
        while let Some(found) = find(data, b"obj", at) {
            at = found + 3;
            let before = |mut end: usize, wanted: fn(u8) -> bool| {
                while end > 0 && wanted(data[end - 1]) {
                    end -= 1;
                }
                end
            };
            let generation_end = before(found, is_space);
            let generation = before(generation_end, |b| b.is_ascii_digit());
            let id_end = before(generation, is_space);
            let id = before(id_end, |b| b.is_ascii_digit());
            if generation < generation_end
                && id_end < generation
                && let Some(id) = std::str::from_utf8(&data[id..id_end]).ok().and_then(|t| t.parse().ok())
            {
                offsets.insert(id, at);
            }
        }
        let mut file = Self { data, offsets, packed: HashMap::new(), unpacked: 0 };
        file.unpack_objects();
        Some(file)
    }

    fn unpack_objects(&mut self) {
        let mut ids: Vec<u32> = self.offsets.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let Some(Value::Dict(dict)) = self.object(id) else { continue };
            if dict.get(&b"Type"[..]).and_then(Value::name) != Some(b"ObjStm") {
                continue;
            }
            let number = |key: &[u8]| self.follow(dict.get(key)).and_then(|v| v.number());
            let (Some(count), Some(first)) = (number(b"N"), number(b"First")) else { continue };
            let Some(data) = self.stream(id) else { continue };
            let mut head = Parser::new(&data, 0);
            for _ in 0..(count as usize).min(data.len()) {
                let (Some(Value::Number(id)), Some(Value::Number(at))) = (head.value(0), head.value(0))
                else {
                    break;
                };
                let start = (first as usize).saturating_add(at as usize);
                if start < data.len()
                    && let Some(value) = Parser::new(&data, start).reference_or_value(0)
                {
                    self.packed.insert(id as u32, value);
                }
            }
        }
    }

    fn object(&self, id: u32) -> Option<Value> {
        match self.offsets.get(&id) {
            Some(&at) => Parser::new(self.data, at).reference_or_value(0),
            None => self.packed.get(&id).cloned(),
        }
    }

    fn follow(&self, value: Option<&Value>) -> Option<Value> {
        let mut value = value?.clone();
        for _ in 0..8 {
            let Value::Ref(id) = value else { return Some(value) };
            value = self.object(id)?;
        }
        None
    }

    fn get(&self, dict: &Dict, key: &[u8]) -> Option<Value> {
        self.follow(dict.get(key))
    }

    fn get_dict(&self, dict: &Dict, key: &[u8]) -> Option<Dict> {
        match self.get(dict, key)? {
            Value::Dict(d) => Some(d),
            _ => None,
        }
    }

    /// The unpacked contents of a stream object.
    fn stream(&mut self, id: u32) -> Option<Vec<u8>> {
        let mut parser = Parser::new(self.data, *self.offsets.get(&id)?);
        let Value::Dict(dict) = parser.value(0)? else { return None };
        parser.skip_space();
        if !self.data.get(parser.at..)?.starts_with(b"stream") {
            return None;
        }
        let mut start = parser.at + 6;
        if self.data.get(start) == Some(&b'\r') {
            start += 1;
        }
        if self.data.get(start) == Some(&b'\n') {
            start += 1;
        }
        let stated = self.get(&dict, b"Length").and_then(|v| v.number()).map(|n| start + n.max(0.0) as usize);
        let is_end = |end: &usize| {
            let mut after = Parser::new(self.data, *end);
            after.skip_space();
            self.data.get(after.at..).is_some_and(|d| d.starts_with(b"endstream"))
        };
        let end = match stated.filter(is_end) {
            Some(end) => end,
            None => find(self.data, b"endstream", start)?,
        };
        let mut data = self.data.get(start..end)?.to_vec();
        let filters = match self.get(&dict, b"Filter") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::List(list)) => list.iter().filter_map(|f| self.follow(Some(f))).collect(),
            Some(one) => vec![one],
        };
        for filter in filters {
            data = match filter.name()? {
                b"FlateDecode" | b"Fl" => {
                    let left = MOST_UNPACKED.checked_sub(self.unpacked)?;
                    match miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&data, left) {
                        Ok(data) => data,
                        // What came before the damage is still good.
                        Err(failed) => failed.output,
                    }
                }
                b"ASCIIHexDecode" | b"AHx" => {
                    let digits: Vec<u8> = data.iter().filter_map(|b| hex(*b)).collect();
                    digits.chunks(2).map(|p| p[0] << 4 | p.get(1).copied().unwrap_or(0)).collect()
                }
                b"ASCII85Decode" | b"A85" => ascii85(&data),
                // Pictures, and compression that is no longer used.
                _ => return None,
            };
            self.unpacked += data.len();
        }
        Some(data)
    }

    /// Pages in reading order, with the resources that they inherit.
    fn pages(&self) -> Vec<(Dict, Dict)> {
        let is_type = |value: &Value, wanted: &[u8]| {
            value.dict().and_then(|d| d.get(&b"Type"[..])).and_then(Value::name) == Some(wanted)
        };
        let mut ids: Vec<u32> = self.offsets.keys().chain(self.packed.keys()).copied().collect();
        ids.sort_unstable();
        ids.dedup();
        let mut pages = Vec::new();
        let mut seen = HashSet::new();
        // An updated file can have an old catalog too; the newest comes last.
        for id in ids.iter().rev() {
            if let Some(catalog) = self.object(*id).filter(|v| is_type(v, b"Catalog"))
                && let Some(root) = catalog.dict().and_then(|d| d.get(&b"Pages"[..]))
            {
                self.collect_pages(root, &Dict::new(), &mut seen, &mut pages, 0);
                if !pages.is_empty() {
                    return pages;
                }
            }
        }
        for id in ids {
            if let Some(Value::Dict(page)) = self.object(id).filter(|v| is_type(v, b"Page")) {
                let resources = self.get_dict(&page, b"Resources").unwrap_or_default();
                pages.push((page, resources));
            }
        }
        pages
    }

    fn collect_pages(
        &self,
        node: &Value,
        inherited: &Dict,
        seen: &mut HashSet<u32>,
        pages: &mut Vec<(Dict, Dict)>,
        depth: usize,
    ) {
        if let Value::Ref(id) = node
            && !seen.insert(*id)
        {
            return;
        }
        let Some(Value::Dict(node)) = self.follow(Some(node)) else { return };
        if depth > DEEPEST || pages.len() >= MOST_PAGES {
            return;
        }
        let resources = self.get_dict(&node, b"Resources").unwrap_or_else(|| inherited.clone());
        match self.get(&node, b"Kids") {
            Some(Value::List(kids)) => {
                for kid in &kids {
                    self.collect_pages(kid, &resources, seen, pages, depth + 1);
                }
            }
            _ => pages.push((node, resources)),
        }
    }
}

fn ascii85(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut group = Vec::with_capacity(5);
    let mut flush = |group: &mut Vec<u8>| {
        let count = group.len();
        if count > 1 {
            group.resize(5, 84);
            let value = group.iter().fold(0u32, |v, d| v.wrapping_mul(85).wrapping_add(u32::from(*d)));
            out.extend_from_slice(&value.to_be_bytes()[..count - 1]);
        }
        group.clear();
    };
    for &b in data {
        match b {
            b'~' => break,
            b'z' if group.is_empty() => {
                group.extend([0; 5]);
                flush(&mut group);
            }
            b'!'..=b'u' => {
                group.push(b - b'!');
                if group.len() == 5 {
                    flush(&mut group);
                }
            }
            _ => {}
        }
    }
    flush(&mut group);
    out
}

/// How the codes of a font become letters, and how wide they are.
#[derive(Default)]
struct Font {
    letters: HashMap<u32, String>,
    two_bytes: bool,
    widths: HashMap<u32, f64>,
    usual_width: f64,
}

impl Font {
    fn load(file: &mut File, dict: &Dict) -> Self {
        let two_bytes = file.get(dict, b"Subtype").is_some_and(|v| v.name() == Some(b"Type0"));
        let mut font = Self { two_bytes, usual_width: 500.0, ..Self::default() };
        if two_bytes {
            font.usual_width = 1000.0;
            let descendant = match file.get(dict, b"DescendantFonts") {
                Some(Value::List(list)) => file.follow(list.first()),
                other => other,
            };
            if let Some(Value::Dict(descendant)) = descendant {
                if let Some(Value::Number(width)) = file.get(&descendant, b"DW") {
                    font.usual_width = width;
                }
                if let Some(Value::List(widths)) = file.get(&descendant, b"W") {
                    font.read_wide_widths(file, &widths);
                }
            }
        } else {
            font.read_encoding(file, dict);
            let first = file.get(dict, b"FirstChar").and_then(|v| v.number()).unwrap_or(0.0) as u32;
            if let Some(Value::List(widths)) = file.get(dict, b"Widths") {
                for (code, width) in (first..).zip(&widths) {
                    if let Some(Value::Number(width)) = file.follow(Some(width)) {
                        font.widths.insert(code, width);
                    }
                }
            }
        }
        if let Some(Value::Ref(id)) = dict.get(&b"ToUnicode"[..])
            && let Some(map) = file.stream(*id)
        {
            font.read_map(&map);
        }
        font
    }

    /// `1 [500 600] 7 9 1000`: from code 1 on, and for codes 7 to 9.
    fn read_wide_widths(&mut self, file: &File, widths: &[Value]) {
        let mut at = 0;
        while let Some(Value::Number(first)) = widths.get(at) {
            let first = *first as u32;
            match (file.follow(widths.get(at + 1)), widths.get(at + 2)) {
                (Some(Value::List(list)), _) => {
                    self.widths.extend((first..).zip(list.iter().filter_map(Value::number)));
                    at += 2;
                }
                (Some(Value::Number(last)), Some(Value::Number(width))) => {
                    for code in first..=(last as u32).min(first.saturating_add(0xFFFF)) {
                        self.widths.insert(code, *width);
                    }
                    at += 3;
                }
                _ => return,
            }
        }
    }

    fn read_encoding(&mut self, file: &File, dict: &Dict) {
        for code in 32..=255u8 {
            self.letters.insert(u32::from(code), windows_1252(code).to_string());
        }
        let Some(Value::Dict(encoding)) = file.get(dict, b"Encoding") else { return };
        let Some(Value::List(differences)) = file.get(&encoding, b"Differences") else { return };
        let mut code = 0;
        for item in &differences {
            match item {
                Value::Number(n) => code = *n as u32,
                Value::Name(name) => {
                    match glyph_name(name) {
                        Some(letter) => self.letters.insert(code, letter),
                        None => self.letters.remove(&code),
                    };
                    code = code.saturating_add(1);
                }
                _ => {}
            }
        }
    }

    fn read_map(&mut self, map: &[u8]) {
        let utf16 = |bytes: &[u8]| -> String {
            let units = bytes.as_chunks::<2>().0.iter().map(|p| u16::from_be_bytes(*p));
            char::decode_utf16(units).filter_map(Result::ok).filter(|c| *c != '\0').collect()
        };
        let code = |bytes: &[u8]| bytes.iter().take(4).fold(0u32, |v, b| v << 8 | u32::from(*b));
        let mut parser = Parser::new(map, 0);
        let mut waiting: Vec<Value> = Vec::new();
        while let Some(value) = parser.value(0) {
            let Value::Word(word) = &value else {
                waiting.push(value);
                continue;
            };
            match &word[..] {
                b"endcodespacerange" => {
                    if let Some(Value::Text(last)) = waiting.last() {
                        self.two_bytes = last.len() > 1;
                    }
                }
                b"endbfchar" => {
                    for pair in waiting.as_chunks::<2>().0 {
                        if let [Value::Text(from), Value::Text(to)] = pair {
                            self.letters.insert(code(from), utf16(to));
                        }
                    }
                }
                b"endbfrange" => {
                    for range in waiting.as_chunks::<3>().0 {
                        let [Value::Text(first), Value::Text(last), to] = range else { continue };
                        let codes = code(first)..=code(last).min(code(first).saturating_add(0xFFFF));
                        match to {
                            Value::List(list) => {
                                for (code, to) in codes.zip(list) {
                                    if let Value::Text(to) = to {
                                        self.letters.insert(code, utf16(to));
                                    }
                                }
                            }
                            Value::Text(to) => {
                                let mut to = to.clone();
                                for code in codes {
                                    self.letters.insert(code, utf16(&to));
                                    for byte in to.iter_mut().rev() {
                                        *byte = byte.wrapping_add(1);
                                        if *byte != 0 {
                                            break;
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            waiting.clear();
        }
    }
}

fn windows_1252(code: u8) -> char {
    const HIGH: [char; 32] = [
        '€', ' ', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', ' ', 'Ž', ' ', ' ', '‘', '’', '“',
        '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', ' ', 'ž', 'Ÿ',
    ];
    if (0x80..0xA0).contains(&code) { HIGH[usize::from(code - 0x80)] } else { char::from(code) }
}

fn glyph_name(name: &[u8]) -> Option<String> {
    const NAMES: [(&str, &str); 44] = [
        ("space", " "),
        ("period", "."),
        ("comma", ","),
        ("colon", ":"),
        ("semicolon", ";"),
        ("hyphen", "-"),
        ("minus", "-"),
        ("endash", "–"),
        ("emdash", "—"),
        ("underscore", "_"),
        ("slash", "/"),
        ("backslash", "\\"),
        ("parenleft", "("),
        ("parenright", ")"),
        ("bracketleft", "["),
        ("bracketright", "]"),
        ("quotesingle", "'"),
        ("quotedbl", "\""),
        ("quoteleft", "‘"),
        ("quoteright", "’"),
        ("quotedblleft", "“"),
        ("quotedblright", "”"),
        ("exclam", "!"),
        ("question", "?"),
        ("at", "@"),
        ("numbersign", "#"),
        ("percent", "%"),
        ("ampersand", "&"),
        ("asterisk", "*"),
        ("plus", "+"),
        ("equal", "="),
        ("bullet", "•"),
        ("zero", "0"),
        ("one", "1"),
        ("two", "2"),
        ("three", "3"),
        ("four", "4"),
        ("five", "5"),
        ("six", "6"),
        ("seven", "7"),
        ("eight", "8"),
        ("nine", "9"),
        ("fi", "fi"),
        ("fl", "fl"),
    ];
    let name = std::str::from_utf8(name).ok()?;
    let name = name.split('.').next().filter(|n| !n.is_empty()).unwrap_or(name);
    if name.chars().count() == 1 {
        return Some(name.into());
    }
    if let Some((_, letter)) = NAMES.iter().find(|(known, _)| *known == name) {
        return Some((*letter).into());
    }
    let code = name.strip_prefix("uni").or_else(|| name.strip_prefix('u'))?;
    let code = u32::from_str_radix(code.get(..4.min(code.len()))?, 16).ok()?;
    char::from_u32(code).map(String::from)
}

type Matrix = [f64; 6];

fn multiply(a: &Matrix, b: &Matrix) -> Matrix {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// One painted glyph of the current line.
struct Glyph {
    from: f64,
    to: f64,
    text: String,
}

/// Puts glyphs together to lines.
#[derive(Default)]
struct Lines {
    text: String,
    glyphs: Vec<Glyph>,
    /// Height of the current baseline, and the size of its letters.
    baseline: f64,
    size: f64,
}

impl Lines {
    fn add(&mut self, along: f64, across: f64, width: f64, size: f64, text: &str) {
        let moved = (across - self.baseline).abs() > 0.4 * size.max(self.size).max(0.1);
        if moved && !self.glyphs.is_empty() {
            self.end_line();
        }
        (self.baseline, self.size) = (across, size);
        self.glyphs.push(Glyph { from: along, to: along + width.max(0.0), text: text.into() });
    }

    fn end_line(&mut self) {
        let mut glyphs = std::mem::take(&mut self.glyphs);
        // Whatever order they were painted in; accents stay behind their letter.
        glyphs.sort_by(|a, b| a.from.total_cmp(&b.from));
        join_marks(&mut glyphs);
        let mut pieces: Vec<String> = Vec::with_capacity(glyphs.len());
        let mut end = f64::NAN;
        for glyph in glyphs {
            if glyph.from - end > 0.17 * self.size {
                pieces.push(" ".into());
            }
            end = if end.is_nan() { glyph.to } else { end.max(glyph.to) };
            pieces.push(glyph.text);
        }
        for piece in reading_order(pieces) {
            for c in piece.chars() {
                match FORMS.binary_search_by_key(&c, |(form, _)| *form) {
                    Ok(at) => self.text.push_str(FORMS[at].1),
                    Err(_) if c.is_whitespace() || c == '\u{A0}' => {
                        if !self.text.ends_with([' ', '\n']) {
                            self.text.push(' ');
                        }
                    }
                    Err(_) if c.is_control() => {}
                    Err(_) => self.text.push(c),
                }
            }
        }
        if !self.text.is_empty() && !self.text.ends_with('\n') {
            self.text.push('\n');
        }
    }
}

/// Put accents that are painted on their own behind the letter they sit on.
fn join_marks(glyphs: &mut Vec<Glyph>) {
    let is_mark = |g: &Glyph| {
        !g.text.is_empty()
            && g.text.chars().all(|c| {
                matches!(c, '\u{0300}'..='\u{036F}' | '\u{064B}'..='\u{065F}' | '\u{0670}' | '\u{06D6}'..='\u{06DC}')
            })
    };
    let mut at = 0;
    while at < glyphs.len() {
        if !is_mark(&glyphs[at]) {
            at += 1;
            continue;
        }
        let x = glyphs[at].from;
        let distance = |g: &Glyph| (g.from - x).max(x - g.to).max(0.0);
        // Only the neighbours can be under it; the list is sorted.
        let near = at.saturating_sub(3)..(at + 4).min(glyphs.len());
        let base = near
            .filter(|i| !is_mark(&glyphs[*i]) && !glyphs[*i].text.trim().is_empty())
            .min_by(|a, b| distance(&glyphs[*a]).total_cmp(&distance(&glyphs[*b])));
        let Some(base) = base else {
            at += 1;
            continue;
        };
        let mark = glyphs.remove(at);
        glyphs[if base > at { base - 1 } else { base }].text += &mark.text;
    }
}

fn is_rtl(piece: &str) -> bool {
    piece.chars().any(|c| {
        matches!(c, '\u{0590}'..='\u{08FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFC}')
            && !c.is_numeric()
    })
}

fn is_ltr(piece: &str) -> bool {
    piece.chars().any(|c| c.is_alphanumeric()) && !is_rtl(piece)
}

/// From left-to-right on paper to the order in which it is read.
fn reading_order(mut pieces: Vec<String>) -> Vec<String> {
    let rtl = pieces.iter().filter(|p| is_rtl(p)).count();
    if rtl == 0 {
        return pieces;
    }
    let letters = pieces.iter().filter(|p| p.chars().any(char::is_alphabetic)).count();
    // Reverse the runs that are written against the direction of the line.
    let reverse_runs = |pieces: &mut Vec<String>, wanted: fn(&str) -> bool, other: fn(&str) -> bool| {
        let mut at = 0;
        while at < pieces.len() {
            if !wanted(&pieces[at]) {
                at += 1;
                continue;
            }
            let (start, mut end) = (at, at + 1);
            while at < pieces.len() && !other(&pieces[at]) {
                if wanted(&pieces[at]) {
                    end = at + 1;
                }
                at += 1;
            }
            pieces[start..end].reverse();
        }
    };
    if rtl * 2 >= letters {
        pieces.reverse();
        reverse_runs(&mut pieces, is_ltr, is_rtl);
    } else {
        reverse_runs(&mut pieces, is_rtl, is_ltr);
    }
    pieces
}

struct Reader<'a, 'f> {
    file: &'f mut File<'a>,
    fonts: HashMap<Vec<u8>, Font>,
    lines: Lines,
    cancelled: &'f dyn Fn() -> bool,
    limit: usize,
}

#[derive(Clone)]
struct State {
    matrix: Matrix,
    font: Vec<u8>,
    size: f64,
    letter_space: f64,
    word_space: f64,
    stretch: f64,
    leading: f64,
    rise: f64,
}

impl Reader<'_, '_> {
    fn is_full(&self) -> bool {
        self.lines.text.len() >= self.limit || (self.cancelled)()
    }

    /// Fonts are named per page, so they are cached by what the name means.
    fn font_key(&mut self, resources: &Dict, name: &[u8]) -> Vec<u8> {
        let fonts = self.file.get_dict(resources, b"Font").unwrap_or_default();
        let key = match fonts.get(name) {
            Some(Value::Ref(id)) => id.to_string().into_bytes(),
            _ => [b"/", name].concat(),
        };
        if !self.fonts.contains_key(&key) {
            let dict = self.file.get_dict(&fonts, name).unwrap_or_default();
            let font = Font::load(self.file, &dict);
            self.fonts.insert(key.clone(), font);
        }
        key
    }

    fn run(&mut self, content: &[u8], resources: &Dict, matrix: Matrix, depth: usize) {
        let mut parser = Parser::new(content, 0);
        let mut operands: Vec<Value> = Vec::new();
        let mut state = State {
            matrix,
            font: Vec::new(),
            size: 1.0,
            letter_space: 0.0,
            word_space: 0.0,
            stretch: 1.0,
            leading: 0.0,
            rise: 0.0,
        };
        let mut saved: Vec<State> = Vec::new();
        let (mut line, mut text) = (IDENTITY, IDENTITY);
        while let Some(value) = parser.value(0) {
            let Value::Word(word) = value else {
                if operands.len() < 512 {
                    operands.push(value);
                }
                continue;
            };
            let number = |at: usize| operands.get(at).and_then(Value::number).unwrap_or(0.0);
            let six = || [number(0), number(1), number(2), number(3), number(4), number(5)];
            match &word[..] {
                b"q" if saved.len() < 256 => saved.push(state.clone()),
                b"Q" => state = saved.pop().unwrap_or(state),
                b"cm" => state.matrix = multiply(&six(), &state.matrix),
                b"BT" => (line, text) = (IDENTITY, IDENTITY),
                b"Tf" => {
                    if let Some(Value::Name(name)) = operands.first() {
                        state.font = self.font_key(resources, name);
                        state.size = number(1);
                    }
                }
                b"Tc" => state.letter_space = number(0),
                b"Tw" => state.word_space = number(0),
                b"Tz" => state.stretch = number(0) / 100.0,
                b"TL" => state.leading = number(0),
                b"Ts" => state.rise = number(0),
                b"Td" | b"TD" => {
                    if word == b"TD" {
                        state.leading = -number(1);
                    }
                    line = multiply(&[1.0, 0.0, 0.0, 1.0, number(0), number(1)], &line);
                    text = line;
                }
                b"Tm" => {
                    line = six();
                    text = line;
                }
                b"T*" | b"'" | b"\"" => {
                    line = multiply(&[1.0, 0.0, 0.0, 1.0, 0.0, -state.leading], &line);
                    text = line;
                    if word == b"\"" {
                        (state.word_space, state.letter_space) = (number(0), number(1));
                    }
                    if let Some(Value::Text(codes)) = operands.last() {
                        self.show(codes, &state, &mut text);
                    }
                }
                b"Tj" => {
                    if let Some(Value::Text(codes)) = operands.last() {
                        self.show(codes, &state, &mut text);
                    }
                }
                b"TJ" => {
                    if let Some(Value::List(parts)) = operands.last() {
                        for part in parts {
                            match part {
                                Value::Text(codes) => self.show(codes, &state, &mut text),
                                Value::Number(back) => {
                                    let by = -back / 1000.0 * state.size * state.stretch;
                                    text = multiply(&[1.0, 0.0, 0.0, 1.0, by, 0.0], &text);
                                }
                                _ => {}
                            }
                        }
                    }
                }
                b"Do" if depth < 6 => {
                    if let Some(Value::Name(name)) = operands.first() {
                        self.form(name, resources, state.matrix, depth);
                    }
                }
                b"BI" => {
                    // A picture inside the page: skip its data.
                    let mut at = find(content, b"ID", parser.at).unwrap_or(content.len());
                    while let Some(end) = find(content, b"EI", at) {
                        at = end + 2;
                        let around = [content.get(end.wrapping_sub(1)), content.get(at)];
                        if around.iter().all(|b| b.is_none_or(|b| is_space(*b))) {
                            break;
                        }
                    }
                    parser.at = at.max(parser.at);
                }
                _ => {}
            }
            operands.clear();
            if self.is_full() {
                return;
            }
        }
    }

    /// A piece of a page that is kept separately, such as a letterhead.
    fn form(&mut self, name: &[u8], resources: &Dict, matrix: Matrix, depth: usize) {
        let objects = self.file.get_dict(resources, b"XObject").unwrap_or_default();
        let Some(Value::Ref(id)) = objects.get(name) else { return };
        let Some(Value::Dict(form)) = self.file.object(*id) else { return };
        if form.get(&b"Subtype"[..]).and_then(Value::name) != Some(b"Form") {
            return;
        }
        let own = match self.file.get(&form, b"Matrix") {
            Some(Value::List(m)) if m.len() == 6 => {
                let mut own = IDENTITY;
                own.iter_mut().zip(&m).for_each(|(to, from)| *to = from.number().unwrap_or(0.0));
                own
            }
            _ => IDENTITY,
        };
        let inner = self.file.get_dict(&form, b"Resources").unwrap_or_else(|| resources.clone());
        if let Some(content) = self.file.stream(*id) {
            self.run(&content, &inner, multiply(&own, &matrix), depth + 1);
        }
    }

    fn show(&mut self, codes: &[u8], state: &State, text: &mut Matrix) {
        let Some(font) = self.fonts.get(&state.font) else { return };
        for bytes in codes.chunks(if font.two_bytes { 2 } else { 1 }) {
            let code = bytes.iter().fold(0u32, |v, b| v << 8 | u32::from(*b));
            let width = font.widths.get(&code).copied().unwrap_or(font.usual_width) / 1000.0;
            let is_space = !font.two_bytes && code == 32;
            let spacing = state.letter_space + if is_space { state.word_space } else { 0.0 };
            let step = (width * state.size + spacing) * state.stretch;

            let place = multiply(&[1.0, 0.0, 0.0, 1.0, 0.0, state.rise], &multiply(text, &state.matrix));
            let scale = place[0].hypot(place[1]);
            if let Some(letters) = font.letters.get(&code).filter(|l| !l.is_empty())
                && scale > 0.0
                && place.iter().all(|n| n.is_finite())
            {
                // Along and across the direction of writing, whatever it is.
                let (cos, sin) = (place[0] / scale, place[1] / scale);
                let along = place[4] * cos + place[5] * sin;
                let across = place[5] * cos - place[4] * sin;
                let size = (state.size * scale).abs();
                self.lines.add(along, across, width * state.size * state.stretch * scale, size, letters);
            }
            *text = multiply(&[1.0, 0.0, 0.0, 1.0, step, 0.0], text);
        }
    }
}

/// All text, page by page, up to about `limit` bytes. `None` for files that are
/// encrypted or not PDF at all.
pub fn text(data: &[u8], limit: usize, cancelled: &dyn Fn() -> bool) -> Option<String> {
    let mut file = File::open(data)?;
    let pages = file.pages();
    let limit = limit.min(MOST_TEXT);
    let mut reader =
        Reader { file: &mut file, fonts: HashMap::new(), lines: Lines::default(), cancelled, limit };
    for (page, resources) in pages {
        let parts = match page.get(&b"Contents"[..]) {
            Some(Value::List(parts)) => parts.clone(),
            Some(one @ Value::Ref(id)) => match reader.file.object(*id) {
                Some(Value::List(parts)) => parts,
                _ => vec![one.clone()],
            },
            _ => continue,
        };
        // An instruction may begin in one part and end in the next.
        let mut content = Vec::new();
        for part in parts {
            if let Value::Ref(id) = part
                && let Some(data) = reader.file.stream(id)
            {
                content.extend(data);
                content.push(b'\n');
            }
        }
        reader.run(&content, &resources, IDENTITY, 0);
        reader.lines.end_line();
        if reader.is_full() {
            break;
        }
    }
    Some(reader.lines.text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(data: &[u8]) -> Option<String> {
        text(data, 1 << 20, &|| false)
    }

    /// A one-page file. `font` is the inside of its font dictionary.
    fn file(content: &[u8], font: &str, more: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = b"%PDF-1.4\n1 0 obj <</Type/Catalog/Pages 2 0 R>> endobj\n\
            2 0 obj <</Type/Pages/Kids[3 0 R]/Count 1/Resources<</Font<</F1 5 0 R>>>>>> endobj\n\
            3 0 obj <</Type/Page/Parent 2 0 R/Contents 4 0 R>> endobj\n"
            .to_vec();
        out.extend(format!("5 0 obj <</Type/Font {font}>> endobj\n").bytes());
        let packed = miniz_oxide::deflate::compress_to_vec_zlib(content, 6);
        for (id, dict, data) in std::iter::once(("4", "/Filter/FlateDecode", &packed[..]))
            .chain(more.iter().map(|(id, data)| (*id, "", *data)))
        {
            out.extend(format!("{id} 0 obj <<{dict}/Length {}>> stream\n", data.len()).bytes());
            out.extend(data);
            out.extend(b"\nendstream endobj\n");
        }
        out
    }

    const LATIN: &str = "/Subtype/TrueType/Encoding/WinAnsiEncoding";

    #[test]
    fn words_and_lines_come_from_positions() {
        let content = br"BT /F1 10 Tf 50 700 Td (Annual) Tj 40 0 Td (report \(2026\)) Tj
            0 -14 Td [(To) 20 (tal) -400 (due)] TJ ET";
        assert_eq!(read(&file(content, LATIN, &[])).unwrap(), "Annual report (2026)\nTotal due\n");
    }

    #[test]
    fn letters_painted_one_by_one_make_a_word() {
        let content =
            b"BT /F1 10 Tf 1 0 0 1 60 10 Tm (b) Tj 1 0 0 1 55 10 Tm (a) Tj 1 0 0 1 65 10 Tm (c) Tj ET";
        assert_eq!(read(&file(content, LATIN, &[])).unwrap(), "abc\n");
    }

    #[test]
    fn arabic_is_put_into_reading_order() {
        // "ملف 12" as painted, in joined shapes: 1 2, space, feh, lam, meem.
        let map = b"1 begincodespacerange <0000> <FFFF> endcodespacerange
            2 beginbfrange <0001> <0001> <FED2> <0010> <0011> <0031> endbfrange
            3 beginbfchar <0002> <FEE0> <0003> <FEE3> <0004> <0020> endbfchar";
        let content = b"BT /F1 10 Tf 9 9 Td <001000110004000100020003> Tj ET";
        let font = "/Subtype/Type0/Encoding/Identity-H/ToUnicode 6 0 R";
        assert_eq!(read(&file(content, font, &[("6", map)])).unwrap(), "ملف 12\n");
    }

    #[test]
    fn mixed_lines_keep_foreign_words_intact() {
        let order = |text: &str| reading_order(text.chars().map(String::from).collect()).concat();
        assert_eq!(order("PDF فلم"), "ملف PDF");
        assert_eq!(order("see فلم now please"), "see ملف now please");
        assert_eq!(order("plain"), "plain");
    }

    #[test]
    fn encrypted_and_other_files_are_refused() {
        let mut locked = file(b"BT ET", LATIN, &[]);
        locked.extend(b"trailer <</Encrypt 9 0 R>>");
        assert_eq!(read(&locked), None);
        assert_eq!(read(b"hello"), None);
        assert_eq!(read(b""), None);
    }

    #[test]
    fn damage_never_panics() {
        let whole = file(
            b"q 1 0 0 1 0 0 cm BT /F1 10 Tf (one) Tj ET BI /W 1 ID xx EI Q",
            "/Subtype/Type1/Encoding<</Differences[65/uni0645/a.alt/zzz]>>/Widths[1 2]/FirstChar 65",
            &[("7", b"<< [ ( << / < 1 0 R")],
        );
        assert_eq!(read(&whole).unwrap(), "one\n");
        for end in 0..whole.len() {
            let _ = read(&whole[..end]);
        }
        let mut seed = 7u32;
        for _ in 0..4000 {
            let mut damaged = whole.clone();
            for _ in 0..4 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let at = seed as usize % damaged.len();
                damaged[at] = (seed >> 16) as u8;
            }
            let _ = read(&damaged);
        }
    }

    #[test]
    fn pages_that_contain_themselves_end() {
        let data = b"%PDF-1.4\n1 0 obj <</Type/Catalog/Pages 2 0 R>> endobj 2 0 obj <</Kids[2 0 R 1 0 R]>> endobj 3 0 obj 3 0 R endobj";
        assert_eq!(read(data).unwrap(), "");
    }

    #[test]
    fn old_encodings() {
        assert_eq!(ascii85(b"87cURD]i,\"Ebo80~>"), b"Hello World!");
        assert_eq!(glyph_name(b"uni0645").as_deref(), Some("م"));
        assert_eq!(glyph_name(b"g12"), None);
        assert!(FORMS.is_sorted_by_key(|(c, _)| *c));
    }
}
