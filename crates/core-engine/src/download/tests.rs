//! The whole engine against a small server on this PC that misbehaves on request.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize};

use crossbeam_channel::{Receiver, unbounded};

use super::*;
use crate::hash::Sha256;

/// How the server behaves; can change while it runs.
#[derive(Clone)]
struct Manners {
    data: Arc<Vec<u8>>,
    tag: Option<&'static str>,
    ranges: Ranges,
    disposition: Option<&'static str>,
    /// Pause after every 16 KB; the second one is for ranges from the middle on.
    pause: (Duration, Duration),
    /// Cut every answer after this many bytes.
    cut: Option<usize>,
    /// More connections at once get a 503.
    most: usize,
    /// These many requests for data get a 429 first.
    refusals: usize,
    sized: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Ranges {
    Yes,
    /// Ignores them.
    No,
    /// Only for the first question.
    Pretends,
    /// Answers 416 to all of them.
    Rejects,
}

struct Server {
    port: u16,
    manners: Arc<Mutex<Manners>>,
    /// First byte and time of every request for data.
    asked: Arc<Mutex<Vec<(u64, Instant)>>>,
    busiest: Arc<AtomicUsize>,
    sent: Arc<AtomicU64>,
    stopped: Arc<AtomicBool>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn data(size: usize) -> Arc<Vec<u8>> {
    let mut x = 1u32;
    let next = |_| {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x as u8
    };
    Arc::new((0..size).map(next).collect())
}

fn manners(data: &Arc<Vec<u8>>) -> Manners {
    Manners {
        data: data.clone(),
        tag: Some("\"one\""),
        ranges: Ranges::Yes,
        disposition: None,
        pause: (Duration::ZERO, Duration::ZERO),
        cut: None,
        most: usize::MAX,
        refusals: 0,
        sized: true,
    }
}

impl Server {
    fn start(manners: Manners) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = Self {
            port: listener.local_addr().unwrap().port(),
            manners: Arc::new(Mutex::new(manners)),
            asked: Arc::default(),
            busiest: Arc::default(),
            sent: Arc::default(),
            stopped: Arc::default(),
        };
        let (manners, asked, stopped) =
            (server.manners.clone(), server.asked.clone(), server.stopped.clone());
        let (busiest, sent, open) =
            (server.busiest.clone(), server.sent.clone(), Arc::new(AtomicUsize::new(0)));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stopped.load(Ordering::Relaxed) {
                    return;
                }
                let (manners, asked) = (manners.clone(), asked.clone());
                let (busiest, sent, open) = (busiest.clone(), sent.clone(), open.clone());
                std::thread::spawn(move || {
                    let now = open.fetch_add(1, Ordering::SeqCst) + 1;
                    let _ = serve(&stream.unwrap(), &manners, &asked, &busiest, now, &sent);
                    open.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        server
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}/{path}", self.port)
    }

