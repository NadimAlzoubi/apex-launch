use lopdf::{Object, Stream, dictionary};

use super::super::tests::quietly;
use super::super::{Job, Spot};
use super::render::Renderer;
use super::*;

/// A file with a black square at the top left of every page, and `Page n`.
/// The size and the turn are inherited, as in many real files.
fn sample(folder: &Path, name: &str, count: usize) -> PathBuf {
    let mut document = Document::with_version("1.5");
    let tree = document.new_object_id();
    let font = document.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding",
    });
    let resources = document.add_object(dictionary! { "Font" => dictionary! { "F1" => font } });
    let kids: Vec<Object> = (1..=count)
        .map(|n| {
            let content = format!("0 g 20 330 50 50 re f BT /F1 24 Tf 60 200 Td (Page {n}) Tj ET");
            let content = document.add_object(Stream::new(dictionary! {}, content.into_bytes()));
            document
                .add_object(dictionary! { "Type" => "Page", "Parent" => tree, "Contents" => content })
                .into()
        })
        .collect();
    document.objects.insert(
        tree,
        dictionary! {
            "Type" => "Pages", "Kids" => kids, "Count" => count as i64, "Resources" => resources,
            "MediaBox" => vec![0.into(), 0.into(), 300.into(), 400.into()],
        }
        .into(),
    );
    let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => tree });
    document.trailer.set("Root", catalog);
    let path = folder.join(name);
    document.save(&path).unwrap();
    path
}

fn form(op: Op, files: &[&Path]) -> Form {
    let mut form = Form::new(Job::Pdf(op));
    assert_eq!(form.add(files.iter().map(|f| f.to_path_buf())), 0);
    form
}

fn choose(form: &mut Form, key: &str, at: usize) {
    let Some(Control::Choice(names, _)) = form.field(key).map(|f| f.control.clone()) else { panic!("{key}") };
    assert!(at < names.len());
    form.set(key, Control::Choice(names, at));
}

/// Run it, and make sure that Windows can open what came out.
fn run(form: &Form) -> Finished {
    let before: Vec<_> = form.files.iter().map(|f| std::fs::read(f).unwrap()).collect();
    let done = quietly(form, Path::new("")).unwrap();
    assert!(!done.outputs.is_empty());
    let after: Vec<_> = form.files.iter().map(|f| std::fs::read(f).unwrap()).collect();
    assert!(before == after, "the original was changed");
    done
}

fn problem(form: &Form) -> String {
    quietly(form, Path::new("")).unwrap_err()
}

/// The numbers of the original pages, in the order they have now.
fn numbers(path: &Path) -> Vec<u32> {
    let text = pages::text(path).unwrap();
    let words: Vec<_> = text.split_whitespace().collect();
    let found: Vec<u32> =
        words.windows(2).filter(|w| w[0] == "Page").map(|w| w[1].parse().unwrap()).collect();
    assert_eq!(Renderer::open(path).unwrap().count() as usize, found.len(), "as Windows sees it");
    found
}

/// Is there something dark at this part of the page?
fn is_dark(path: &Path, page: u32, x: f32, y: f32) -> bool {
    let picture = Renderer::open(path).unwrap().page(page, 300).unwrap();
    let at = |part: f32, size: u32| ((part * size as f32) as u32).min(size - 1);
    let pixel = picture.get_pixel(at(x, picture.width()), at(y, picture.height()));
    pixel[0] < 128
}

fn colored(path: &Path, page: u32) -> usize {
    let picture = Renderer::open(path).unwrap().page(page, 300).unwrap();
    picture.pixels().filter(|p| p.0[..3].iter().max().unwrap() - p.0[..3].iter().min().unwrap() > 20).count()
}

#[test]
fn merging_keeps_order_and_names() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (sample(dir.path(), "أول.pdf", 2), sample(dir.path(), "b.pdf", 3));
    let done = run(&form(Op::Merge, &[&a, &b]));
    assert_eq!(name_of(&done.outputs[0]), "أول - merged.pdf");
    assert_eq!(numbers(&done.outputs[0]), [1, 2, 1, 2, 3]);
    let merged = Document::load(&done.outputs[0]).unwrap();
    assert!(merged.catalog().unwrap().has(b"Outlines"));
    assert_eq!(problem(&form(Op::Merge, &[&a])), "Add at least two files");
    // Again: another name.
    assert_eq!(name_of(&run(&form(Op::Merge, &[&a, &b])).outputs[0]), "أول - merged (2).pdf");
}

