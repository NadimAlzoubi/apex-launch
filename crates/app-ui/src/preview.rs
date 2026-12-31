//! The pane beside the results: a picture, the text, or what a folder holds.
//! Everything is read on a worker thread, and only what is on screen.

use std::os::windows::fs::MetadataExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use core_engine::filters::Kind;
use core_engine::folder::{contents, date};
use core_engine::os;
use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};

use crate::win::icons;

/// Enough to recognise a document; the rest is one Enter away.
const TEXT_LIMIT: usize = 6000;
const LISTED: usize = 60;
/// A folder on a slow share is not read to the end.
const COUNTED: usize = 5000;
const PICTURE_PIXELS: i32 = 640;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subject {
    File {
        path: String,
        kind: Kind,
    },
    /// A clip or a snippet, which is known already.
    Text(String),
    /// Something else, known by its title.
    Nothing(String),
}

pub enum Body {
    Picture(TextureHandle),
    Text(String),
    /// Names, folders first, and how many there are.
    Folder(Vec<(String, bool)>, usize),
    Nothing,
}

pub struct Content {
    /// Size and date.
    pub facts: Vec<String>,
    pub body: Body,
}

enum Loaded {
    Picture(ColorImage),
    Text(String),
    Folder(Vec<(String, bool)>, usize),
    Nothing,
}

struct Answer {
    number: u64,
    facts: Vec<String>,
    body: Loaded,
}

pub struct Preview {
    requests: Sender<(u64, String, Kind)>,
    answers: Receiver<Answer>,
    /// The newest question; the worker gives up on older ones.
    newest: Arc<AtomicU64>,
    subject: Option<Subject>,
    asked: Instant,
    pub content: Option<Content>,
    pub scroll: f32,
    /// The title and the text cut into lines of this width.
    pub heading: Option<(f32, Vec<String>)>,
    pub lines: Option<(f32, Vec<String>)>,
}

impl Preview {
    pub fn start(ctx: egui::Context) -> Self {
        let (requests, incoming) = unbounded::<(u64, String, Kind)>();
        let (outgoing, answers) = unbounded();
        let newest = Arc::new(AtomicU64::new(0));
        let latest = newest.clone();
        std::thread::spawn(move || {
            icons::prepare_thread();
            for (number, path, kind) in incoming {
                let cancelled = || latest.load(Ordering::Relaxed) != number;
                if cancelled() {
                    continue;
                }
                let (facts, body) = load(&path, kind, &cancelled);
                if outgoing.send(Answer { number, facts, body }).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
        Self {
            requests,
            answers,
            newest,
            subject: None,
            asked: Instant::now(),
            content: None,
            scroll: 0.0,
            heading: None,
            lines: None,
        }
    }

    /// Show this from now on. Cheap when it is shown already.
    pub fn show(&mut self, ctx: &egui::Context, subject: Option<Subject>) {
        if self.subject != subject {
            self.asked = Instant::now();
            (self.content, self.scroll) = (None, 0.0);
            (self.heading, self.lines) = (None, None);
            let number = self.newest.fetch_add(1, Ordering::Relaxed) + 1;
            match &subject {
                Some(Subject::File { path, kind }) => {
                    let _ = self.requests.send((number, path.clone(), *kind));
                }
                Some(Subject::Text(text)) => {
                    let text = text[..text.floor_char_boundary(TEXT_LIMIT)].to_owned();
                    self.content = Some(Content { facts: Vec::new(), body: Body::Text(text) });
                }
                Some(Subject::Nothing(_)) | None => {}
            }
            self.subject = subject;
        }
        for answer in self.answers.try_iter() {
            if answer.number != self.newest.load(Ordering::Relaxed) {
                continue;
            }
            let body = match answer.body {
                Loaded::Picture(image) => {
                    Body::Picture(ctx.load_texture("preview", image, TextureOptions::LINEAR))
                }
                Loaded::Text(text) => Body::Text(text),
                Loaded::Folder(names, count) => Body::Folder(names, count),
                Loaded::Nothing => Body::Nothing,
            };
            self.content = Some(Content { facts: answer.facts, body });
        }
    }

    /// Taking long enough to say so.
    pub fn is_slow(&self) -> bool {
        matches!(self.subject, Some(Subject::File { .. }))
            && self.content.is_none()
            && self.asked.elapsed() > Duration::from_millis(400)
    }
}

fn load(path: &str, kind: Kind, cancelled: &dyn Fn() -> bool) -> (Vec<String>, Loaded) {
    let Ok(metadata) = std::fs::metadata(path) else { return (Vec::new(), Loaded::Nothing) };
    let mut facts = vec![date(metadata.last_write_time())];
    if metadata.is_dir() {
        let (names, count) = list(path, cancelled);
        facts.retain(|f| !f.is_empty());
        return (facts, Loaded::Folder(names, count));
    }
    facts.insert(0, os::size(metadata.len()));
    facts.retain(|f| !f.is_empty());
    if !contents::is_available(&metadata) {
        // Looking at it would download it.
        facts.push("Online only".into());
        return (facts, Loaded::Nothing);
    }
    if matches!(kind, Kind::Image | Kind::Video)
        && let Some(picture) = icons::thumbnail(path, PICTURE_PIXELS)
    {
        return (facts, Loaded::Picture(picture));
    }
    if let Some(text) = contents::preview(path, kind, TEXT_LIMIT, cancelled) {
        return (facts, Loaded::Text(text));
    }
    let picture = match kind {
        Kind::Pdf | Kind::Document | Kind::Other if !cancelled() => icons::thumbnail(path, PICTURE_PIXELS),
        _ => None,
    };
    (facts, picture.map_or(Loaded::Nothing, Loaded::Picture))
}

fn list(path: &str, cancelled: &dyn Fn() -> bool) -> (Vec<(String, bool)>, usize) {
    let Ok(entries) = std::fs::read_dir(path) else { return (Vec::new(), 0) };
    let mut names: Vec<(String, bool)> = entries
        .flatten()
        .take(COUNTED)
        .take_while(|_| !cancelled())
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.file_type().is_ok_and(|t| t.is_dir())))
        .collect();
    let count = names.len();
    names.sort_by_cached_key(|(name, is_folder)| (!is_folder, name.to_lowercase()));
    names.truncate(LISTED);
    (names, count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_and_folders_are_described() {
        let dir = std::env::temp_dir().join(format!("rustydash-preview-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("zeta")).unwrap();
        std::fs::write(dir.join("a.txt"), "سطر أول\nsecond").unwrap();
        std::fs::write(dir.join("b.exe"), [0, 1, 2]).unwrap();
        let path = |name: &str| dir.join(name).to_string_lossy().into_owned();
        let (facts, body) = load(&path("a.txt"), Kind::Document, &|| false);
        assert!(matches!(&body, Loaded::Text(t) if t.ends_with("second")));
        assert_eq!(facts.len(), 2);
        assert!(matches!(load(&path("none"), Kind::Other, &|| false).1, Loaded::Nothing));
        match load(&path(""), Kind::Folder, &|| false).1 {
            Loaded::Folder(names, count) => {
                assert_eq!((names[0].clone(), count), (("zeta".into(), true), 3));
            }
            _ => panic!("a folder lists its files"),
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
