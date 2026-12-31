//! Pictures: into a file, out of a file, and onto a page.

use std::path::{Path, PathBuf};

use image::codecs::jpeg::JpegEncoder;
use image::{ImageFormat, RgbaImage};
use lopdf::{Document, ObjectId};

use super::super::{Finished, Form, Spot, Watch, free_name, name_of};
use super::draw::{Resource, View, add_picture, overlay};
use super::render::Renderer;
use super::{Op, discard, not_saved, pages, place_for, stem_of, wanted, write};
use crate::toolbox::img2pdf::{self, Paper};

pub use img2pdf::is_image;

pub fn to_pdf(form: &Form, watch: &Watch) -> Result<Finished, String> {
    watch.step(0, form.files.len())?;
    let paper = if form.choice("paper") == 0 { Paper::A4 } else { Paper::AsPicture };
    let first = &form.files[0];
    let output = free_name(first.parent().unwrap_or(first), &stem_of(first), "pdf");
    let done = img2pdf::create(&form.files, &output, paper).map_err(|f| f.message)?;
    Ok(Finished { message: done.message, outputs: vec![output] })
}

pub fn from_pdf(file: &Path, form: &Form, watch: &Watch) -> Result<(Vec<PathBuf>, String), String> {
    let renderer = Renderer::open(file)?;
    let chosen = wanted(form, renderer.count())?;
    let dpi = [96.0, 150.0, 300.0][form.choice("dpi").min(2)];
    let is_jpg = form.choice("format") == 0;
    let extension = if is_jpg { "jpg" } else { "png" };
    let digits = renderer.count().to_string().len();
    let save = |page: u32, path: &Path| -> Result<(), String> {
        let picture = renderer.page_at(page, dpi)?;
        let mut data = Vec::new();
        let made = if is_jpg {
            let flat = image::DynamicImage::ImageRgba8(picture).into_rgb8();
            JpegEncoder::new_with_quality(&mut data, 90).encode_image(&flat)
        } else {
            picture.write_to(&mut std::io::Cursor::new(&mut data), ImageFormat::Png)
        };
        made.map_err(|e| not_saved(&e))?;
        write(path, &data)
    };
    if let [page] = chosen[..] {
        let stem = format!("{} {:0digits$}", stem_of(file), page + 1);
        let output = free_name(file.parent().unwrap_or(file), &stem, extension);
        save(page, &output)?;
        let message = format!("Saved {}", name_of(&output));
        return Ok((vec![output], message));
    }
    let folder = place_for(file, Op::ToImages, "");
    std::fs::create_dir(&folder).map_err(|e| not_saved(&e))?;
    let mut outputs = Vec::new();
    for (index, page) in chosen.iter().enumerate() {
        let output = folder.join(format!("{} {:0digits$}.{extension}", stem_of(file), page + 1));
        watch
            .step(index, chosen.len())
            .and_then(|()| save(*page, &output))
            .inspect_err(|_| discard(&folder))?;
        outputs.push(output);
    }
    let message = format!("Saved {} files in {}", outputs.len(), name_of(&folder));
    Ok((outputs, message))
}

/// How much of the page width a signature takes.
pub const WIDTHS: [f32; 3] = [0.16, 0.27, 0.42];

/// The picture as it will be on the page: background removed, edges cut off.
pub fn placed_picture(path: &Path, clear: bool) -> Result<RgbaImage, String> {
    let picture = image::ImageReader::open(path)
        .and_then(image::ImageReader::with_guessed_format)
        .map_err(|e| format!("The picture cannot be read: {e}"))?
        .decode()
        .map_err(|_| "This picture cannot be read. Use JPG, PNG or BMP")?;
    let mut picture = picture.thumbnail(picture.width().min(1400), picture.height().min(1400)).into_rgba8();
    if clear && picture.pixels().all(|p| p[3] > 250) {
        clear_paper(&mut picture);
    }
    Ok(trim(&picture))
}

fn brightness(pixel: &image::Rgba<u8>) -> f32 {
    f32::from(pixel[0]) * 0.299 + f32::from(pixel[1]) * 0.587 + f32::from(pixel[2]) * 0.114
}