#[test]
fn splitting() {
    let dir = tempfile::tempdir().unwrap();
    let file = sample(dir.path(), "a.pdf", 5);
    let mut split = form(Op::Split, &[&file]);
    let done = run(&split);
    assert_eq!(done.outputs.len(), 5);
    assert_eq!(numbers(&done.outputs[3]), [4]);
    choose(&mut split, "how", 1);
    split.set_text("every", "٢");
    let done = run(&split);
    let names: Vec<_> = done.outputs.iter().map(|o| name_of(o)).collect();
    assert_eq!(names, ["a 1-2.pdf", "a 3-4.pdf", "a 5.pdf"]);
    choose(&mut split, "how", 2);
    split.set_text("ranges", "4-, 1-2");
    let done = run(&split);
    assert_eq!((numbers(&done.outputs[0]), numbers(&done.outputs[1])), (vec![4, 5], vec![1, 2]));
    split.set_text("ranges", "9");
    assert!(problem(&split).starts_with("Write the parts"));
}

#[test]
fn choosing_and_arranging_pages() {
    let dir = tempfile::tempdir().unwrap();
    let file = sample(dir.path(), "a.pdf", 5);
    let mut extract = form(Op::Extract, &[&file]);
    assert_eq!(problem(&extract), "Choose pages first");
    extract.set_text("pages", "4, 1-2");
    assert_eq!(numbers(&run(&extract).outputs[0]), [4, 1, 2]);
    let mut delete = form(Op::Delete, &[&file]);
    delete.set_text("pages", "2-4");
    assert_eq!(numbers(&run(&delete).outputs[0]), [1, 5]);
    delete.set_text("pages", "1-");
    assert_eq!(problem(&delete), "No pages are left");

    let mut organize = form(Op::Organize, &[&file]);
    organize.sheets = (0..5).map(|page| Sheet { page, turn: 0 }).collect();
    assert_eq!(problem(&organize), "Nothing was changed yet");
    organize.sheets = vec![Sheet { page: 4, turn: 1 }, Sheet { page: 0, turn: 0 }];
    let output = run(&organize).outputs.remove(0);
    assert_eq!(numbers(&output), [5, 1]);
    // Turned to the right, the square moves to the top right.
    assert!(is_dark(&output, 0, 0.88, 0.15) && !is_dark(&output, 0, 0.12, 0.12));
    assert!(is_dark(&output, 1, 0.12, 0.12));
}

#[test]
fn rotating_some_pages() {
    let dir = tempfile::tempdir().unwrap();
    let file = sample(dir.path(), "a.pdf", 2);
    let mut rotate = form(Op::Rotate, &[&file]);
    choose(&mut rotate, "turn", 2);
    rotate.set_text("pages", "2");
    let output = run(&rotate).outputs.remove(0);
    assert!(is_dark(&output, 0, 0.12, 0.12) && is_dark(&output, 1, 0.88, 0.88));
    let again = form(Op::Rotate, &[&output]);
    let output = run(&again).outputs.remove(0);
    let size = Renderer::open(&output).unwrap().size(0);
    assert!(size.0 > size.1, "{size:?}");
}

#[test]
fn passwords() {
    let dir = tempfile::tempdir().unwrap();
    let file = sample(dir.path(), "a.pdf", 2);
    let mut protect = form(Op::Protect, &[&file]);
    assert_eq!(problem(&protect), "Type a password");
    // The standard forbids mixing directions like this.
    protect.set_text("password", "سر 123");
    protect.set_text("again", "سر 123");
    assert!(problem(&protect).contains("mixes"));
    protect.set_text("password", "كلمة سر");
    protect.set_text("again", "كلمة");
    assert_eq!(problem(&protect), "The two passwords are different");
    protect.set_text("again", "كلمة سر");
    let locked = run(&protect).outputs.remove(0);
    assert!(!String::from_utf8_lossy(&std::fs::read(&locked).unwrap()).contains("Page 1"));
    assert!(Renderer::open(&locked).is_err());
    assert_eq!(problem(&form(Op::ToText, &[&locked])), pages::LOCKED);

    let mut unlock = form(Op::Unlock, &[&locked]);
    unlock.set_text("password", "wrong");
    let wrong = problem(&unlock);
    assert!(wrong.to_lowercase().contains("password"), "{wrong}");
    unlock.set_text("password", "كلمة سر");
    let open = run(&unlock).outputs.remove(0);
    assert_eq!(numbers(&open), [1, 2]);
    assert_eq!(problem(&form(Op::Unlock, &[&file])), "This file has no password");
}

