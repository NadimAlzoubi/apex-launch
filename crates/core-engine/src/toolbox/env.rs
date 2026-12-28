//! `env` and `pathcheck`.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use super::{Ask, Effect, Output, Row, Tone};
use crate::os::{self, Hive, Key, expand_variables};

const USER: &str = "Environment";
const MACHINE: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment";

/// As stored now; this process may still have older values.
fn stored(hive: Hive, key: &str) -> Vec<(String, String)> {
    let values = Key::open(hive, key).map(|k| k.values()).unwrap_or_default();
    values.into_iter().filter_map(|v| Some((v.name.clone(), v.text()?))).collect()
}

fn current(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

fn editor() -> Effect {
    Effect::Program {
        file: os::system_program("rundll32.exe"),
        arguments: "sysdm.cpl,EditEnvironmentVariables".into(),
        admin: false,
    }
}

pub fn env(ask: &Ask) -> Output {
    // Lowercase name -> name, value, who sets it.
    let mut all: BTreeMap<String, (String, String, &str)> = BTreeMap::new();
    for (name, value) in std::env::vars().filter(|(n, _)| !n.starts_with('=')) {
        all.insert(name.to_lowercase(), (name, value, "session"));
    }
    for (scope, hive, key) in [("system", Hive::Machine, MACHINE), ("user", Hive::User, USER)] {
        for (name, value) in stored(hive, key) {
            // PATH is the only one that both scopes add to.
            if name.eq_ignore_ascii_case("path") {
                continue;
            }
            all.insert(name.to_lowercase(), (name, expand_variables(&value, current), scope));
        }
    }
    let wanted = ask.query.trim_matches('%').to_lowercase();
    let mut found: Vec<_> = all
        .into_iter()
        .filter(|(key, (_, value, _))| key.contains(&wanted) || value.to_lowercase().contains(&wanted))
        .collect();
    found.sort_by_key(|(key, _)| (*key != wanted, !key.starts_with(&wanted), !key.contains(&wanted)));
    let mut rows: Vec<Row> = found
        .into_iter()
        .map(|(_, (name, value, scope))| {
            let row = Row::new(name.clone(), format!("{scope} · {value}"))
                .copy(value.clone())
                .more("Copy name", Effect::Copy(name.clone()));
            let row = if Path::new(&value).is_absolute() && Path::new(&value).exists() {
                row.more("Open", Effect::Open(value))
            } else {
                row
            };
            if name.eq_ignore_ascii_case("path") {
                row.more("Check its entries", Effect::Input("pathcheck".into()))
            } else {
                row
            }
        })
        .collect();
    if rows.is_empty() {
        return Output::one(Row::new(format!("No variable matches “{}”", ask.query), ""));
    }
    let count = rows.len();
    rows.push(Row::new("Edit environment variables", "Windows dialog").enter("Open", editor()));
    Output::rows(rows).status(format!("{count} variables"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Verdict {
    Fine,
    Missing,
    /// Where the same folder comes earlier.
    Duplicate(usize),
    Relative,
}

struct Part {
    scope: &'static str,
    text: String,
    expanded: String,
    verdict: Verdict,
}

/// Judge the entries of PATH in the order Windows searches them.
fn check(
    parts: &[(&'static str, String)],
    variable: impl Fn(&str) -> Option<String>,
    exists: impl Fn(&str) -> bool,
) -> Vec<Part> {
    let mut first: HashMap<String, usize> = HashMap::new();
    let mut found = Vec::new();
    for (scope, path) in parts {
        for text in path.split(';').map(str::trim).filter(|t| !t.is_empty()) {
            let expanded = expand_variables(text.trim_matches('"'), &variable);
            let key = expanded.trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase();
            let position = found.len();
            let verdict = if let Some(at) = first.get(&key) {
                Verdict::Duplicate(*at)
            } else if !Path::new(&expanded).is_absolute() {
                Verdict::Relative
            } else if !exists(&expanded) {
                Verdict::Missing
            } else {
                Verdict::Fine
            };
            first.entry(key).or_insert(position);
            found.push(Part { scope, text: text.into(), expanded, verdict });
        }
    }
    found
}

pub fn path_check(ask: &Ask) -> Output {
    let mut parts = Vec::new();
    for (scope, hive, key) in [("system", Hive::Machine, MACHINE), ("user", Hive::User, USER)] {
        let path = stored(hive, key).into_iter().find(|(name, _)| name.eq_ignore_ascii_case("path"));
        parts.extend(path.map(|(_, value)| (scope, value)));
    }
    let found = check(&parts, current, |p| Path::new(p).is_dir());
    let problems = found.iter().filter(|p| p.verdict != Verdict::Fine).count();
    let length: usize = parts.iter().map(|(_, p)| p.len()).sum();
    let mut rows: Vec<(bool, Row)> = found
        .iter()
        .enumerate()
        .map(|(at, part)| {
            let (note, tone) = match &part.verdict {
                Verdict::Fine => ("ok".into(), Tone::Good),
                Verdict::Missing => ("folder does not exist".into(), Tone::Warning),
                Verdict::Duplicate(first) => (format!("duplicate of number {}", first + 1), Tone::Warning),
                Verdict::Relative => ("not a full path".into(), Tone::Warning),
            };
            let row = Row::new(part.text.clone(), format!("{} · {} · {note}", at + 1, part.scope))
                .tone(tone)
                .copy(part.text.clone());
            let row = if part.verdict == Verdict::Fine {
                row.more("Open folder", Effect::Open(part.expanded.clone()))
            } else {
                row
            };
            (part.verdict == Verdict::Fine, row.more("Edit environment variables", editor()))
        })
        .collect();
    rows.sort_by_key(|(fine, _)| *fine);
    let title = match problems {
        0 => format!("PATH is fine: {} entries", found.len()),
        1 => "1 entry needs attention".into(),
        n => format!("{n} entries need attention"),
    };
    let summary = Row::new(title, format!("{} entries, {length} characters", found.len()))
        .tone(if problems == 0 { Tone::Good } else { Tone::Warning })
        .enter("Edit", editor());
    let wanted = ask.query.to_lowercase();
    let mut all = vec![summary];
    all.extend(
        rows.into_iter()
            .map(|(_, r)| r)
            .filter(|r| format!("{} {}", r.title, r.detail).to_lowercase().contains(&wanted)),
    );
    Output::rows(all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toolbox::run_once;

    #[test]
    fn path_problems_are_found() {
        let parts = [
            ("system", r#"C:\Windows;C:\Gone;"C:\Program Files\x";%ROOT%\bin;"#.to_owned()),
            ("user", r"c:/windows\;C:\Win\bin;tools;C:\Gone".to_owned()),
        ];
        let variable = |name: &str| (name == "ROOT").then(|| r"C:\Win".to_owned());
        let verdicts: Vec<Verdict> =
            check(&parts, variable, |p| p != r"C:\Gone").into_iter().map(|p| p.verdict).collect();
        use Verdict::{Duplicate, Fine, Missing, Relative};
        assert_eq!(verdicts, [Fine, Missing, Fine, Fine, Duplicate(0), Duplicate(3), Relative, Duplicate(1)]);
    }

    #[test]
    fn variables_are_listed_best_match_first() {
        let rows = run_once(&mut env, "%SystemRoot%", false).rows;
        assert!(rows[0].title.eq_ignore_ascii_case("SystemRoot"), "{}", rows[0].title);
        assert!(!run_once(&mut path_check, "", false).rows.is_empty());
    }
}
