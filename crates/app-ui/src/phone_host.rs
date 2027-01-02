//! What phones may use of this program: search, folders, pictures, downloads.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use core_engine::filters::{self, Kind};
use core_engine::folder::saved::Library;
use core_engine::folder::{FolderSearch, Query, Reply};
use core_engine::keyboard;
use core_engine::phone::{Host, Looked, Thumbnail};
#[cfg(feature = "tool-download")]
use core_engine::phone::{Loading, Order, Progress};
use parking_lot::{Condvar, Mutex};

use crate::search::Shared;
use crate::win::{icons, shell};

/// Enough for the sharpest screens.
const SIDE: i32 = 256;
/// A phone gets what there is after this time, and asks again.
const PATIENCE: Duration = Duration::from_millis(1200);
/// After this long without a question, folders are forgotten.
const REST_AFTER: Duration = Duration::from_secs(120);

const FILES: [Kind; 8] = [
    Kind::Pdf,
    Kind::Document,
    Kind::Code,
    Kind::Image,
    Kind::Audio,
    Kind::Video,
    Kind::Archive,
    Kind::Other,
];

/// What the user allows, as in the settings.
#[derive(Default)]
pub struct Permits {
    pub search: AtomicBool,
    pub browse: AtomicBool,
    pub change: AtomicBool,
    pub control: AtomicBool,
}

impl Permits {
    pub fn set(&self, config: &core_engine::config::Config) {
        self.search.store(config.phone_search, Ordering::Relaxed);
        self.browse.store(config.phone_browse, Ordering::Relaxed);
        self.change.store(config.phone_change, Ordering::Relaxed);
        self.control.store(config.phone_control, Ordering::Relaxed);
    }
}

/// Search below one folder, as in the tab of the window, but separate from it.
struct Looking {
    asked: Mutex<Asked>,
    answer: Arc<(Mutex<Option<Reply>>, Condvar)>,
}

struct Asked {
    engine: FolderSearch,
    query: Option<Query>,
    generation: u64,
    used: Instant,
    /// A thread waits for the end of the questions.
    is_awake: bool,
}

impl Looking {
    fn new(library: Arc<Library>) -> Self {
        let answer = Arc::new((Mutex::new(None), Condvar::new()));
        let to = answer.clone();
        let engine = FolderSearch::new(library, move |reply| {
            *to.0.lock() = Some(reply);
            to.1.notify_all();
        });
        let asked = Asked { engine, query: None, generation: 0, used: Instant::now(), is_awake: false };
        Self { asked: Mutex::new(asked), answer }
    }

    fn look(self: &Arc<Self>, query: Query, again: bool) -> Looked {
        let generation = {
            let mut asked = self.asked.lock();
            asked.used = Instant::now();
            if !again || asked.query.as_ref() != Some(&query) {
                asked.generation += 1;
                let generation = asked.generation;
                asked.engine.ask(generation, query.clone(), false);
                asked.query = Some(query);
            }
            if !asked.is_awake {
                asked.is_awake = true;
                let this = self.clone();
                std::thread::spawn(move || this.rest_later());
            }
            asked.generation
        };
        let until = Instant::now() + PATIENCE;
        let mut answer = self.answer.0.lock();
        let is_finished = |reply: &Option<Reply>| {
            reply.as_ref().is_some_and(|r| r.generation == generation && !r.status.running)
        };
        while !is_finished(&answer) {
            if self.answer.1.wait_until(&mut answer, until).timed_out() {
                break;
            }
        }
        match &*answer {
            Some(reply) if reply.generation == generation => Looked {
                paths: reply.hits.iter().map(|h| PathBuf::from(&h.path)).collect(),
                is_running: reply.status.running,
                seen: reply.status.items,
                problem: reply.status.problem.clone(),
            },
            _ => Looked { is_running: true, ..Looked::default() },
        }
    }

    fn rest_later(&self) {
        loop {
            std::thread::sleep(REST_AFTER / 4);
            let mut asked = self.asked.lock();
            if asked.used.elapsed() > REST_AFTER {
                asked.engine.rest();
                (asked.query, asked.is_awake) = (None, false);
                return;
            }
        }
    }
}

pub struct Program {
    shared: Arc<Shared>,
    looking: Arc<Looking>,
    #[cfg(feature = "tool-download")]
    downloads: Arc<crate::downloads::Downloads>,
    changed: Box<dyn Fn() + Send + Sync>,
}

