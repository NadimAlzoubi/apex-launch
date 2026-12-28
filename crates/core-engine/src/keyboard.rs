//! Text typed with the wrong keyboard layout active: `ؤةي` is `cmd`.

/// The same keys on a US and an Arabic (101) keyboard. `b` types two letters.
const LATIN: &str = "qwertyuiop[]asdfghjkl;'zxcvnm,./`";
const ARABIC: &str = "ضصثقفغعهخحجدشسيبلاتنمكطئءؤرىةوزظذ";

fn is_arabic(c: char) -> bool {
    ('\u{0621}'..='\u{064A}').contains(&c)
}

fn translate(text: &str, from: &str, to: &str) -> String {
    text.chars()
        .map(|c| from.chars().position(|f| f == c).and_then(|i| to.chars().nth(i)).unwrap_or(c))
        .collect()
}

/// What the same key presses give in the other layout, likeliest first.
/// Nothing for text without letters or with letters of both kinds.
pub fn other_layout(text: &str) -> Vec<String> {
    let arabic = text.chars().any(is_arabic);
    let latin = text.chars().any(|c| c.is_ascii_alphabetic());
    match (arabic, latin) {
        (true, false) => {
            let mut readings = vec![translate(&text.replace("لا", "b"), ARABIC, LATIN)];
            if text.contains("لا") {
                readings.push(translate(text, ARABIC, LATIN));
            }
            readings
        }
        (false, true) => {
            vec![translate(&text.to_lowercase(), LATIN, ARABIC).replace('b', "لا")]
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_directions() {
        assert_eq!(LATIN.chars().count(), ARABIC.chars().count());
        assert_eq!(other_layout("ؤةي"), ["cmd"]);
        assert_eq!(other_layout("ىخفثحشي"), ["notepad"]);
        assert_eq!(other_layout("lgt"), ["ملف"]);
        assert_eq!(other_layout("Fvkhl["), ["برنامج"]);
    }

    #[test]
    fn lam_alef_is_one_key_or_two() {
        assert_eq!(other_layout("لاشؤن"), ["back", "ghack"]);
        assert_eq!(other_layout("fb"), ["بلا"]);
    }

    #[test]
    fn mixed_or_letterless_text_is_left_alone() {
        assert!(other_layout("2026").is_empty());
        assert!(other_layout("ملف pdf").is_empty());
    }
}
