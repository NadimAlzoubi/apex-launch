//! `pw`: random passwords from the Windows cryptographic generator.

use windows_sys::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};

use super::{Ask, Effect, Output, Row, Tone};

const LOWER: &str = "abcdefghijklmnopqrstuvwxyz";
const UPPER: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const DIGITS: &str = "0123456789";
/// Without quotes, backslash and space, which some forms and shells mangle.
const SYMBOLS: &str = "!#$%&()*+,-./:;<=>?@[]^_{|}~";
const DEFAULT: usize = 20;
const LENGTHS: std::ops::RangeInclusive<usize> = 4..=128;

fn random_byte() -> Option<u8> {
    let mut byte = 0;
    // SAFETY: writes one byte.
    let status =
        unsafe { BCryptGenRandom(std::ptr::null_mut(), &mut byte, 1, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    (status == 0).then_some(byte)
}

/// Every character is equally likely, and every group occurs at least once.
/// `None` only if Windows cannot supply random numbers.
fn generate(length: usize, groups: &[&str], mut random: impl FnMut() -> Option<u8>) -> Option<String> {
    let alphabet: Vec<char> = groups.concat().chars().collect();
    // Bytes above the last full multiple would favour the first characters.
    let limit = 256 / alphabet.len() * alphabet.len();
    loop {
        let mut password = String::with_capacity(length);
        while password.len() < length {
            let byte = usize::from(random()?);
            if byte < limit {
                password.push(alphabet[byte % alphabet.len()]);
            }
        }
        // Start over rather than patch: patching would make it less random.
        if length < groups.len() || groups.iter().all(|g| password.contains(|c| g.contains(c))) {
            return Some(password);
        }
    }
}

pub fn pw(ask: &Ask) -> Output {
    let length = if ask.query.is_empty() { Some(DEFAULT) } else { ask.query.parse().ok() };
    let Some(length) = length.filter(|l| LENGTHS.contains(l)) else {
        return Output::hint("pw 20", "The length, from 4 to 128");
    };
    let kinds: [(&str, &[&str]); 3] = [
        ("Letters, digits, symbols", &[LOWER, UPPER, DIGITS, SYMBOLS]),
        ("Letters and digits", &[LOWER, UPPER, DIGITS]),
        ("Digits only", &[DIGITS]),
    ];
    let rows: Option<Vec<Row>> = kinds
        .into_iter()
        .map(|(about, groups)| {
            let alphabet: usize = groups.iter().map(|g| g.len()).sum();
            let bits = length as f64 * (alphabet as f64).log2();
            let tone = if bits < 60.0 { Tone::Warning } else { Tone::Plain };
            let strength = if bits < 60.0 { ", weak" } else { "" };
            let password = generate(length, groups, random_byte)?;
            Some(
                Row::new(password.clone(), format!("{about} · {bits:.0} bits{strength}"))
                    .tone(tone)
                    .enter("Copy", Effect::CopySecret(password)),
            )
        })
        .collect();
    match rows {
        Some(rows) => Output::rows(rows).status("Copied passwords stay out of the clipboard history"),
        None => Output::problem("Windows could not supply random numbers", ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toolbox::run_once;
    use std::collections::HashSet;

    #[test]
    fn default_length_and_all_groups() {
        let mut seen = HashSet::new();
        for _ in 0..200 {
            let title = run_once(&mut pw, "", false).rows.remove(0).title;
            assert_eq!(title.len(), 20);
            for group in [LOWER, UPPER, DIGITS, SYMBOLS] {
                assert!(title.contains(|c| group.contains(c)), "{title}");
            }
            assert!(seen.insert(title), "repeated");
        }
    }

    #[test]
    fn lengths() {
        assert_eq!(run_once(&mut pw, "128", false).rows[0].title.len(), 128);
        for bad in ["3", "129", "-1", "long", "99999999999999999999"] {
            assert!(run_once(&mut pw, bad, false).hint, "{bad}");
        }
    }

    #[test]
    fn no_character_is_favoured() {
        // Every byte value once: each digit must then appear equally often.
        let mut bytes = 0..=255u8;
        let text = generate(250, &[DIGITS], || bytes.next()).unwrap();
        assert!(DIGITS.chars().all(|d| text.chars().filter(|c| *c == d).count() == 25));
        assert_eq!(generate(8, &[DIGITS], || None), None);
    }
}
