//! Placeholders inside saved snippets.

use crate::os::Moment;

/// Does this body need the clipboard? Reading it is skipped otherwise.
pub fn wants_clipboard(body: &str) -> bool {
    body.contains("{{clipboard}}")
}

/// Replace `{{date}}`, `{{time}}` and `{{clipboard}}`. Inserted text is not
/// expanded again, and unknown placeholders are left as written.
pub fn expand(body: &str, now: &Moment, clipboard: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let known = rest.find("}}").and_then(|end| {
            let value = match rest[2..end].trim() {
                "date" => now.date(),
                "time" => now.time(),
                "clipboard" => clipboard.to_owned(),
                _ => return None,
            };
            Some((end + 2, value))
        });
        match known {
            Some((end, value)) => {
                out.push_str(&value);
                rest = &rest[end..];
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Moment = Moment { year: 2026, month: 3, day: 4, hour: 9, minute: 5, second: 7 };

    #[test]
    fn placeholders_are_filled_in() {
        assert_eq!(expand("{{date}} {{time}}: {{clipboard}}!", &NOW, "نص"), "2026-03-04 09:05: نص!");
        assert_eq!(expand("{{ date }}", &NOW, ""), "2026-03-04");
    }

    #[test]
    fn inserted_text_is_not_expanded_again() {
        assert_eq!(expand("{{clipboard}}", &NOW, "{{date}}"), "{{date}}");
    }

    #[test]
    fn everything_else_stays() {
        for text in ["", "{{", "{{name}}", "a {b} }}", "{{date", "{{{"] {
            assert_eq!(expand(text, &NOW, "x"), text);
        }
        assert_eq!(expand("{{{date}}}", &NOW, "x"), "{2026-03-04}");
    }
}
