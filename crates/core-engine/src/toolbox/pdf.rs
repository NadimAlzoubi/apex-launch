//! `img2pdf`: one A4 page per image, without any external program.

use std::path::{Path, PathBuf};

use miniz_oxide::deflate::compress_to_vec_zlib;
use pdf_writer::{Content, Filter, Finish, Name, Pdf, Rect, Ref};

use super::task::Outcome;
use super::{Ask, Done, Effect, Failure, Output, Row, Task, Tone};
use crate::browse;

const TYPES: [&str; 4] = ["jpg", "jpeg", "png", "bmp"];
/// A4 in points, and about 1 cm of margin, which printers cannot reach.
const A4: (f32, f32) = (595.28, 841.89);
const MARGIN: f32 = 28.0;

fn is_image(path: &Path) -> bool {
    path.extension().is_some_and(|e| TYPES.iter().any(|t| e.eq_ignore_ascii_case(t)))
}

/// Compares numbers inside names by value: `scan2` before `scan10`.
fn natural(name: &str) -> Vec<(u64, String)> {
    let mut key = Vec::new();
    let mut rest = name;
    while !rest.is_empty() {
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let (number, tail) = rest.split_at(digits);
        let end = tail.find(|c: char| c.is_ascii_digit()).unwrap_or(tail.len());
        key.push((number.parse().unwrap_or(0), tail[..end].to_lowercase()));
        rest = &tail[end..];
    }
    key
}

/// Paths separated by spaces, in quotes when they contain some.
fn split_paths(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let (mut part, mut quoted) = (String::new(), false);
    for c in text.chars() {
        match c {
            '"' => quoted = !quoted,
            ' ' | ';' if !quoted => found.push(std::mem::take(&mut part)),
            _ => part.push(c),
        }
    }
    found.push(part);
    found.retain(|p| !p.is_empty());
    found
}

struct Jpeg {
    width: u16,
    height: u16,
    components: u8,
    /// EXIF orientation, 1 to 8.
    orientation: u8,
    /// Adobe programs store CMYK inverted.
    inverted: bool,
}

/// Read the headers only; the image data goes into the PDF as it is.
fn jpeg(data: &[u8]) -> Option<Jpeg> {
    if data.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    let (mut at, mut orientation, mut inverted) = (2, 1, false);
    loop {
        while *data.get(at)? == 0xFF && *data.get(at + 1)? == 0xFF {
            at += 1;
        }
        let &[0xFF, marker, high, low] = data.get(at..at + 4)? else { return None };
        let length = usize::from(u16::from_be_bytes([high, low]));
        let segment = data.get(at + 4..at + 2 + length)?;
        match marker {
            // Start of frame: baseline, extended or progressive, Huffman coded.
            0xC0..=0xC2 => {
                let &[8, h1, h2, w1, w2, components, ..] = segment else { return None };
                let (width, height) = (u16::from_be_bytes([w1, w2]), u16::from_be_bytes([h1, h2]));
                let valid = width > 0 && height > 0 && matches!(components, 1 | 3 | 4);
                return valid.then_some(Jpeg { width, height, components, orientation, inverted });
            }
            0xE1 => orientation = exif_orientation(segment).unwrap_or(orientation),
            0xEE => inverted |= segment.starts_with(b"Adobe"),
            0xD9 | 0xDA => return None,
            _ => {}
        }
        at += 2 + length;
    }
}

fn exif_orientation(segment: &[u8]) -> Option<u8> {
    let tiff = segment.strip_prefix(b"Exif\0\0")?;
    let big = tiff.starts_with(b"MM");
    let short = |at: usize| {
        let bytes = [*tiff.get(at)?, *tiff.get(at + 1)?];
        Some(if big { u16::from_be_bytes(bytes) } else { u16::from_le_bytes(bytes) })
    };
    let (a, b) = (short(4)?, short(6)?);
    let directory =
        if big { usize::from(a) << 16 | usize::from(b) } else { usize::from(b) << 16 | usize::from(a) };
    (0..usize::from(short(directory)?))
        .map(|i| directory + 2 + i * 12)
        .find(|&entry| short(entry) == Some(0x0112))
        .and_then(|entry| short(entry + 8))
        .and_then(|o| u8::try_from(o).ok().filter(|o| (1..=8).contains(o)))
}