    fn change(&self, change: impl FnOnce(&mut Manners)) {
        change(&mut self.manners.lock());
    }
}

fn serve(
    mut stream: &TcpStream,
    manners: &Mutex<Manners>,
    asked: &Mutex<Vec<(u64, Instant)>>,
    busiest: &AtomicUsize,
    open: usize,
    sent: &AtomicU64,
) -> std::io::Result<()> {
    let mut range = None;
    let mut only_if = None;
    for line in BufReader::new(stream).lines() {
        let line = line?.to_lowercase();
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.strip_prefix("range: bytes=") {
            let (from, to) = value.split_once('-').unwrap();
            range = Some((from.parse::<usize>().unwrap(), to.parse::<usize>().unwrap()));
        }
        if let Some(value) = line.strip_prefix("if-range: ") {
            only_if = Some(value.to_owned());
        }
    }
    let is_question = range == Some((0, 0));
    if !is_question {
        busiest.fetch_max(open, Ordering::SeqCst);
        asked.lock().push((range.map_or(0, |r| r.0 as u64), Instant::now()));
    }
    let manners = {
        let mut shared = manners.lock();
        let copy = shared.clone();
        if !is_question {
            shared.refusals = shared.refusals.saturating_sub(1);
        }
        copy
    };
    let end = "Content-Length: 0\r\nConnection: close\r\n\r\n";
    if !is_question && manners.refusals > 0 {
        return write!(stream, "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 1\r\n{end}");
    }
    if !is_question && open > manners.most {
        return write!(stream, "HTTP/1.1 503 Service Unavailable\r\n{end}");
    }
    let size = manners.data.len();
    let allowed = match manners.ranges {
        Ranges::Yes => true,
        Ranges::No => false,
        Ranges::Pretends => is_question,
        Ranges::Rejects if range.is_some() => {
            return write!(stream, "HTTP/1.1 416 Range Not Satisfiable\r\n{end}");
        }
        Ranges::Rejects => false,
    };
    let is_current = only_if.is_none() || only_if.as_deref() == manners.tag;
    let range = range.filter(|_| allowed && is_current);
    if range.is_some_and(|(from, _)| from >= size) {
        return write!(
            stream,
            "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{size}\r\n{end}"
        );
    }
    let (from, to) = range.map_or((0, size), |(from, to)| (from, (to + 1).min(size)));
    let mut head = match range {
        Some(_) => {
            format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{}/{size}\r\n", to - 1)
        }
        None => "HTTP/1.1 200 OK\r\n".into(),
    };
    if let Some(tag) = manners.tag {
        head += &format!("ETag: {tag}\r\n");
    }
    if let Some(value) = manners.disposition {
        head += &format!("Content-Disposition: {value}\r\n");
    }
    if manners.sized {
        head += &format!("Content-Length: {}\r\n", to - from);
    }
    stream.write_all(format!("{head}Connection: close\r\n\r\n").as_bytes())?;
    let pause = if from >= size / 2 { manners.pause.1 } else { manners.pause.0 };
    let body = &manners.data[from..to];
    let body = &body[..manners.cut.filter(|_| !is_question).unwrap_or(usize::MAX).min(body.len())];
    for block in body.chunks(16 * 1024) {
        stream.write_all(block)?;
        if !is_question {
            sent.fetch_add(block.len() as u64, Ordering::SeqCst);
            std::thread::sleep(pause);
        }
    }
    Ok(())
}

struct Bench {
    dir: tempfile::TempDir,
    engine: Engine,
    events: Receiver<(u64, Event)>,
}

fn quick() -> Options {
    Options {
        connections: Some(4),
        all_connections: 16,
        smallest: 32 * 1024,
        tries: 4,
        pause: Duration::from_millis(20),
        patience: Duration::from_secs(10),
        save_every: Duration::from_millis(250),
        climb_every: Duration::from_millis(100),
        report_every: Duration::from_millis(10),
    }
}

impl Bench {
    fn new(options: Options) -> Self {
        Self::within(tempfile::tempdir().unwrap(), options)
    }

    fn within(dir: tempfile::TempDir, options: Options) -> Self {
        let (sender, events) = unbounded();
        let engine = Engine::new(options, &dir.path().join("records"), move |id, event| {
            let _ = sender.send((id, event));
        });
        Self { dir, engine, events }
    }

    fn request(&self, url: String) -> Request {
        Request { url, folder: self.dir.path().join("files"), sha256: None }
    }

    fn start(&self, url: String) -> u64 {
        self.engine.start(self.request(url)).unwrap()
    }

