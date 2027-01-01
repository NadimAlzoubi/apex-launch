//! The Arabic interface. The program is written in English throughout, and what
//! is shown goes through [`tr`] just before drawing. File names, clips and other
//! things that belong to the user must not: they could look like a message.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

use core_engine::config::Language;

use crate::text::is_rtl_char;

static IS_ARABIC: AtomicBool = AtomicBool::new(false);
static ARABIC: LazyLock<Dictionary> = LazyLock::new(|| Dictionary::new(include_str!("../assets/ar.txt")));

/// Makes a line that begins with a Latin word or a number run right-to-left.
const RTL_MARK: char = '\u{200F}';
const LTR_MARK: char = '\u{200E}';
const BETWEEN: &str = " · ";

pub fn set_language(language: Language) {
    let arabic = match language {
        Language::System => crate::win::speaks_arabic(),
        Language::En => false,
        Language::Ar => true,
    };
    IS_ARABIC.store(arabic, Ordering::Relaxed);
}

/// Arabic is also laid out from right to left.
pub fn is_arabic() -> bool {
    IS_ARABIC.load(Ordering::Relaxed)
}

/// A message in the language of the interface; as it is when it is unknown.
pub fn tr(text: &str) -> Cow<'_, str> {
    if !is_arabic() {
        return Cow::Borrowed(text);
    }
    match ARABIC.translate(text, 0) {
        Some(translated) => Cow::Owned(translated),
        None => Cow::Borrowed(text),
    }
}

struct Template {
    /// The English text around the gaps.
    parts: Vec<&'static str>,
    arabic: &'static str,
}

struct Dictionary {
    exact: HashMap<&'static str, &'static str>,
    templates: Vec<Template>,
}

impl Dictionary {
    fn new(text: &'static str) -> Self {
        let (mut exact, mut templates) = (HashMap::new(), Vec::new());
        for line in text.lines().filter(|l| !l.starts_with('#')) {
            let Some((english, arabic)) = line.split_once(" => ") else { continue };
            if english.contains("{}") {
                templates.push(Template { parts: english.split("{}").collect(), arabic });
            } else {
                exact.insert(english, arabic);
            }
        }
        // The most specific one first.
        templates.sort_by_key(|t| std::cmp::Reverse(t.parts.iter().map(|p| p.len()).sum::<usize>()));
        Self { exact, templates }
    }

    fn translate(&self, text: &str, depth: u8) -> Option<String> {
        if let Some(arabic) = self.exact.get(text) {
            return Some(right_to_left((*arabic).to_owned()));
        }
        if depth > 3 || !text.bytes().any(|b| b.is_ascii_alphabetic()) {
            return None;
        }
        // Several messages in one line are translated one by one.
        if text.contains(BETWEEN) {
            let parts: Vec<_> = text.split(BETWEEN).map(|p| (p, self.translate(p, depth + 1))).collect();
            if parts.iter().all(|(_, t)| t.is_none()) {
                return None;
            }
            // After a path, a number would be drawn as a part of it.
            let close = |p: String| if p.ends_with(LTR_MARK) { format!("{p}{RTL_MARK}") } else { p };
            let last = parts.len() - 1;
            let parts = parts.into_iter().map(|(p, t)| t.unwrap_or_else(|| isolated(p))).enumerate();
            let parts: Vec<String> = parts.map(|(at, p)| if at < last { close(p) } else { p }).collect();
            return Some(right_to_left(parts.join(BETWEEN)));
        }
        self.templates.iter().find_map(|template| {
            let values = captures(&template.parts, text)?;
            // What is quoted was typed by the user.
            let values = values.into_iter().zip(&template.parts).map(|(value, before)| {
                let known = if before.ends_with('“') { None } else { self.translate(value, depth + 1) };
                known.unwrap_or_else(|| isolated(value))
            });
            Some(right_to_left(fill(template.arabic, &values.collect::<Vec<_>>())))
        })
    }
}

/// What stands in the gaps, if the text has this form.
fn captures<'t>(parts: &[&str], text: &'t str) -> Option<Vec<&'t str>> {
    let mut rest = text.strip_prefix(*parts.first()?)?;
    let mut values = Vec::new();
    for (index, part) in parts.iter().enumerate().skip(1) {
        let is_last = index + 1 == parts.len();
        let at = if is_last { rest.strip_suffix(part)?.len() } else { rest.find(part)? };
        if at == 0 {
            return None;
        }
        values.push(&rest[..at]);
        rest = &rest[at + part.len()..];
    }
    Some(values)
}

/// `{}` in order, or `{1}`, `{2}` where Arabic wants another one.
fn fill(arabic: &str, values: &[String]) -> String {
    let mut out = String::new();
    let mut parts = arabic.split("{}");
    out.push_str(parts.next().unwrap_or_default());
    for (index, part) in parts.enumerate() {
        out.push_str(values.get(index).map_or("", String::as_str));
        out.push_str(part);
    }
    for (index, value) in values.iter().enumerate() {
        out = out.replace(&format!("{{{}}}", index + 1), value);
    }
    out
}

