//! One download from the first question to the finished file.
//!
//! A coordinator thread starts the connections, reports progress and saves
//! records. The connections share a [`Plan`] and leave it alone while they
//! read and write.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};

use super::climb::{Climb, START};
use super::limits::Permit;
use super::net::{Client, Fault, Order};
use super::plan::{Lease, Plan};
use super::probe::{self, Found, Trouble};
use super::store::{Record, Sink};
use super::{Command, Error, Event, Job, MOST_CONNECTIONS, Shared, State, disk, verify};
use crate::os;

/// The speed is an average over this time.
const WINDOW: Duration = Duration::from_secs(3);
const LONGEST_PAUSE: Duration = Duration::from_secs(30);
/// Servers that ask for more get a visit after this time anyway.
const LONGEST_REST: Duration = Duration::from_secs(600);
/// After this long without a refusal, one more connection is tried.
const RECOVERY: Duration = Duration::from_secs(30);
/// How often the server may contradict itself.
const LOOKS: u32 = 4;

/// Why the work ended early.
enum Halt {
    Stopped,
    Failed(Error),
}

impl From<Error> for Halt {
    fn from(error: Error) -> Self {
        Self::Failed(error)
    }
}

/// The thread of a download.
pub fn work(shared: &Arc<Shared>, job: &Job) {
    loop {
        // What is wanted now?
        let command = job.control.lock().command;
        let state = match command {
            Command::Run => match attempt(shared, job) {
                Ok(()) => State::Finished,
                Err(Halt::Failed(error)) => State::Failed(error),
                Err(Halt::Stopped) => State::Paused,
            },
            Command::Pause => State::Paused,
            Command::Cancel => {
                discard(job);
                State::Cancelled
            }
        };
        // Said before the thread counts as gone, so nobody waits for less.
        let is_over = matches!(state, State::Finished | State::Cancelled);
        let is_failure = matches!(state, State::Failed(_));
        {
            let mut control = job.control.lock();
            if is_failure && control.command == Command::Run {
                control.command = Command::Pause;
            }
            // Another command came in the meantime.
            let wants_more = match control.command {
                Command::Run => state == State::Paused,
                Command::Pause => false,
                Command::Cancel => true,
            };
            if wants_more && !is_over {
                continue;
            }
        }
        shared.set_state(job, state);
        let mut control = job.control.lock();
        if !is_over && control.command != Command::Pause {
            continue;
        }
        control.is_alive = false;
        drop(control);
        job.changed.notify_all();
        return;
    }
}

/// Delete everything that is not a finished file.
fn discard(job: &Job) {
    if let Some(record) = job.place.load() {
        let _ = std::fs::remove_file(&record.part);
    }
    job.place.remove();
}

/// Between a half and the whole of the doubled pause, so that connections
/// that failed together do not come back together.
fn pause(first: Duration, tries: u32) -> Duration {
    let full = first.saturating_mul(1 << tries.saturating_sub(1).min(16)).min(LONGEST_PAUSE);
    let mut dice = [0];
    let _ = os::random(&mut dice);
    full.mul_f64(0.5 + f64::from(dice[0]) / 510.0)
}

/// False when the download was stopped meanwhile.
fn sleep(job: &Job, until: Instant) -> bool {
    let mut control = job.control.lock();
    while control.command == Command::Run {
        if job.changed.wait_until(&mut control, until).timed_out() {
            return control.command == Command::Run;
        }
    }
    false
}

fn is_passing(code: u16) -> bool {
    matches!(code, 408 | 425 | 429 | 500 | 502 | 503 | 504)
}

/// Ask about the file, with patience.
fn look(shared: &Shared, job: &Job, client: &Client) -> Result<Found, Halt> {
    let stopped = || job.is_stopped();
    let mut tries = 0;
    loop {
        shared.set_state(job, State::Looking);
        // Asking is a connection like any other.
        let permit = shared.slots.acquire(job.id, &stopped).ok_or(Halt::Stopped)?;
        let result = probe::probe(client, &job.request.url, &stopped);
        drop(permit);
        let (error, wait) = match result {
            Ok(found) => return Ok(found),
            Err(Trouble::Net(Fault::Stopped)) => return Err(Halt::Stopped),
            Err(Trouble::Net(Fault::Untrusted(why))) => return Err(Error::Untrusted(why).into()),
            Err(Trouble::Net(Fault::Broken(why))) => (Error::Network(why), None),
            Err(Trouble::Status { code, wait }) if is_passing(code) => (Error::Refused(code), wait),
            Err(Trouble::Status { code, .. }) => return Err(Error::Refused(code).into()),
        };
        tries += 1;
        if tries >= shared.options.tries.min(LOOKS) {
            return Err(error.into());
        }
        let wait = wait.map_or_else(|| pause(shared.options.pause, tries), Duration::from_secs);
        let until = Instant::now() + wait.min(LONGEST_REST);
        shared.set_state(job, State::Waiting(until));
        if !sleep(job, until) {
            return Err(Halt::Stopped);
        }
    }
}

