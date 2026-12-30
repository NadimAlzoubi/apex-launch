//! `qr`: text as a QR code.

use qrcodegen::{QrCode, QrCodeEcc};

use super::{Ask, Effect, Output, Picture, Row, Tone};

/// White border the standard asks for, in modules.
const BORDER: i32 = 4;

pub(crate) fn encode(text: &str) -> Option<Picture> {
    let code = QrCode::encode_text(text, QrCodeEcc::Medium).ok()?;
    let range = -BORDER..code.size() + BORDER;
    let dark = range.clone().flat_map(|y| range.clone().map(move |x| (x, y)));
    Some(Picture { size: range.len(), dark: dark.map(|(x, y)| code.get_module(x, y)).collect() })
}

pub fn qr(ask: &Ask) -> Output {
    if ask.query.is_empty() {
        return Output::hint("qr https://example.com", "Any text, also Arabic");
    }
    let Some(picture) = encode(ask.query) else {
        return Output::one(
            Row::new("Too long for a QR code", "At most about 2300 letters").tone(Tone::Warning),
        );
    };
    let row = Row::new("Copy as picture", ask.query)
        .enter("Copy", Effect::CopyPicture(picture.clone()))
        .more("Copy the text", Effect::Copy(ask.query.into()));
    Output { picture: Some(picture), ..Output::one(row) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toolbox::run_once;

    #[test]
    fn a_code_has_its_border_and_corners() {
        let picture = encode("https://example.com").unwrap();
        assert_eq!(picture.dark.len(), picture.size * picture.size);
        let at = |x: usize, y: usize| picture.dark[y * picture.size + x];
        assert!(!at(3, 3) && at(4, 4) && at(picture.size - 5, 4) && at(4, picture.size - 5));
        assert!((0..picture.size).all(|i| !at(i, 0) && !at(0, i)));
    }

    #[test]
    fn long_text_is_refused_politely() {
        assert!(run_once(&mut qr, "مرحبا", false).picture.is_some());
        assert!(run_once(&mut qr, &"x".repeat(4000), false).picture.is_none());
        assert!(run_once(&mut qr, "", false).hint);
    }
}