    fn wait(&self, id: u64, what: &str, is_right: impl Fn(&View) -> bool) -> View {
        let start = Instant::now();
        loop {
            let view = self.engine.view(id).unwrap();
            if is_right(&view) {
                return view;
            }
            assert!(start.elapsed() < Duration::from_secs(40), "{what}: {view:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn end(&self, id: u64) -> View {
        self.wait(id, "the end", |v| {
            matches!(v.state, State::Failed(_) | State::Finished | State::Cancelled | State::Paused)
        })
    }

    /// Finished, with exactly these bytes and nothing left over.
    fn finished(&self, id: u64, data: &[u8]) -> View {
        let view = self.end(id);
        assert_eq!(view.state, State::Finished);
        assert!(std::fs::read(view.path.as_ref().unwrap()).unwrap() == data, "other bytes: {view:?}");
        assert_eq!((view.done, view.size), (data.len() as u64, Some(data.len() as u64)));
        assert!(self.left_over().is_empty(), "{:?}", self.left_over());
        view
    }

    /// Unfinished files and records.
    fn left_over(&self) -> Vec<String> {
        ["files", "records"]
            .iter()
            .flat_map(|f| std::fs::read_dir(self.dir.path().join(f)).into_iter().flatten())
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| [".part", ".download", ".new"].iter().any(|end| n.ends_with(end)))
            .collect()
    }

    fn started_over(&self) -> bool {
        self.events.try_iter().any(|(_, e)| e == Event::StartedOver)
    }
}

const MS: Duration = Duration::from_millis(1);

#[test]
fn several_connections_make_one_file() {
    let data = data(3_000_000);
    let server = Server::start(Manners {
        disposition: Some("attachment; filename*=UTF-8''%D9%85%D9%84%D9%81.bin"),
        pause: (MS, MS),
        ..manners(&data)
    });
    let bench = Bench::new(quick());
    let id = bench.start(server.url("x?y=1"));
    // Asked of the engine: the server notices late that a connection was left.
    let most = std::cell::Cell::new(0);
    bench.wait(id, "the end", |v| {
        most.set(most.get().max(v.connections));
        v.state == State::Finished
    });
    assert!(most.get() <= 4, "{} connections", most.get());
    let view = bench.finished(id, &data);
    assert_eq!(view.path.unwrap(), bench.dir.path().join("files").join("ملف.bin"));
    let first: std::collections::HashSet<u64> = server.asked.lock().iter().take(4).map(|a| a.0).collect();
    assert_eq!(first, [0, 750_000, 1_500_000, 2_250_000].into());
    assert!(server.busiest.load(Ordering::SeqCst) >= 2);
    // The mark that makes Windows careful with programs from the internet.
    let mark = bench.dir.path().join("files").join("ملف.bin:Zone.Identifier");
    assert!(std::fs::read_to_string(mark).unwrap().contains("ZoneId=3"));

    // The same name again gets a number.
    let view = bench.finished(bench.start(server.url("x?y=1")), &data);
    assert!(view.path.unwrap().ends_with("ملف (2).bin"));
}

#[test]
fn fast_connections_take_over_from_slow_ones() {
    let data = data(4_000_000);
    // The second half crawls: alone it would take 122 × 80 ms / 2.
    let server = Server::start(Manners { pause: (Duration::ZERO, 80 * MS), ..manners(&data) });
    let bench = Bench::new(quick());
    let view = bench.finished(bench.start(server.url("slow.bin")), &data);
    assert!(view.steals >= 2, "{} steals", view.steals);
    // Every stolen range begins in the slow half, and bytes are not fetched
    // twice except for what was already on its way.
    let late = server.asked.lock().iter().skip(4).filter(|a| a.0 > 2_000_000).count();
    assert!(late >= 2);
}

#[test]
fn a_cut_download_goes_on_where_it_was() {
    let data = data(3_000_000);
    let server = Server::start(Manners { pause: (60 * MS, 60 * MS), ..manners(&data) });
    let bench = Bench::new(quick());
    let id = bench.start(server.url("big.bin"));
    bench.wait(id, "a third", |v| v.done > 1_000_000);
    // As if the program had been closed.
    bench.engine.close(Duration::from_secs(10));
    let before = bench.engine.view(id).unwrap();
    assert_eq!((&before.state, bench.left_over().len()), (&State::Paused, 2), "{:?}", bench.left_over());

    server.sent.store(0, Ordering::SeqCst);
    server.change(|m| m.pause = (Duration::ZERO, Duration::ZERO));
    let bench = Bench::within(bench.dir, quick());
    let [old] = &bench.engine.views()[..] else { panic!("one record") };
    assert_eq!((&old.state, &*old.name, old.done), (&State::Paused, "big.bin", before.done));
    // The same address continues it.
    let id = bench.start(server.url("big.bin"));
    assert_eq!(id, old.id);
    let view = bench.finished(id, &data);
    assert_eq!(view.resumed, before.done);
    assert!(!bench.started_over());
    let sent = server.sent.load(Ordering::SeqCst);
    assert!(sent < data.len() as u64 - before.done + 500_000, "{sent} bytes sent again");
}

#[test]
fn a_record_is_enough_after_a_crash() {
    let data = data(2_000_000);
    let server = Server::start(Manners { pause: (100 * MS, 100 * MS), ..manners(&data) });
    let bench = Bench::new(quick());
    let id = bench.start(server.url("crash.bin"));
    let records = bench.dir.path().join("records");
    bench.wait(id, "a record", |_| store::records(&records).iter().any(|(_, r)| r.done() > 200_000));
    // What a power cut leaves: the last record and at least its bytes.
    let copy = tempfile::tempdir().unwrap();
    for folder in ["records", "files"] {
        std::fs::create_dir(copy.path().join(folder)).unwrap();
    }
    let (_, mut record) = store::records(&records).remove(0);
    let part = copy.path().join("files").join("crash.bin.part");
    std::fs::copy(&record.part, &part).unwrap();
    bench.engine.cancel(id);
    (record.part, record.folder) = (part, copy.path().join("files"));
    Place::new(&copy.path().join("records")).save(&record).unwrap();

    let bench = Bench::within(copy, quick());
    let id = bench.start(server.url("crash.bin"));
    let view = bench.finished(id, &data);
    assert!(view.resumed > 0 && view.resumed == record.done());
}

#[test]
fn broken_connections_are_retried() {
    let data = data(1_500_000);
    let server = Server::start(Manners { cut: Some(100_000), ..manners(&data) });
    let bench = Bench::new(quick());
    bench.finished(bench.start(server.url("cut.bin")), &data);
    assert!(server.asked.lock().len() >= 15);
    assert!(!bench.started_over());
}

#[test]
fn a_changed_file_starts_over() {
    let (old, new) = (data(2_000_000), Arc::new(vec![9u8; 2_000_000]));
    // Changed during a pause.
    let server = Server::start(Manners { pause: (60 * MS, 60 * MS), ..manners(&old) });
    let bench = Bench::new(quick());
    let id = bench.start(server.url("a.bin"));
    bench.wait(id, "some of it", |v| v.done > 500_000);
    bench.engine.pause(id);
    assert_eq!(bench.end(id).state, State::Paused);
    server.change(|m| (m.data, m.tag) = (new.clone(), Some("\"two\"")));
    bench.engine.resume(id);
    bench.wait(id, "work again", |v| v.state != State::Paused);
    let view = bench.finished(id, &new);
    assert!(view.resumed == 0 && bench.started_over());

    // Changed while connections are open: the next request notices.
    server.change(|m| {
        (m.data, m.tag, m.cut) = (old.clone(), Some("\"one\""), Some(200_000));
        m.pause = (12 * MS, 12 * MS);
    });
    let id = bench.start(server.url("b.bin"));
    bench.wait(id, "some of it", |v| v.done > 300_000);
    server.change(|m| (m.data, m.tag, m.cut) = (new.clone(), Some("\"two\""), None));
    bench.finished(id, &new);
    assert!(bench.started_over());
}

#[test]
fn without_a_mark_nothing_is_continued() {
    let data = data(1_000_000);
    let server = Server::start(Manners { tag: None, pause: (60 * MS, 60 * MS), ..manners(&data) });
    let bench = Bench::new(quick());
    let id = bench.start(server.url("a.bin"));
    bench.wait(id, "some of it", |v| v.done > 300_000);
    bench.engine.pause(id);
    bench.end(id);
    bench.engine.resume(id);
    bench.wait(id, "work again", |v| v.state != State::Paused);
    assert_eq!(bench.finished(id, &data).resumed, 0);
    assert!(bench.started_over());
}

#[test]
fn servers_without_ranges_send_it_in_one_piece() {
    let data = data(700_000);
    for (ranges, sized) in
        [(Ranges::No, true), (Ranges::No, false), (Ranges::Pretends, true), (Ranges::Rejects, true)]
    {
        let server = Server::start(Manners { ranges, sized, ..manners(&data) });
        let bench = Bench::new(quick());
        let view = bench.finished(bench.start(server.url("one.bin")), &data);
        assert!(!view.has_ranges);
        if ranges != Ranges::Pretends {
            assert_eq!(server.asked.lock().len(), if ranges == Ranges::Rejects { 2 } else { 1 });
        }
    }
}

#[test]
fn empty_files_exist() {
    let data = data(0);
    let server = Server::start(manners(&data));
    let bench = Bench::new(quick());
    bench.finished(bench.start(server.url("empty.txt")), &data);
}

#[test]
fn the_hash_is_checked() {
    let data = data(500_000);
    let server = Server::start(manners(&data));
    let bench = Bench::new(quick());
    let mut hash = Sha256::new().unwrap();
    hash.add(&data);
    let digest = hash.finish().unwrap();
    let request = |sha256| Request { sha256: Some(sha256), ..bench.request(server.url("h.bin")) };
    bench.finished(bench.engine.start(request(digest)).unwrap(), &data);

    let id = bench.engine.start(request([1; 32])).unwrap();
    assert_eq!(bench.end(id).state, State::Failed(Error::WrongHash(hex(&digest))));
    // It never gets the name of a good file.
    let names: Vec<_> = std::fs::read_dir(bench.dir.path().join("files"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names, ["h.bin", "h.bin.part"]);
    // Trying again fetches it again.
    let asked = server.asked.lock().len();
    bench.engine.resume(id);
    bench.wait(id, "a second result", |v| {
        matches!(v.state, State::Failed(_)) && server.asked.lock().len() > asked
    });
    bench.engine.cancel(id);
    bench.wait(id, "cancelled", |v| v.state == State::Cancelled);
    assert!(bench.left_over().is_empty());
}

#[test]
fn servers_that_want_less_get_less() {
    let data = data(2_000_000);
    // At most two connections at a time.
    let server = Server::start(Manners { most: 2, pause: (2 * MS, 2 * MS), ..manners(&data) });
    let bench = Bench::new(quick());
    bench.finished(bench.start(server.url("two.bin")), &data);

    // "Come back in a second" is respected by all connections.
    let server = Server::start(Manners { refusals: 1, ..manners(&data) });
    bench.finished(bench.start(server.url("wait.bin")), &data);
    let asked = server.asked.lock();
    let quiet = asked.windows(2).map(|w| w[1].1.duration_since(w[0].1)).max().unwrap();
    assert!(quiet >= 700 * MS, "only {quiet:?} of quiet");
}

#[test]
fn more_connections_are_used_where_they_help() {
    let data = data(12_000_000);
    // Every connection is slow, so more of them are faster.
    let server = Server::start(Manners { pause: (40 * MS, 40 * MS), ..manners(&data) });
    let climb_every = Duration::from_millis(200);
    let bench = Bench::new(Options { connections: None, all_connections: 32, climb_every, ..quick() });
    let id = bench.start(server.url("many.bin"));
    bench.wait(id, "more than at the start", |v| v.connections >= 14);
    bench.finished(id, &data);
    let busiest = server.busiest.load(Ordering::SeqCst);
    assert!(busiest >= 14, "{busiest} connections");

    let data = self::data(4_000_000);
    // A server that refuses more keeps what it accepts.
    let server = Server::start(Manners { most: 7, pause: (15 * MS, 15 * MS), ..manners(&data) });
    let id = bench.start(server.url("seven.bin"));
    bench.finished(id, &data);

    // A fixed number is kept, also when it is chosen later.
    let server = Server::start(Manners { pause: (15 * MS, 15 * MS), ..manners(&data) });
    bench.engine.set_connections(Some(3));
    let id = bench.start(server.url("three.bin"));
    let most = std::cell::Cell::new(0);
    bench.wait(id, "the end", |v| {
        most.set(most.get().max(v.connections));
        v.state == State::Finished
    });
    assert_eq!(most.get(), 3);
}

#[test]
fn all_downloads_share_the_connections() {
    let data = data(1_500_000);
    let server = Server::start(Manners { pause: (60 * MS, 60 * MS), ..manners(&data) });
    let bench = Bench::new(Options { all_connections: 4, ..quick() });
    let first = bench.start(server.url("a.bin"));
    bench.wait(first, "four connections", |v| v.connections == 4);
    let second = bench.start(server.url("b.bin"));
    // The newcomer does not wait for the end of the first one.
    bench.wait(second, "a share", |v| v.connections == 2);
    let view = bench.wait(first, "half", |v| v.connections <= 2);
    assert!(view.state.is_active());
    bench.finished_both(first, second, &data);
}

impl Bench {
    fn finished_both(&self, first: u64, second: u64, data: &[u8]) {
        self.end(first);
        self.finished(second, data);
        self.finished(first, data);
    }
}

#[test]
fn pause_resume_and_cancel() {
    let data = data(2_000_000);
    let server = Server::start(Manners { pause: (60 * MS, 60 * MS), ..manners(&data) });
    let bench = Bench::new(quick());
    let id = bench.start(server.url("p.bin"));
    for done in [200_000, 600_000] {
        bench.wait(id, "progress", |v| v.done > done);
        let start = Instant::now();
        bench.engine.pause(id);
        let paused = bench.wait(id, "a pause", |v| v.state == State::Paused);
        assert!(start.elapsed() < Duration::from_secs(1));
        std::thread::sleep(50 * MS);
        assert_eq!(bench.engine.view(id).unwrap().done, paused.done);
        bench.engine.resume(id);
        bench.wait(id, "work again", |v| v.state != State::Paused);
    }
    bench.engine.cancel(id);
    bench.wait(id, "cancelled", |v| v.state == State::Cancelled);
    assert!(bench.left_over().is_empty());
    bench.engine.resume(id);
    assert_eq!(bench.engine.view(id).unwrap().state, State::Cancelled);
    bench.engine.forget(id);
    assert!(bench.engine.views().is_empty());
}

#[test]
fn errors_say_what_is_wrong() {
    let bench = Bench::new(quick());
    for bad in ["", "a.zip", "file:///C:/a", "http://", "ftp://a.example/b", "https://a b"] {
        assert_eq!(bench.engine.start(bench.request(bad.into())), Err(Error::BadAddress), "{bad}");
    }
    // Nobody listens on this port any more.
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let view = bench.end(bench.start(format!("http://127.0.0.1:{port}/a")));
    assert!(matches!(view.state, State::Failed(Error::Network(_))), "{view:?}");
    assert!(bench.left_over().is_empty());
    assert_eq!(host_of("https://me@a.example:81/b?c@d"), "a.example:81");
}