/// The unfinished file to go on with: the old one if it certainly belongs to
/// the same file on the server, else a new one.
fn prepare(shared: &Shared, job: &Job, found: &Found) -> Result<(Record, Sink), Halt> {
    let old = job.place.load();
    if let Some(record) = &old {
        let is_same = found.has_ranges && found.identity.is_same(&record.identity) && record.has_part();
        if is_same && let Ok(sink) = Sink::open(&record.part) {
            let mut view = job.view.lock();
            view.resumed = record.done();
            return Ok((record.clone(), sink));
        }
        discard(job);
        // Without a size it always starts again; that is no news.
        if record.done() > 0 {
            (shared.notify)(job.id, Event::StartedOver);
        }
    }
    let size = found.identity.size;
    let folder = &job.request.folder;
    std::fs::create_dir_all(folder).map_err(|e| disk(&e))?;
    let needed = size.unwrap_or(0);
    if needed > os::free_bytes(folder) {
        return Err(Error::NoRoom(needed).into());
    }
    let (part, sink) = Sink::create(folder, &found.name, size).map_err(|e| disk(&e))?;
    let end = size.unwrap_or(u64::MAX);
    let record = Record {
        url: job.request.url.clone(),
        name: found.name.clone(),
        folder: folder.clone(),
        part,
        identity: found.identity.clone(),
        missing: if end == 0 { Vec::new() } else { vec![(0, end)] },
        sha256: job.request.sha256,
    };
    if let Err(error) = job.place.save(&record) {
        drop(sink);
        let _ = std::fs::remove_file(&record.part);
        return Err(disk(&error).into());
    }
    job.view.lock().resumed = 0;
    Ok((record, sink))
}

fn attempt(shared: &Arc<Shared>, job: &Job) -> Result<(), Halt> {
    if std::mem::take(&mut job.control.lock().is_spoiled) {
        discard(job);
    }
    let client = shared.client().map_err(|fault| match fault {
        Fault::Untrusted(why) | Fault::Broken(why) => Halt::Failed(Error::Network(why)),
        Fault::Stopped => Halt::Stopped,
    })?;
    let mut looks = 0;
    let mut refuses_ranges = false;
    let record = loop {
        let mut found = look(shared, job, &client)?;
        found.has_ranges &= !refuses_ranges;
        let (mut record, sink) = prepare(shared, job, &found)?;
        {
            let mut view = job.view.lock();
            view.name.clone_from(&record.name);
            view.path = Some(record.part.clone());
            view.size = found.identity.size;
            view.has_ranges = found.has_ranges;
            view.done = record.done();
        }
        let before = record.done();
        let end = round(shared, job, &client, &found, &mut record, &sink);
        match end {
            End::Complete => break record,
            End::Stopped => return Err(Halt::Stopped),
            End::Failed(error) => return Err(error.into()),
            End::Changed => looks += 1,
            End::NoRanges => {
                refuses_ranges = true;
                looks += 1;
            }
            // An address that expired after a long time is no contradiction.
            End::Gone(_) if record.done() > before => looks = 1,
            End::Gone(code) => {
                looks += 1;
                if looks >= LOOKS {
                    return Err(Error::Refused(code).into());
                }
            }
        }
        if looks >= LOOKS {
            return Err(Error::KeepsChanging.into());
        }
    };
    if let Some(wanted) = job.request.sha256 {
        shared.set_state(job, State::Verifying);
        let mut told = Instant::now();
        let mut report = |checked| {
            job.view.lock().checked = checked;
            if told.elapsed() >= shared.options.report_every {
                told = Instant::now();
                (shared.notify)(job.id, Event::Progress);
            }
        };
        let digest = verify::sha256(&record.part, &mut report, &|| job.is_stopped()).map_err(|e| disk(&e))?;
        let digest = digest.ok_or(Halt::Stopped)?;
        if digest != wanted {
            job.control.lock().is_spoiled = true;
            return Err(Error::WrongHash(verify::hex(&digest)).into());
        }
    }
    let path = super::finish(&record.part, &record.folder, &record.name)?;
    job.place.remove();
    job.view.lock().path = Some(path);
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum End {
    Complete,
    Stopped,
    Failed(Error),
    /// Another file than at the beginning.
    Changed,
    /// It promised ranges and then sent the whole file.
    NoRanges,
    /// This address does not work any more; the original one may lead further.
    Gone(u16),
}

/// What the connections of one download share.
struct Round<'a> {
    shared: &'a Shared,
    job: &'a Job,
    client: &'a Client,
    found: &'a Found,
    sink: &'a Sink,
    board: Mutex<Board>,
    /// Signalled when there may be work, or none at all any more.
    news: Condvar,
    stop: AtomicBool,
}