struct Page {
    width: u32,
    height: u32,
    orientation: u8,
    filter: Filter,
    components: u8,
    inverted: bool,
    data: Vec<u8>,
}

fn load(path: &Path) -> Option<Page> {
    let data = std::fs::read(path).ok()?;
    if let Some(info) = jpeg(&data) {
        return Some(Page {
            width: info.width.into(),
            height: info.height.into(),
            orientation: info.orientation,
            filter: Filter::DctDecode,
            components: info.components,
            inverted: info.inverted && info.components == 4,
            data,
        });
    }
    let picture = image::load_from_memory(&data).ok()?;
    let gray = !picture.color().has_color();
    // Transparent areas become white, like the paper.
    let pixels = picture.to_rgba8();
    let over_white = |value: u8, alpha: u8| {
        let alpha = u32::from(alpha);
        ((u32::from(value) * alpha + 255 * (255 - alpha) + 127) / 255) as u8
    };
    let raw: Vec<u8> = pixels
        .pixels()
        .flat_map(|p| {
            let [r, g, b, a] = p.0;
            [r, g, b].into_iter().take(if gray { 1 } else { 3 }).map(move |v| over_white(v, a))
        })
        .collect();
    Some(Page {
        width: pixels.width(),
        height: pixels.height(),
        orientation: 1,
        filter: Filter::FlateDecode,
        components: if gray { 1 } else { 3 },
        inverted: false,
        data: compress_to_vec_zlib(&raw, 6),
    })
}

/// The matrix that puts the unit square, upright, at `x`, `y` with the given
/// size on the page.
fn placement(orientation: u8, x: f32, y: f32, w: f32, h: f32) -> [f32; 6] {
    match orientation {
        2 => [-w, 0.0, 0.0, h, x + w, y],
        3 => [-w, 0.0, 0.0, -h, x + w, y + h],
        4 => [w, 0.0, 0.0, -h, x, y + h],
        5 => [0.0, -h, -w, 0.0, x + w, y + h],
        6 => [0.0, -h, w, 0.0, x, y + h],
        7 => [0.0, h, w, 0.0, x, y],
        8 => [0.0, h, -w, 0.0, x + w, y],
        _ => [w, 0.0, 0.0, h, x, y],
    }
}

/// The PDF and the images that could not be read.
fn build(images: &[PathBuf]) -> (Vec<u8>, Vec<PathBuf>) {
    let mut pdf = Pdf::new();
    let mut next = 1;
    let mut id = || {
        next += 1;
        Ref::new(next - 1)
    };
    let (catalog, tree) = (id(), id());
    pdf.catalog(catalog).pages(tree);
    let (mut pages, mut failed) = (Vec::new(), Vec::new());
    for path in images {
        let Some(image) = load(path) else {
            failed.push(path.clone());
            continue;
        };
        let turned = image.orientation >= 5;
        let (width, height) = if turned { (image.height, image.width) } else { (image.width, image.height) };
        let (width, height) = (width as f32, height as f32);
        let (paper_w, paper_h) = if width > height { (A4.1, A4.0) } else { A4 };
        let scale = ((paper_w - 2.0 * MARGIN) / width).min((paper_h - 2.0 * MARGIN) / height);
        let (w, h) = (width * scale, height * scale);

        let (page_id, image_id, content_id) = (id(), id(), id());
        let mut page = pdf.page(page_id);
        page.parent(tree).media_box(Rect::new(0.0, 0.0, paper_w, paper_h)).contents(content_id);
        page.resources().x_objects().pair(Name(b"Im"), image_id);
        page.finish();
        let mut object = pdf.image_xobject(image_id, &image.data);
        object.filter(image.filter);
        object.width(image.width as i32).height(image.height as i32).bits_per_component(8);
        match image.components {
            1 => object.color_space().device_gray(),
            4 => object.color_space().device_cmyk(),
            _ => object.color_space().device_rgb(),
        }
        if image.inverted {
            object.decode([1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0]);
        }
        object.finish();
        let mut content = Content::new();
        let matrix = placement(image.orientation, (paper_w - w) / 2.0, (paper_h - h) / 2.0, w, h);
        content.save_state().transform(matrix).x_object(Name(b"Im")).restore_state();
        pdf.stream(content_id, &content.finish());
        pages.push(page_id);
    }
    pdf.pages(tree).count(pages.len() as i32).kids(pages);
    (pdf.finish(), failed)
}

