//! Smaller files: pictures with fewer pixels, everything else packed, and
//! nothing twice.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicUsize, Ordering};

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, GrayImage, ImageFormat, RgbImage};
use lopdf::{Document, Object, ObjectId, Stream};
use rayon::prelude::*;

use super::super::Watch;
use super::draw::View;
use crate::toolbox::img2pdf::jpeg;

/// Pixels per inch for a picture that fills the page, and JPEG quality.
const LEVELS: [(f32, u8); 3] = [(220.0, 82), (150.0, 68), (100.0, 45)];
/// Not worth touching.
const SMALLEST: usize = 6 * 1024;

pub fn shrink(document: &mut Document, level: usize, watch: &Watch) -> Result<(), String> {
    let (dpi, quality) = LEVELS[level.min(2)];
    // The largest page decides; a picture is hardly larger than its page.
    let longest =
        document.page_iter().map(|p| View::of(document, p).size()).fold(0.0f32, |m, (w, h)| m.max(w).max(h));
    let most = ((longest.clamp(200.0, 4000.0) / 72.0 * dpi) as u32).max(300);

    let mut masks = Vec::new();
    let mut pictures = Vec::new();
    for (id, object) in &document.objects {
        if let Object::Stream(stream) = object
            && stream.dict.get(b"Subtype").and_then(Object::as_name).is_ok_and(|n| n == b"Image")
        {
            pictures.push(*id);
            if let Ok(Object::Reference(mask)) = stream.dict.get(b"SMask") {
                masks.push(*mask);
            }
        }
    }
    let all = pictures.len();
    let done = AtomicUsize::new(0);
    let smaller: Vec<(ObjectId, Stream)> = pictures
        .into_par_iter()
        .filter_map(|id| {
            if (watch.cancelled)() {
                return None;
            }
            let stream = document.get_object(id).ok()?.as_stream().ok()?;
            let new = picture(document, stream, most, quality, masks.contains(&id));
            (watch.report)(done.fetch_add(1, Ordering::Relaxed) + 1, all);
            Some((id, new?))
        })
        .collect();
    if (watch.cancelled)() {
        return Err(super::super::CANCELLED.into());
    }
    for (id, stream) in smaller {
        document.objects.insert(id, Object::Stream(stream));
    }
    for object in document.objects.values_mut() {
        if let Object::Dictionary(dict) = object {
            // Small copies of pages, and private data of the program that made it.
            dict.remove(b"Thumb");
            dict.remove(b"PieceInfo");
        }
    }
    share_equals(document);
    document.prune_objects();
    document.compress();
    Ok(())
}