struct Board {
    plan: Plan,
    end: Option<End>,
    /// Connections the server seems to accept.
    accepted: usize,
    /// Connections that would be worth it.
    climb: Climb,
    refused: Instant,
    /// The server wants to be left alone until then.
    rest: Option<Instant>,
    /// Connections that wait before their next try, and until when.
    sleeping: Vec<Option<Instant>>,
}

/// How one request ended.
enum Fetched {
    /// Nothing is left for this connection there.
    Done,
    /// Another download needs the connection more.
    Yielded,
    /// Fewer connections are better. The part was given back already.
    Surplus,
    Broken(String),
    Busy(u16, Option<u64>),
    End(End),
}

impl Round<'_> {
    /// Also asks the job itself: the coordinator may be busy with a slow disk.
    fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed) || self.job.is_stopped()
    }

    fn end(&self, end: End) {
        {
            // Under the lock, or somebody who is about to wait would miss it.
            let mut board = self.board.lock();
            board.end.get_or_insert(end);
            self.stop.store(true, Ordering::Relaxed);
        }
        self.news.notify_all();
    }

    /// Wait for news, at most until then. The lock is free meanwhile.
    fn wait(&self, until: Instant) {
        let mut board = self.board.lock();
        if !self.is_stopped() {
            self.news.wait_until(&mut board, until);
        }
    }

    /// One connection, until there is nothing left to do.
    fn connect(&self, number: usize) {
        let options = &self.shared.options;
        let mut tries = 0;
        let mut seen = 0;
        while !self.is_stopped() {
            let now = Instant::now();
            let (rest, may) = {
                let board = self.board.lock();
                if board.plan.is_complete() {
                    drop(board);
                    return self.end(End::Complete);
                }
                let has_room = board.plan.active() < board.accepted;
                (board.rest.filter(|r| *r > now), has_room && board.plan.has_work(now))
            };
            if rest.is_some() || !may {
                // Work may come back from a connection that fails, or stalls.
                self.wait(rest.unwrap_or(now + options.report_every));
                continue;
            }
            let Some(permit) = self.shared.slots.acquire(self.job.id, &|| self.is_stopped()) else { return };
            let lease = {
                let mut board = self.board.lock();
                let has_room = board.plan.active() < board.accepted;
                if has_room { board.plan.take(Instant::now()) } else { None }
            };
            let Some(lease) = lease else { continue };
            let fetched = self.fetch(lease, permit);
            let (problem, wait) = {
                let mut board = self.board.lock();
                if matches!(fetched, Fetched::Surplus) {
                    continue;
                }
                board.plan.release(lease.part);
                if !self.found.has_ranges && !board.plan.is_complete() {
                    board.plan.restart();
                }
                match fetched {
                    Fetched::Done | Fetched::Yielded | Fetched::Surplus => {
                        tries = 0;
                        continue;
                    }
                    Fetched::End(end) => {
                        drop(board);
                        return self.end(end);
                    }
                    Fetched::Broken(why) => (Error::Network(why), None),
                    Fetched::Busy(code, wait) => {
                        // One connection fewer, and quiet for as long as it asks.
                        board.accepted = board.plan.active().max(1);
                        board.refused = Instant::now();
                        let (accepted, refused) = (board.accepted, board.refused);
                        board.climb.refused(accepted, refused);
                        let wait = wait.map(|s| Duration::from_secs(s).min(LONGEST_REST));
                        (Error::Refused(code), wait)
                    }
                }
            };
            // As long as anybody gets somewhere, nothing is lost.
            let confirmed = self.board.lock().plan.confirmed();
            tries = if self.found.has_ranges && confirmed != seen { 1 } else { tries + 1 };
            seen = confirmed;
            if tries >= options.tries {
                return self.end(End::Failed(problem));
            }
            let now = Instant::now();
            let until = now + wait.unwrap_or_else(|| pause(options.pause, tries));
            {
                let mut board = self.board.lock();
                if wait.is_some() {
                    board.rest = Some(until.max(board.rest.unwrap_or(until)));
                }
                board.sleeping[number] = Some(until);
            }
            // The part it gave back can be taken by another one at once.
            self.news.notify_all();
            while !self.is_stopped() && Instant::now() < until {
                self.wait(until);
            }
            self.board.lock().sleeping[number] = None;
        }
    }

    /// Fetch the bytes of a lease as far as they are still its own.
    fn fetch(&self, lease: Lease, mut permit: Permit) -> Fetched {
        let (found, stopped) = (self.found, || self.is_stopped());
        let broken = |fault| match fault {
            Fault::Stopped => Fetched::Done,
            Fault::Untrusted(why) => Fetched::End(End::Failed(Error::Untrusted(why))),
            Fault::Broken(why) => Fetched::Broken(why),
        };
        let order = Order {
            url: &found.url,
            range: found.has_ranges.then_some((lease.from, lease.to)),
            only_if: found.identity.mark(),
        };
        let mut reply = match self.client.open(order, &stopped) {
            Ok(reply) => reply,
            Err(fault) => return broken(fault),
        };
        let is_same = found.identity.agrees(&probe::identity_of(&reply));
        match reply.status {
            206 if found.has_ranges && is_same && probe::first_byte(&reply) == Some(lease.from) => {}
            200 if !found.has_ranges && is_same => {}
            200 if is_same => return Fetched::End(End::NoRanges),
            200 | 206 | 416 => return Fetched::End(End::Changed),
            code if is_passing(code) => return Fetched::Busy(code, probe::retry_after(&reply)),
            code => return Fetched::End(End::Gone(code)),
        }
        let mut position = lease.from;
        let mut block = Vec::new();
        loop {
            if let Err(fault) = reply.read(&mut block, &stopped) {
                return broken(fault);
            }
            if block.is_empty() {
                if found.identity.size.is_none() {
                    self.board.lock().plan.close();
                    return Fetched::Done;
                }
                return Fetched::Broken("The server ended the connection early".into());
            }
            let claim = self.board.lock().plan.claim(lease.part, block.len(), Instant::now());
            if let Err(error) = self.sink.write(position, &block[..claim.allowed]) {
                return Fetched::End(End::Failed(disk(&error)));
            }
            position += claim.allowed as u64;
            {
                let mut board = self.board.lock();
                board.plan.confirm(lease.part);
                // In one step with giving it back, so that not all of them leave.
                if found.has_ranges && !claim.last && board.plan.active() > board.climb.count {
                    board.plan.release(lease.part);
                    return Fetched::Surplus;
                }
            }
            if claim.last {
                return Fetched::Done;
            }
            // Without ranges, leaving would mean starting again.
            if found.has_ranges && permit.is_needed_elsewhere() {
                return Fetched::Yielded;
            }
        }
    }

    /// Data first, then the record that relies on it.
    fn save(&self, record: &mut Record) -> std::io::Result<()> {
        let missing = self.board.lock().plan.missing();
        if missing == record.missing {
            return Ok(());
        }
        self.sink.sync()?;
        record.missing = missing;
        self.job.place.save(record)
    }

    /// Watch, report and save until the work ends.
    /// `connect` adds a connection.
    fn coordinate(&self, record: &mut Record, connect: &dyn Fn(usize)) {
        let mut threads = self.board.lock().sleeping.len();
        let mut history = VecDeque::new();
        let mut saved = Instant::now();
        while !self.is_stopped() {
            self.wait(Instant::now() + self.shared.options.report_every);
            let now = Instant::now();
            let state = {
                let mut board = self.board.lock();
                let (done, active) = (board.plan.confirmed(), board.plan.active());
                let before = board.climb.count;
                let is_full = active >= before && board.accepted >= before;
                board.climb.tick(done, is_full, now);
                let most = board.climb.count;
                if most != before {
                    board.accepted = most;
                }
                board.sleeping.resize(threads.max(most), None);
                if board.accepted < most && now.duration_since(board.refused) >= RECOVERY {
                    board.accepted += 1;
                    board.refused = now;
                }
                // Nobody works, and somebody waits for a better time.
                let rest = board.rest.filter(|r| *r > now);
                let next = rest.or_else(|| board.sleeping.iter().flatten().min().copied());
                next.filter(|_| board.plan.active() == 0).map_or(State::Running, State::Waiting)
            };
            let wanted = self.board.lock().sleeping.len();
            (threads..wanted).for_each(connect);
            threads = wanted;
            self.shared.set_state(self.job, state);
            self.show(&mut history, now);
            (self.shared.notify)(self.job.id, Event::Progress);
            if saved.elapsed() >= self.shared.options.save_every && self.found.has_ranges {
                if let Err(error) = self.save(record) {
                    return self.end(End::Failed(disk(&error)));
                }
                saved = Instant::now();
            }
        }
        // Wakes those that wait. An end that is known already stays.
        self.end(End::Stopped);
    }

    fn show(&self, history: &mut VecDeque<(Instant, u64)>, now: Instant) {
        let (done, connections, segments, steals) = {
            let board = self.board.lock();
            let plan = &board.plan;
            (plan.confirmed(), plan.active(), plan.segments(), plan.steals)
        };
        // Starting again is not a negative speed.
        if history.back().is_some_and(|(_, last)| *last > done) {
            history.clear();
        }
        history.push_back((now, done));
        while history.len() > 2 && now.duration_since(history[0].0) > WINDOW {
            history.pop_front();
        }
        let (since, first) = history[0];
        let seconds = now.duration_since(since).as_secs_f64();
        let mut view = self.job.view.lock();
        view.speed = if seconds > 0.0 { ((done - first) as f64 / seconds) as u64 } else { 0 };
        (view.done, view.connections, view.segments, view.steals) = (done, connections, segments, steals);
    }
}