/// A name that does not exist yet: `Scans.pdf`, `Scans (2).pdf`, …
fn free_name(folder: &Path, stem: &str) -> PathBuf {
    let numbered = (2..).map(|n| folder.join(format!("{stem} ({n}).pdf")));
    std::iter::once(folder.join(format!("{stem}.pdf")))
        .chain(numbered)
        .find(|p| !p.exists())
        .expect("endless")
}

pub fn create(images: &[PathBuf], output: &Path) -> Outcome {
    let (data, failed) = build(images);
    if failed.len() == images.len() {
        return Err(Failure::new("None of the images could be read"));
    }
    // Never replaces a file, even one that appeared just now.
    let write = || -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(output)?;
        std::io::Write::write_all(&mut file, &data)
    };
    write().map_err(|e| Failure::io("The PDF was not saved", &e))?;
    let name = output.file_name().unwrap_or_default().to_string_lossy();
    let pages = images.len() - failed.len();
    let mut message = format!("Saved {name}, {pages} pages");
    if let Some(first) = failed.first() {
        let first = first.file_name().unwrap_or_default().to_string_lossy();
        message.push_str(&format!(". {} could not be read, first: {first}", failed.len()));
    }
    Ok(Done { message, then: Some(Effect::Reveal(output.to_string_lossy().into_owned())) })
}