/// Make paper transparent and keep the ink. The paper is measured in every
/// part of the picture, because photos are darker on one side.
fn clear_paper(picture: &mut RgbaImage) {
    const CELLS: usize = 8;
    let (width, height) = (picture.width() as usize, picture.height() as usize);
    let mut lights = vec![Vec::new(); CELLS * CELLS];
    for (x, y, pixel) in picture.enumerate_pixels() {
        lights[y as usize * CELLS / height * CELLS + x as usize * CELLS / width].push(brightness(pixel));
    }
    let paper: Vec<f32> = lights
        .into_iter()
        .map(|mut cell| {
            if cell.is_empty() {
                return 255.0;
            }
            let at = cell.len() * 4 / 5;
            *cell.select_nth_unstable_by(at, f32::total_cmp).1
        })
        .collect();
    // Between the cells, so that no edges show.
    let paper_at = |x: usize, y: usize| {
        let place = |at: usize, size: usize| {
            ((at as f32 + 0.5) * CELLS as f32 / size as f32 - 0.5).clamp(0.0, (CELLS - 1) as f32)
        };
        let (fx, fy) = (place(x, width), place(y, height));
        let (x0, y0) = (fx as usize, fy as usize);
        let (x1, y1) = ((x0 + 1).min(CELLS - 1), (y0 + 1).min(CELLS - 1));
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let row = |y: usize| paper[y * CELLS + x0] * (1.0 - tx) + paper[y * CELLS + x1] * tx;
        row(y0) * (1.0 - ty) + row(y1) * ty
    };
    for (x, y, pixel) in picture.enumerate_pixels_mut() {
        let paper = paper_at(x as usize, y as usize).max(1.0);
        let darker = 1.0 - brightness(pixel) / paper;
        // Up to a tenth is noise and shadow; ink is much darker.
        pixel[3] = ((darker - 0.1) / 0.25 * 255.0).clamp(0.0, 255.0) as u8;
    }
}

/// Cut off transparent edges.
fn trim(picture: &RgbaImage) -> RgbaImage {
    let (mut left, mut top, mut right, mut bottom) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, _) in picture.enumerate_pixels().filter(|(_, _, p)| p[3] > 24) {
        (left, top) = (left.min(x), top.min(y));
        (right, bottom) = (right.max(x), bottom.max(y));
    }
    if left > right || top > bottom {
        return picture.clone();
    }
    image::imageops::crop_imm(picture, left, top, right - left + 1, bottom - top + 1).to_image()
}

/// Where the picture goes when no place was clicked.
pub fn usual_spot(count: u32) -> Spot {
    Spot { page: count.saturating_sub(1), x: 0.75, y: 0.85 }
}

pub fn sign(document: &mut Document, form: &Form) -> Result<(), String> {
    let path = form.file("picture").ok_or("Choose a picture of the signature first")?;
    let picture = placed_picture(path, form.is_on("clear"))?;
    let ids: Vec<ObjectId> = document.page_iter().collect();
    let spot = form.spot.unwrap_or_else(|| usual_spot(ids.len() as u32));
    let (w, h) = picture.dimensions();
    let rgb = picture.pixels().flat_map(|p| [p[0], p[1], p[2]]).collect();
    let alpha = picture.pixels().map(|p| p[3]).collect();
    let object = add_picture(document, w, h, rgb, Some((w, h, alpha)));
    let part = WIDTHS[form.choice("size").min(2)];
    for (index, page) in ids.into_iter().enumerate() {
        if index as u32 != spot.page && !form.is_on("all") {
            continue;
        }
        let (page_w, page_h) = View::of(document, page).size();
        let [x, y, width, height] = placement(spot, part, h as f32 / w as f32, page_w, page_h);
        let content =
            format!("{width:.3} 0 0 {height:.3} {x:.3} {:.3} cm /RustyDash Do", page_h - y - height);
        overlay(document, page, &content, &Resource::Picture(object))?;
    }
    Ok(())
}

/// Left, top, width and height on a page of this size, never beyond its edge.
pub fn placement(spot: Spot, part: f32, ratio: f32, page_w: f32, page_h: f32) -> [f32; 4] {
    let width = (page_w * part).min(page_h * 0.5 / ratio);
    let height = width * ratio;
    let inside =
        |middle: f32, size: f32, all: f32| (middle * all - size / 2.0).clamp(0.0, (all - size).max(0.0));
    [inside(spot.x, width, page_w), inside(spot.y, height, page_h), width, height]
}

/// Make sure a file is readable by Windows' own PDF reader as well.
pub(super) fn plain_copy(file: &Path) -> Result<Vec<u8>, String> {
    let mut data = Vec::new();
    pages::load(file, "")?.save_to(&mut data).map_err(|e| e.to_string())?;
    Ok(data)
}