/// Paths keep their backslashes, and "196 GB" its number, on the left.
fn isolated(value: &str) -> String {
    let is_plain = value.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | ','));
    let is_ltr = !value.chars().any(is_rtl_char);
    if is_ltr && !is_plain { format!("{LTR_MARK}{value}{LTR_MARK}") } else { value.into() }
}

fn right_to_left(text: String) -> String {
    let first = text.chars().find(|c| c.is_alphabetic() || matches!(*c, RTL_MARK | LTR_MARK));
    if first.is_none_or(|c| is_rtl_char(c) || c == RTL_MARK) { text } else { format!("{RTL_MARK}{text}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arabic(text: &str) -> Option<String> {
        ARABIC.translate(text, 0)
    }

    #[test]
    fn messages_with_gaps() {
        assert_eq!(arabic("Pin").as_deref(), Some("تثبيت"));
        assert_eq!(arabic("Port 80 is free").as_deref(), Some("المنفذ 80 غير مستخدم"));
        assert_eq!(arabic("Sleep in 2 hours 5 minutes?").as_deref(), Some("السكون بعد 2 ساعة و5 دقيقة؟"));
        assert_eq!(arabic("copy · D:\\x").as_deref(), Some("نسخة · \u{200E}D:\\x\u{200E}"));
        assert_eq!(
            arabic("D:\\x · 1,234 items").as_deref(),
            Some("\u{200E}D:\\x\u{200E}\u{200F} · 1,234 عنصر").map(|t| format!("\u{200F}{t}")).as_deref()
        );
        assert_eq!(arabic("invoice.pdf"), None);
        assert_eq!(arabic("1,234 · 5"), None);
        assert_eq!(arabic("1,234 items, live").as_deref(), Some("1,234 عنصر، تحديث فوري"));
        assert_eq!(arabic("Open \\\\nas\\x").as_deref(), Some("فتح \u{200E}\\\\nas\\x\u{200E}"));
        let free = arabic("C: 7 GB free of 196 GB").unwrap().replace([RTL_MARK, LTR_MARK], "");
        assert_eq!(free, "C: المتاح 7 GB من 196 GB");
        // A Latin beginning does not turn the line around.
        let ended = arabic("notepad.exe is no longer running").unwrap();
        assert!(ended.starts_with(|c| is_rtl_char(c) || c == RTL_MARK), "{ended}");
    }

    #[test]
    fn the_dictionary_is_well_formed() {
        let mut seen = std::collections::HashSet::new();
        for line in include_str!("../assets/ar.txt").lines().filter(|l| !l.starts_with('#') && !l.is_empty())
        {
            let (english, arabic) = line.split_once(" => ").unwrap_or_else(|| panic!("{line}"));
            assert!(seen.insert(english), "twice: {english}");
            assert!(arabic.chars().any(is_rtl_char), "{line}");
            let gaps = english.matches("{}").count();
            assert!(arabic.matches("{}").count() <= gaps, "{line}");
        }
    }

    /// Titles, options, choices and hints of the page for work on files.
    fn desk_texts() -> Vec<&'static str> {
        use core_engine::desk::{Control, Form, Job};
        let mut jobs = vec![Job::Rename];
        #[cfg(feature = "tool-pdf")]
        for op in core_engine::desk::pdf::Op::ALL {
            jobs.push(Job::Pdf(op));
        }
        let mut texts = Vec::new();
        for job in jobs {
            texts.extend([job.title(), job.verb()]);
            #[cfg(feature = "tool-pdf")]
            if let Job::Pdf(op) = job {
                texts.push(op.info().about);
            }
            for field in Form::new(job).fields {
                texts.push(field.label);
                match field.control {
                    Control::Choice(names, _) => texts.extend(names),
                    Control::Text(_, hint) => texts.push(hint),
                    _ => {}
                }
            }
        }
        texts.retain(|t| t.chars().any(|c| c.is_ascii_lowercase()) && !t.starts_with('{'));
        texts
    }

    /// Whatever the program always offers has to be there.
    #[test]
    fn nothing_fixed_is_missing() {
        let mut texts: Vec<&str> = crate::search::Scope::ALL.iter().map(|s| s.label()).collect();
        for info in core_engine::actions::ACTIONS {
            texts.extend([info.title, info.detail]);
            texts.extend(info.confirm);
        }
        texts.extend(core_engine::toolbox::SPECS.iter().map(|s| s.about));
        texts.extend(desk_texts());
        let missing: Vec<_> = texts.into_iter().filter(|t| arabic(t).is_none()).collect();
        assert!(missing.is_empty(), "{missing:#?}");
        // The prefixes explain themselves with other examples, not other words.
        for (_, about) in core_engine::toolbox::help_texts() {
            assert!(arabic(about).is_some(), "{about}");
        }
    }
}