pub fn img2pdf(ask: &Ask) -> Output {
    let variable = |name: &str| std::env::var(name).ok();
    // A folder may contain spaces and be typed without quotes.
    let paths = match ask.path().filter(|p| p.exists()) {
        Some(path) => vec![path],
        None => split_paths(ask.query)
            .iter()
            .filter_map(|p| browse::expand(p, variable))
            .map(PathBuf::from)
            .filter(|p| p.exists())
            .collect(),
    };
    let Some(first) = paths.first() else {
        return Output::hint(r"img2pdf D:\Scans", r#"A folder, or files: "D:\a 1.jpg" D:\b.png"#);
    };
    let (folder, stem) = if first.is_dir() {
        (
            first.clone(),
            first.file_name().map_or_else(|| "Images".into(), |n| n.to_string_lossy().into_owned()),
        )
    } else {
        let folder = first.parent().unwrap_or(first).to_path_buf();
        (folder, first.file_stem().unwrap_or_default().to_string_lossy().into_owned())
    };
    let mut images = Vec::new();
    for path in paths {
        if path.is_dir() {
            let mut inside: Vec<PathBuf> = std::fs::read_dir(&path)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_file() && is_image(p))
                .collect();
            inside.sort_by_cached_key(|p| natural(&p.file_name().unwrap_or_default().to_string_lossy()));
            images.extend(inside);
        } else if is_image(&path) {
            images.push(path);
        }
    }
    if images.is_empty() {
        return Output::one(
            Row::new("No images found", "JPG, PNG and BMP are supported").tone(Tone::Warning),
        );
    }
    let output = free_name(&folder, &stem);
    let count = images.len();
    let name = output.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut rows = vec![
        Row::new(format!("Create {name} from {count} images"), folder.to_string_lossy())
            .enter("Create", Effect::Do(Task::MakePdf { images: images.clone(), output })),
    ];
    rows.extend(images.iter().take(100).enumerate().map(|(i, path)| {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        Row::new(name, format!("page {}", i + 1))
            .enter("Open", Effect::Open(path.to_string_lossy().into_owned()))
    }));
    Output::rows(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toolbox::run_once;

    /// Only the headers of a JPEG, with an EXIF orientation.
    fn jpeg_header(orientation: u8, components: u8) -> Vec<u8> {
        let mut exif = b"Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".to_vec();
        exif.extend([orientation, 0, 0, 0, 0, 0, 0]);
        let mut data = vec![0xFF, 0xD8, 0xFF, 0xE1, 0, exif.len() as u8 + 2];
        data.extend(exif);
        data.extend([0xFF, 0xFF, 0xC2, 0, 8 + 3 * components, 8, 0, 20, 0, 30, components]);
        data.extend(std::iter::repeat_n(0, 3 * usize::from(components)));
        data
    }

    #[test]
    fn jpeg_headers() {
        let info = jpeg(&jpeg_header(6, 3)).unwrap();
        assert_eq!((info.width, info.height, info.components, info.orientation), (30, 20, 3, 6));
        for bad in
            [&b""[..], b"\xFF\xD8", b"\xFF\xD8\xFF\xC0\0\x02", b"\x89PNG", b"\xFF\xD8\xFF\xE1\xFF\xFFx"]
        {
            assert!(jpeg(bad).is_none());
        }
        let whole = jpeg_header(1, 3);
        for cut in 0..whole.len() - 9 {
            assert!(jpeg(&whole[..cut]).is_none(), "cut at {cut}");
        }
    }

    #[test]
    fn rotation_keeps_the_picture_inside_its_place() {
        for orientation in 1..=8 {
            let [a, b, c, d, e, f] = placement(orientation, 10.0, 20.0, 30.0, 40.0);
            let corners = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)]
                .map(|(x, y)| (a * x + c * y + e, b * x + d * y + f));
            for expected in [(10.0, 20.0), (40.0, 20.0), (10.0, 60.0), (40.0, 60.0)] {
                assert!(corners.contains(&expected), "{orientation}: {corners:?}");
            }
        }
        // Orientation 6: the stored top left belongs at the top right.
        let [_, _, c, d, e, f] = placement(6, 0.0, 0.0, 1.0, 1.0);
        assert_eq!((c + e, d + f), (1.0, 1.0));
    }

    #[test]
    fn a_folder_becomes_one_pdf() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["scan10.png", "scan2.png"] {
            image::RgbaImage::from_pixel(4, 3, image::Rgba([255, 0, 0, 128]))
                .save(dir.path().join(name))
                .unwrap();
        }
        std::fs::write(dir.path().join("scan3.jpg"), jpeg_header(6, 3)).unwrap();
        std::fs::write(dir.path().join("broken.png"), "no").unwrap();
        std::fs::write(dir.path().join("notes.txt"), "no").unwrap();
        let output = run_once(&mut img2pdf, dir.path().to_str().unwrap(), false);
        let names: Vec<_> = output.rows[1..].iter().map(|r| &*r.title).collect();
        assert_eq!(names, ["broken.png", "scan2.png", "scan3.jpg", "scan10.png"]);
        let Effect::Do(task @ Task::MakePdf { output, .. }) = &output.rows[0].effect else { panic!() };
        let done = task.execute().unwrap();
        assert!(done.message.contains("3 pages") && done.message.contains("broken.png"), "{}", done.message);
        let pdf = std::fs::read(output).unwrap();
        let text = String::from_utf8_lossy(&pdf);
        assert!(pdf.starts_with(b"%PDF-") && text.contains("/Count 3") && text.contains("/DCTDecode"));
        // A second run must not replace the first PDF.
        assert!(task.execute().is_err());
        let again = run_once(&mut img2pdf, dir.path().to_str().unwrap(), false);
        assert!(again.rows[0].title.contains("(2).pdf"), "{}", again.rows[0].title);
    }

    #[test]
    fn transparency_becomes_white() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        image::RgbaImage::from_pixel(1, 1, image::Rgba([10, 20, 30, 0])).save(&path).unwrap();
        let page = load(&path).unwrap();
        assert_eq!(miniz_oxide::inflate::decompress_to_vec_zlib(&page.data).unwrap(), [255, 255, 255]);
    }

    #[test]
    fn several_files_in_one_line() {
        assert_eq!(
            split_paths(r#""D:\a 1.jpg"  D:\b.png;D:\c.png"#),
            [r"D:\a 1.jpg", r"D:\b.png", r"D:\c.png"]
        );
        assert!(natural("scan2.png") < natural("Scan10.png"));
    }
}