/// One picture with fewer pixels. `None` when it is better left alone.
fn picture(document: &Document, stream: &Stream, most: u32, quality: u8, is_mask: bool) -> Option<Stream> {
    let dict = &stream.dict;
    let number = |key: &[u8]| dict.get_deref(key, document).ok()?.as_i64().ok();
    let has = |key: &[u8]| dict.get_deref(key, document).is_ok_and(|v| !v.is_null());
    let is_stencil = dict.get_deref(b"ImageMask", document).and_then(Object::as_bool).unwrap_or(false);
    if stream.content.len() < SMALLEST || is_stencil || has(b"Decode") || has(b"Matte") {
        return None;
    }
    // A range of colors that is transparent would no longer match.
    if dict.get_deref(b"Mask", document).is_ok_and(|m| m.as_array().is_ok()) {
        return None;
    }
    let (width, height) = (u32::try_from(number(b"Width")?).ok()?, u32::try_from(number(b"Height")?).ok()?);
    let filters = stream.filters().unwrap_or_default();
    let is_jpeg = filters == [b"DCTDecode"];
    let picture = if is_jpeg {
        let components = jpeg(&stream.content)?.components;
        let decoded = image::load_from_memory_with_format(&stream.content, ImageFormat::Jpeg).ok()?;
        match components {
            1 => DynamicImage::ImageLuma8(decoded.into_luma8()),
            3 => DynamicImage::ImageRgb8(decoded.into_rgb8()),
            _ => return None,
        }
    } else {
        if number(b"BitsPerComponent") != Some(8)
            || !filters.iter().all(|f| matches!(*f, b"FlateDecode" | b"LZWDecode"))
        {
            return None;
        }
        let raw =
            if filters.is_empty() { stream.content.clone() } else { stream.decompressed_content().ok()? };
        let expected = |parts: usize| width as usize * height as usize * parts;
        match components(document, dict.get_deref(b"ColorSpace", document).ok()?)? {
            1 if raw.len() >= expected(1) => GrayImage::from_raw(width, height, raw)?.into(),
            3 if raw.len() >= expected(3) => RgbImage::from_raw(width, height, raw)?.into(),
            _ => return None,
        }
    };
    let is_large = picture.width().max(picture.height()) > most;
    if is_mask && !is_large {
        return None;
    }
    let picture = if is_large { picture.resize(most, most, FilterType::Triangle) } else { picture };
    let mut new = stream.clone();
    new.dict.remove(b"DecodeParms");
    new.dict.set("Width", picture.width());
    new.dict.set("Height", picture.height());
    new.dict.set("BitsPerComponent", 8);
    if is_mask {
        // Edges stay sharp.
        new.dict.remove(b"Filter");
        new.set_content(picture.into_luma8().into_raw());
        let _ = new.compress();
    } else {
        let mut data = Vec::new();
        JpegEncoder::new_with_quality(&mut data, quality).encode_image(&picture).ok()?;
        new.dict.set("Filter", "DCTDecode");
        new.set_content(data);
        new.allows_compression = false;
    }
    // Drawings with flat colors are packed better without loss, and saving
    // again costs quality, so the gain has to be worth it.
    let limit =
        if is_jpeg || is_mask { stream.content.len() * 9 / 10 } else { stream.content.len() * 7 / 10 };
    (new.content.len() < limit).then_some(new)
}

/// How many values a pixel has, for the plain color spaces.
fn components(document: &Document, space: &Object) -> Option<u8> {
    let of_name = |name: &[u8]| match name {
        b"DeviceGray" | b"CalGray" | b"G" => Some(1),
        b"DeviceRGB" | b"CalRGB" | b"RGB" => Some(3),
        _ => None,
    };
    match space {
        Object::Name(name) => of_name(name),
        Object::Array(parts) => match parts.first()?.as_name().ok()? {
            b"ICCBased" => {
                let profile = document.dereference(parts.get(1)?).ok()?.1.as_stream().ok()?;
                match profile.dict.get_deref(b"N", document).ok()?.as_i64().ok()? {
                    n @ (1 | 3) => Some(n as u8),
                    _ => None,
                }
            }
            name => of_name(name),
        },
        _ => None,
    }
}

/// Merged files often hold the same font or logo many times.
fn share_equals(document: &mut Document) {
    let mut seen: HashMap<u64, Vec<ObjectId>> = HashMap::new();
    let mut instead: HashMap<ObjectId, ObjectId> = HashMap::new();
    for (id, object) in &document.objects {
        let Object::Stream(stream) = object else { continue };
        let mut hasher = DefaultHasher::new();
        stream.content.hash(&mut hasher);
        let same = seen.entry(hasher.finish()).or_default();
        let twin = same.iter().find(|other| {
            document
                .get_object(**other)
                .and_then(Object::as_stream)
                .is_ok_and(|o| o.content == stream.content && o.dict == stream.dict)
        });
        match twin {
            Some(twin) => {
                instead.insert(*id, *twin);
            }
            None => same.push(*id),
        }
    }
    if !instead.is_empty() {
        document.traverse_objects(|object| {
            if let Object::Reference(id) = object
                && let Some(twin) = instead.get(id)
            {
                *id = *twin;
            }
        });
    }
}