#[test]
fn drawing_on_pages() {
    let dir = tempfile::tempdir().unwrap();
    let file = sample(dir.path(), "a.pdf", 2);
    let mut mark = form(Op::Watermark, &[&file]);
    assert!(quietly(&mark, Path::new("")).is_err(), "no text");
    mark.set_text("text", "سري Draft");
    choose(&mut mark, "color", 1);
    choose(&mut mark, "strength", 2);
    mark.set_text("pages", "2");
    let output = run(&mark).outputs.remove(0);
    assert_eq!(colored(&output, 0), 0);
    assert!(colored(&output, 1) > 500, "{}", colored(&output, 1));
    assert_eq!(numbers(&output), [1, 2], "the text stays");

    let number = form(Op::Number, &[&file]);
    let output = run(&number).outputs.remove(0);
    let ink = |path: &Path| {
        let picture = Renderer::open(path).unwrap().page(1, 600).unwrap();
        let low = picture.height() * 9 / 10;
        picture
            .enumerate_pixels()
            .filter(|(x, y, p)| *y > low && (250..350).contains(x) && p[0] < 128)
            .count()
    };
    assert_eq!(ink(&file), 0);
    assert!(ink(&output) > 5);
}

#[test]
fn signatures_lie_where_they_were_put() {
    let dir = tempfile::tempdir().unwrap();
    let file = sample(dir.path(), "a.pdf", 2);
    // Blue ink on gray paper, with a wide margin.
    let mut picture = image::RgbImage::from_pixel(400, 300, image::Rgb([205, 205, 200]));
    for (x, y) in (150..250).flat_map(|x| (120..170).map(move |y| (x, y))) {
        picture.put_pixel(x, y, image::Rgb([20, 30, 160]));
    }
    let path = dir.path().join("sign.png");
    picture.save(&path).unwrap();
    let placed = placed_picture(&path, true).unwrap();
    assert!(
        placed.width().abs_diff(100) < 4 && placed.height().abs_diff(50) < 4,
        "{:?}",
        placed.dimensions()
    );

    let mut sign = form(Op::Sign, &[&file]);
    assert_eq!(problem(&sign), "Choose a picture of the signature first");
    sign.set("picture", Control::File(Some(path)));
    sign.spot = Some(Spot { page: 0, x: 0.5, y: 0.75 });
    let output = run(&sign).outputs.remove(0);
    assert!(is_dark(&output, 0, 0.5, 0.75) && !is_dark(&output, 0, 0.5, 0.9));
    assert!(colored(&output, 0) > 500 && colored(&output, 1) == 0);
    // The place is where it is seen, also on a turned page.
    let turned = run(&form(Op::Rotate, &[&file])).outputs.remove(0);
    sign.files = vec![turned];
    sign.set("all", Control::Switch(true));
    let output = run(&sign).outputs.remove(0);
    assert!(is_dark(&output, 0, 0.5, 0.75) && is_dark(&output, 1, 0.5, 0.75));
}

#[test]
fn cropping() {
    let dir = tempfile::tempdir().unwrap();
    let file = sample(dir.path(), "a.pdf", 1);
    let mut crop = form(Op::Crop, &[&file]);
    let output = run(&crop).outputs.remove(0);
    let (before, after) = (Renderer::open(&file).unwrap().size(0), Renderer::open(&output).unwrap().size(0));
    // Twice 10 mm, at 96 per inch.
    assert!(
        (before.0 - after.0 - 75.6).abs() < 2.0 && (before.1 - after.1 - 75.6).abs() < 2.0,
        "{before:?} {after:?}"
    );
    crop.set_text("left", "100");
    assert!(quietly(&crop, Path::new("")).is_err(), "nothing would be left");
}

#[test]
fn pictures_and_text() {
    let dir = tempfile::tempdir().unwrap();
    let file = sample(dir.path(), "a.pdf", 2);
    let done = run(&form(Op::ToImages, &[&file]));
    assert_eq!(done.outputs.len(), 2);
    let picture = image::open(&done.outputs[1]).unwrap().into_rgb8();
    assert!(
        picture.width().abs_diff(625) < 3 && picture.get_pixel(80, 80)[0] < 50,
        "{:?}",
        picture.dimensions()
    );

    let paths: Vec<&Path> = done.outputs.iter().map(PathBuf::as_path).collect();
    let made = run(&form(Op::FromImages, &paths)).outputs.remove(0);
    let again = Renderer::open(&made).unwrap();
    assert_eq!(again.count(), 2);
    let size = again.size(0);
    assert!((size.0 - 794.0).abs() < 3.0, "A4: {size:?}");

    let mut text = form(Op::ToText, &[&file]);
    let word = run(&text).outputs.remove(0);
    let shown =
        crate::folder::contents::preview(&word.to_string_lossy(), kind_of(&word), 1000, &|| false).unwrap();
    assert!(shown.contains("Page 2"), "{shown}");
    choose(&mut text, "format", 1);
    let plain = std::fs::read_to_string(&run(&text).outputs[0]).unwrap();
    assert!(plain.contains("Page 1") && plain.contains("Page 2"));
}

