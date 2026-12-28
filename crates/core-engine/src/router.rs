//! Decides what a line of input means.

use crate::browse;
use crate::convert::Registry;
use crate::filters::{self, Filter};
use crate::math;
use crate::toolbox;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// Nothing typed: show recents.
    Home,
    /// `>` allowlisted actions.
    Actions(String),
    /// `cb:` clipboard history.
    Clipboard(String),
    /// `;` snippets.
    Snippets(String),
    /// `;name=body` saves a snippet.
    NewSnippet {
        name: String,
        body: String,
    },
    /// `=` explicit calculation; never searches files.
    Calculate(String),
    /// A support tool called by name, and the rest of the line.
    Tool {
        name: &'static str,
        query: String,
    },
    /// A typed path, expanded.
    Path(String),
    Search {
        text: String,
        filter: Filter,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    /// Shown large, and copied on Enter.
    pub value: String,
    pub detail: String,
}

pub fn route(input: &str) -> Route {
    let input = input.trim();
    if input.is_empty() {
        return Route::Home;
    }
    if let Some(rest) = input.strip_prefix('>') {
        return Route::Actions(rest.trim().into());
    }
    if let Some(rest) = input.strip_prefix('=') {
        return Route::Calculate(rest.trim().into());
    }
    if let Some(rest) = input.strip_prefix([';', '؛']) {
        if let Some((name, body)) = rest.split_once('=') {
            let (name, body) = (name.trim(), body.trim());
            if !name.is_empty() && !body.is_empty() {
                return Route::NewSnippet { name: name.into(), body: unescape(body) };
            }
        }
        return Route::Snippets(rest.trim_end_matches('=').trim().into());
    }
    if input.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("cb:")) {
        return Route::Clipboard(input[3..].trim().into());
    }
    if let Some((tool, query)) = toolbox::parse(input) {
        return Route::Tool { name: tool.name, query: query.into() };
    }
    if let Some(path) = browse::expand(input, |name| std::env::var(name).ok()) {
        return Route::Path(path);
    }
    let (filter, text) = filters::parse(input);
    Route::Search { text, filter }
}

/// Math or a conversion, when the input is one.
pub fn answer(route: &Route, input: &str, converters: &Registry) -> Option<Answer> {
    let (expression, value) = match route {
        Route::Calculate(expression) => (expression.as_str(), math::evaluate(expression).ok()),
        Route::Search { filter, .. } if filter.is_empty() => (input.trim(), math::evaluate_if_math(input)),
        _ => return None,
    };
    if let Some(value) = value {
        return Some(Answer { value: math::format_number(value), detail: expression.into() });
    }
    let (request, result) = converters.convert(expression)?;
    let mut detail = format!("{} {}", math::format_number(request.value), request.from);
    if let Some(note) = result.note {
        detail.push_str(" · ");
        detail.push_str(&note);
    }
    Some(Answer { value: format!("{} {}", math::format_number(result.value), result.unit), detail })
}

/// `\n` and `\t` let a one-line input create multi-line snippets.
fn unescape(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            Some(other) => out.extend(['\\', other]),
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::CurrencyRates;
    use crate::filters::Kind;

    fn ask(input: &str) -> Option<String> {
        answer(&route(input), input, &Registry::with_defaults(&CurrencyRates::default())).map(|a| a.value)
    }

    #[test]
    fn prefixes() {
        assert_eq!(route("  "), Route::Home);
        assert_eq!(route("> lock"), Route::Actions("lock".into()));
        assert_eq!(route("cb: token"), Route::Clipboard("token".into()));
        assert_eq!(route("; sig"), Route::Snippets("sig".into()));
        assert_eq!(route("d:"), Route::Path(r"d:\".into()));
        assert_eq!(route("=5"), Route::Calculate("5".into()));
        assert_eq!(
            route("pdf:invoice"),
            Route::Search {
                text: "invoice".into(),
                filter: Filter { kinds: vec![Kind::Pdf], extensions: vec![] }
            }
        );
    }

    #[test]
    fn tools_are_called_by_their_first_word() {
        let tool = |name, query: &str| Route::Tool { name, query: query.into() };
        assert_eq!(route("port 8080"), tool("port", "8080"));
        assert_eq!(route(" Shutdown  30m"), tool("shutdown", "30m"));
        assert_eq!(route("cancel"), tool("cancel", ""));
        assert_eq!(route("?"), tool("?", ""));
        // Other prefixes and longer words are not tools.
        assert_eq!(route("> sleep"), Route::Actions("sleep".into()));
        assert_eq!(route(";note"), Route::Snippets("note".into()));
        for search in ["portal", "ipconfig", "pdf:port", "the port 80", "noted"] {
            assert!(matches!(route(search), Route::Search { .. }), "{search}");
        }
    }

    #[test]
    fn non_ascii_input_does_not_split_a_character() {
        assert!(matches!(route("ملف"), Route::Search { .. }));
        assert!(matches!(route("é"), Route::Search { .. }));
    }

    #[test]
    fn new_snippet() {
        assert_eq!(
            route(r";sig = Regards,\nSam"),
            Route::NewSnippet { name: "sig".into(), body: "Regards,\nSam".into() }
        );
        assert_eq!(route(";sig="), Route::Snippets("sig".into()));
        assert_eq!(unescape(r"C:\\new \x"), r"C:\new \x");
    }

    #[test]
    fn answers() {
        assert_eq!(ask("2*(3+4)").as_deref(), Some("14"));
        assert_eq!(ask("=5").as_deref(), Some("5"));
        assert_eq!(ask("10 km to m").as_deref(), Some("10000 m"));
        assert_eq!(ask("report"), None);
        assert_eq!(ask("> 2+2"), None);
        assert_eq!(ask("pdf:2+2"), None);
    }
}
