//! Pictures of the pages of one PDF file, drawn on a worker thread, and only
//! those that are on screen.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use core_engine::desk::pdf::render::Renderer;
use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui::{Context, TextureHandle, TextureId, TextureOptions};

use crate::win::icons::picture;

const KEPT: usize = 160;

enum Answer {
    /// The size of every page.
    Opened(Result<Vec<(f32, f32)>, String>),
    Page(u32, u32, Option<eframe::egui::ColorImage>),
}

struct Shown {
    width: u32,
    texture: TextureHandle,
    /// The last frame in which it was needed.
    frame: u64,
}

pub struct Pages {
    pub path: PathBuf,
    /// `None` while the file is being opened.
    pub sizes: Option<Result<Vec<(f32, f32)>, String>>,
    requests: Sender<(u32, u32)>,
    answers: Receiver<Answer>,
    asked: HashSet<(u32, u32)>,
    shown: HashMap<u32, Shown>,
    frame: u64,
}

impl Pages {
    pub fn open(path: &Path, ctx: &Context) -> Self {
        let (requests, waiting) = unbounded();
        let (answer, answers) = unbounded();
        let (file, ctx) = (path.to_owned(), ctx.clone());
        std::thread::spawn(move || {
            let send = |a| {
                let is_wanted = answer.send(a).is_ok();
                ctx.request_repaint();
                is_wanted
            };
            let renderer = match Renderer::open(&file) {
                Ok(renderer) => renderer,
                Err(problem) => {
                    send(Answer::Opened(Err(problem)));
                    return;
                }
            };
            send(Answer::Opened(Ok((0..renderer.count()).map(|p| renderer.size(p)).collect())));
            let mut stack: Vec<(u32, u32)> = Vec::new();
            loop {
                if stack.is_empty() {
                    let Ok(next) = waiting.recv() else { return };
                    stack.push(next);
                }
                // The latest first: that is what is on screen now.
                stack.extend(waiting.try_iter());
                let Some((page, width)) = stack.pop() else { continue };
                let drawn = renderer.page(page, width).ok();
                if !send(Answer::Page(page, width, drawn.map(|p| picture(p.dimensions(), p.as_raw())))) {
                    return;
                }
            }
        });
        Self {
            path: path.to_owned(),
            sizes: None,
            requests,
            answers,
            asked: HashSet::new(),
            shown: HashMap::new(),
            frame: 0,
        }
    }

    /// Once per frame, before anything is drawn.
    pub fn receive(&mut self, ctx: &Context) {
        self.frame += 1;
        while let Ok(answer) = self.answers.try_recv() {
            match answer {
                Answer::Opened(result) => self.sizes = Some(result),
                Answer::Page(page, width, Some(image)) => {
                    self.asked.remove(&(page, width));
                    let texture = ctx.load_texture("page", image, TextureOptions::LINEAR);
                    self.shown.insert(page, Shown { width, texture, frame: self.frame });
                }
                // Stays in `asked`, so that it is not tried again and again.
                Answer::Page(_, _, None) => {}
            }
        }
        if self.shown.len() > KEPT {
            let frame = self.frame;
            self.shown.retain(|_, s| s.frame + 2 > frame);
        }
    }

    pub fn count(&self) -> u32 {
        self.sizes().len() as u32
    }

    pub fn sizes(&self) -> &[(f32, f32)] {
        self.sizes.as_ref().and_then(|s| s.as_ref().ok()).map_or(&[], Vec::as_slice)
    }

    /// The page, `width` pixels wide; until it is drawn, what there is.
    pub fn texture(&mut self, page: u32, width: u32) -> Option<TextureId> {
        let shown = self.shown.get_mut(&page);
        if shown.as_ref().is_none_or(|s| s.width != width) && self.asked.insert((page, width)) {
            let _ = self.requests.send((page, width));
        }
        let shown = shown?;
        shown.frame = self.frame;
        Some(shown.texture.id())
    }
}