#[test]
fn compressing_a_photo() {
    let dir = tempfile::tempdir().unwrap();
    // Noise over a gradient: large as JPEG of high quality.
    let photo = image::RgbImage::from_fn(2400, 1800, |x, y| {
        let noise = (x.wrapping_mul(7919) ^ y.wrapping_mul(104_729)) % 23;
        image::Rgb([(x / 10 + noise) as u8, (y / 8 + noise) as u8, 120])
    });
    let path = dir.path().join("p.jpg");
    let mut data = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, 97).encode_image(&photo).unwrap();
    std::fs::write(&path, data).unwrap();
    let file = run(&form(Op::FromImages, &[&path])).outputs.remove(0);
    let size = |p: &Path| std::fs::metadata(p).unwrap().len();
    let mut compress = form(Op::Compress, &[&file]);
    let medium = run(&compress).outputs.remove(0);
    choose(&mut compress, "level", 2);
    let strong = run(&compress).outputs.remove(0);
    assert!(size(&medium) < size(&file) / 2 && size(&strong) < size(&medium));
    // Still the same picture.
    let look = |p: &Path| Renderer::open(p).unwrap().page(0, 200).unwrap();
    let difference =
        look(&file).pixels().zip(look(&strong).pixels()).map(|(a, b)| u64::from(a[0].abs_diff(b[0]))).max();
    assert!(difference.unwrap() < 60, "{difference:?}");
}

#[test]
fn repairing() {
    let dir = tempfile::tempdir().unwrap();
    let file = sample(dir.path(), "a.pdf", 2);
    let mut data = std::fs::read(&file).unwrap();
    // The index at the end is lost, as after an interrupted download.
    let cut = data.windows(4).rposition(|w| w == b"xref").unwrap();
    let start = data[..cut].windows(4).rposition(|w| w == b"xref").unwrap_or(cut);
    data.truncate(start);
    let broken = dir.path().join("broken.pdf");
    std::fs::write(&broken, data).unwrap();
    let output = run(&form(Op::Repair, &[&broken])).outputs.remove(0);
    assert_eq!(numbers(&output), [1, 2]);
    let nonsense = dir.path().join("no.pdf");
    std::fs::write(&nonsense, "nothing").unwrap();
    assert!(quietly(&form(Op::Repair, &[&nonsense]), Path::new("")).is_err());
}

#[test]
fn one_bad_file_does_not_stop_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let good = sample(dir.path(), "a.pdf", 1);
    let bad = dir.path().join("b.pdf");
    std::fs::write(&bad, "nothing").unwrap();
    let done = run(&form(Op::Rotate, &[&bad, &good]));
    assert_eq!(done.outputs.len(), 1);
    assert!(done.message.contains("1 failed") && done.message.contains("b.pdf"), "{}", done.message);
    // Merging needs all of them.
    assert!(problem(&form(Op::Merge, &[&good, &bad])).starts_with("b.pdf"));
}

#[test]
fn stopping_leaves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let file = sample(dir.path(), "a.pdf", 5);
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let cancelled = || calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) > 2;
    for op in [Op::Split, Op::ToImages] {
        calls.store(0, std::sync::atomic::Ordering::Relaxed);
        let watch = Watch { report: &|_, _| {}, cancelled: &cancelled, data: Path::new("") };
        assert_eq!(form(op, &[&file]).run(&watch).unwrap_err(), super::super::CANCELLED);
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn page_lists() {
    assert_eq!(parse_pages("1-3, 5", 9), Some(vec![0, 1, 2, 4]));
    assert_eq!(parse_pages("٨-", 9), Some(vec![7, 8]));
    assert_eq!(parse_pages("-2 2", 9), Some(vec![0, 1]));
    assert_eq!(parse_pages("8-20", 9), Some(vec![7, 8]));
    for bad in ["", "0", "10", "3-1", "-", "a", "1-2-3"] {
        assert_eq!(parse_pages(bad, 9), None, "{bad}");
    }
    assert_eq!(write_pages(&[4, 0, 1, 2]), "1-3, 5");
}

#[test]
fn finding_a_tool() {
    assert_eq!(matching("دمج")[0], Op::Merge);
    assert_eq!(matching("compress")[0], Op::Compress);
    assert_eq!(matching("توقيع")[0], Op::Sign);
    assert_eq!(matching("").len(), Op::ALL.len());
    assert!(matching("zzzz").is_empty());
}