impl Program {
    pub fn new(
        shared: Arc<Shared>,
        library: Arc<Library>,
        #[cfg(feature = "tool-download")] downloads: Arc<crate::downloads::Downloads>,
        changed: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self {
            shared,
            looking: Arc::new(Looking::new(library)),
            #[cfg(feature = "tool-download")]
            downloads,
            changed: Box::new(changed),
        }
    }
}

impl Host for Program {
    fn changed(&self) {
        (self.changed)();
    }

    fn may_search(&self) -> bool {
        self.shared.phone.search.load(Ordering::Relaxed)
    }

    fn may_browse(&self) -> bool {
        self.shared.phone.browse.load(Ordering::Relaxed)
    }

    fn may_change(&self) -> bool {
        self.shared.phone.change.load(Ordering::Relaxed)
    }

    fn may_control(&self) -> bool {
        self.shared.phone.control.load(Ordering::Relaxed)
    }

    fn find(&self, text: &str, most: usize) -> Vec<PathBuf> {
        let with_folders = self.may_browse();
        let search = |text: &str| -> Vec<PathBuf> {
            let (mut filter, words) = filters::parse(text);
            if filter.is_empty() {
                filter.kinds = FILES.into();
                filter.kinds.extend(with_folders.then_some(Kind::Folder));
            }
            let index = self.shared.indexer.index().read();
            let hits = index.search(&words, &filter, most, &HashMap::new()).into_iter();
            let hits = hits.filter(|h| h.kind != Kind::App && (with_folders || h.kind != Kind::Folder));
            hits.map(|h| h.path.into()).collect()
        };
        let found = search(text);
        if !found.is_empty() {
            return found;
        }
        // Typed with the wrong keyboard, as in the window.
        let (kinds, words): (Vec<&str>, Vec<&str>) = text.split(' ').partition(|w| w.ends_with(':'));
        let others = keyboard::other_layout(&words.join(" ")).into_iter();
        others
            .map(|words| search(&format!("{} {words}", kinds.join(" "))))
            .find(|f| !f.is_empty())
            .unwrap_or_default()
    }

    fn look(&self, mut query: Query, again: bool) -> Result<Looked, String> {
        let looked = self.looking.look(query.clone(), again);
        if looked.is_running || !looked.paths.is_empty() || query.contents {
            return Ok(looked);
        }
        let (filters, words): (Vec<&str>, Vec<&str>) = query.text.split(' ').partition(|w| w.contains(':'));
        let Some(words) = keyboard::other_layout(&words.join(" ")).into_iter().next() else {
            return Ok(looked);
        };
        query.text = format!("{} {words}", filters.join(" "));
        // Everything has been read by now, so this is quick.
        Ok(self.looking.look(query, false))
    }

    fn places(&self) -> Vec<(&'static str, PathBuf)> {
        shell::own_folders()
    }

    fn thumbnail(&self, path: &Path) -> Option<Thumbnail> {
        let image = icons::with_com(|| icons::thumbnail(&path.to_string_lossy(), SIDE))?;
        let [width, height] = image.resolution().map(|side| side as u32);
        let rgba = image.pixels().iter().flat_map(|p| p.to_srgba_unmultiplied()).collect();
        Some(Thumbnail { width, height, rgba })
    }

    fn open(&self, path: &Path) -> Result<(), String> {
        icons::with_com(|| shell::open_file(&path.to_string_lossy()).run())
    }

    #[cfg(feature = "tool-download")]
    fn has_downloads(&self) -> bool {
        true
    }

    #[cfg(feature = "tool-download")]
    fn downloads(&self) -> Option<Vec<Loading>> {
        use core_engine::download::{State, title};
        self.downloads.engine();
        let views = self.downloads.views().into_iter().map(|view| Loading {
            id: view.id,
            name: title(&view),
            progress: match &view.state {
                State::Paused | State::Cancelled => Progress::Paused,
                State::Finished => Progress::Finished,
                State::Failed(error) => Progress::Failed(error.to_string()),
                _ => Progress::Active,
            },
            done: view.done,
            size: view.size,
            speed: view.speed,
        });
        Some(views.collect())
    }

    #[cfg(feature = "tool-download")]
    fn download(&self, order: Order) -> Result<(), String> {
        match order {
            Order::Start(url) => self.downloads.start(url, None).map(|_| ()),
            Order::Pause(id) => {
                self.downloads.engine().pause(id);
                Ok(())
            }
            Order::Resume(id) => {
                self.downloads.engine().resume(id);
                Ok(())
            }
        }
    }
}