/// Fetch what is missing, over several connections if possible.
fn round(
    shared: &Shared,
    job: &Job,
    client: &Client,
    found: &Found,
    record: &mut Record,
    sink: &Sink,
) -> End {
    let options = &shared.options;
    let now = Instant::now();
    let size = found.identity.size.unwrap_or(u64::MAX);
    let climb = match *shared.connections.lock() {
        _ if !found.has_ranges => Climb::fixed(1, now),
        Some(count) => Climb::fixed(count.clamp(1, MOST_CONNECTIONS), now),
        None => Climb::automatic(START, MOST_CONNECTIONS, options.climb_every, now),
    };
    let most = climb.count;
    let plan = Plan::new(size, &record.missing, most, options.smallest, now);
    // A small file is not worth many connections.
    let threads = most.min(plan.segments().len()).max(1);
    let round = Round {
        shared,
        job,
        client,
        found,
        sink,
        board: Mutex::new(Board {
            plan,
            end: None,
            accepted: most,
            climb,
            refused: now,
            rest: None,
            sleeping: vec![None; threads],
        }),
        news: Condvar::new(),
        stop: AtomicBool::new(false),
    };
    std::thread::scope(|scope| {
        let round = &round;
        let connect = |number| {
            scope.spawn(move || round.connect(number));
        };
        (0..threads).for_each(connect);
        round.coordinate(record, &connect);
    });
    let end = round.board.lock().end.clone().unwrap_or(End::Stopped);
    round.show(&mut VecDeque::new(), Instant::now());
    let saved = match end {
        End::Complete if found.identity.size.is_none() => {
            let done = round.board.lock().plan.confirmed();
            job.view.lock().size = Some(done);
            sink.cut(done)
        }
        _ if found.has_ranges || end == End::Complete => round.save(record),
        _ => Ok(()),
    };
    match saved {
        Err(error) if !matches!(end, End::Failed(_)) => End::Failed(disk(&error)),
        _ => end,
    }
}
