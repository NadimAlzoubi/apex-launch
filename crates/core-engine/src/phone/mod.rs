//! Exchange things with a phone over the local network, without an app or the
//! internet: this PC serves one web page.
//!
//! There are two ways in, and each needs a secret that is part of the address:
//!
//! * a code to scan, which is good only while the page with it is open. Whoever
//!   has it also needs the password, or somebody at the PC who lets them in;
//! * the icon on a phone that the user trusts, in the networks chosen for that.
//!
//! The connection is encrypted, except for the page that leads there.

mod edit;
mod files;
mod firewall;
pub(crate) mod http;
mod network;
mod obstacle;
mod serve;
pub(crate) mod tls;
mod trust;
mod zip;

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{RecvTimeoutError, Sender, bounded};
use parking_lot::Mutex;

use crate::folder::Query;
use crate::os;
use crate::toolbox::network::adapters;
use crate::toolbox::qr;
use crate::toolbox::{Done, Failure, Picture};
pub use network::Network;
pub use obstacle::{Obstacle, obstacles_around, obstacles_here};
pub use trust::{Device, Trust};

/// Nobody leaves a door open for the whole day by accident.
const OPEN_FOR: Duration = Duration::from_secs(15 * 60);
/// The page asks for news every two seconds while it is open.
const GONE_AFTER: Duration = Duration::from_secs(8);
/// Nobody reads a question and answers it faster.
const TOO_SOON: Duration = Duration::from_millis(700);
/// Windows says when a network changes; this is for what it leaves out.
const LOOK_EVERY: Duration = Duration::from_secs(120);
/// Files and folders that a phone can still ask for.
const MOST_FOUND: usize = 200_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Received {
    File(PathBuf),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    Active,
    Paused,
    Finished,
    Failed(String),
}

/// A download on this PC, as the phone shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loading {
    pub id: u64,
    pub name: String,
    pub progress: Progress,
    pub done: u64,
    pub size: Option<u64>,
    /// Bytes per second.
    pub speed: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Order {
    Start(String),
    Pause(u64),
    Resume(u64),
}

/// What was found so far below one folder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Looked {
    pub paths: Vec<PathBuf>,
    pub is_running: bool,
    /// Files and folders looked at.
    pub seen: usize,
    /// Why the folder cannot be read at all.
    pub problem: Option<String>,
}

/// A small picture of a file, four bytes per pixel.
pub struct Thumbnail {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The program around the server. Everything is called from other threads.
pub trait Host: Send + Sync {
    /// There is news: see [`Phone::take_news`], for example.
    fn changed(&self) {}
    /// The user allows phones to search.
    fn may_search(&self) -> bool {
        false
    }
    /// The user allows phones to see every drive and folder.
    fn may_browse(&self) -> bool {
        false
    }
    /// … and to change what is there.
    fn may_change(&self) -> bool {
        false
    }
    /// The user allows phones to see the screen and use mouse and keyboard. It
    /// counts at any moment, so that switching it off ends it.
    fn may_control(&self) -> bool {
        false
    }
    /// Files that fit, the best first.
    fn find(&self, _text: &str, _most: usize) -> Vec<PathBuf> {
        Vec::new()
    }
    /// Look below one folder. Answers soon, and goes on: with `again`, more of
    /// the same question is wanted.
    fn look(&self, _query: Query, _again: bool) -> Result<Looked, String> {
        Err("Not available".into())
    }
    /// The user's own folders: `desktop`, `documents`, `downloads`, `pictures`,
    /// `videos`, `music`.
    fn places(&self) -> Vec<(&'static str, PathBuf)> {
        Vec::new()
    }
    fn thumbnail(&self, _path: &Path) -> Option<Thumbnail> {
        None
    }
    /// Open a file or folder on the screen of this PC.
    fn open(&self, _path: &Path) -> Result<(), String> {
        Err("Not available".into())
    }
    fn has_downloads(&self) -> bool {
        false
    }
    /// The newest first; `None` when this program has no downloads.
    fn downloads(&self) -> Option<Vec<Loading>> {
        None
    }
    fn download(&self, _order: Order) -> Result<(), String> {
        Err("Not available".into())
    }
}

/// What the page on this PC shows, for as long as it is open.
#[derive(Clone)]
pub struct Code {
    pub address: Ipv4Addr,
    pub url: String,
    pub picture: Arc<Picture>,
    #[cfg(test)]
    place: SocketAddr,
    secret: String,
}

/// A phone that wants something, until somebody at the PC answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asking {
    pub name: String,
    /// It wants to be trusted from now on, not only to come in now.
    pub is_lasting: bool,
    /// Digits that the phone shows as well, to tell it from another one.
    pub check: String,
    since: Instant,
    answer: Option<bool>,
}

struct Session {
    code: Code,
    /// The secrets of phones that have shown the one of the code and were let
    /// in: whoever only saw the code has none of them.
    passes: Vec<String>,
    /// Wrong passwords, and refusals at the PC.
    misses: u32,
    /// The last sign of life, or the start.
    used: Instant,
    /// The code is not shown any more: it lets nobody in, but who is in stays.
    is_shut: bool,
    _door: Door,
}

/// Paths that were shown to a phone, by number.
#[derive(Default)]
struct Found {
    last: u64,
    /// With whether it came from the index, which more phones may use.
    paths: HashMap<u64, (Arc<Path>, bool)>,
    numbers: HashMap<Arc<Path>, u64>,
}

impl Found {
    fn number(&mut self, path: &Path, is_indexed: bool) -> u64 {
        if let Some(number) = self.numbers.get(path) {
            if let Some(known) = self.paths.get_mut(number) {
                known.1 |= is_indexed;
            }
            return *number;
        }
        self.last += 1;
        let path: Arc<Path> = path.into();
        self.numbers.insert(path.clone(), self.last);
        self.paths.insert(self.last, (path, is_indexed));
        // Numbers follow each other, so this is the oldest one.
        if let Some(oldest) = self.last.checked_sub(MOST_FOUND as u64)
            && let Some((path, _)) = self.paths.remove(&oldest)
        {
            self.numbers.remove(&path);
        }
        self.last
    }

    fn get(&self, number: u64) -> Option<(Arc<Path>, bool)> {
        self.paths.get(&number).cloned()
    }

    fn is_indexed(&self, path: &Path) -> bool {
        self.numbers.get(path).and_then(|n| self.paths.get(n)).is_some_and(|(_, is_indexed)| *is_indexed)
    }
}

/// The PDF file that is being read on the phone.
#[cfg(feature = "tool-pdf")]
struct OpenPdf {
    path: PathBuf,
    changed: Option<std::time::SystemTime>,
    pages: Arc<crate::desk::pdf::render::Renderer>,
}

/// What the server threads work with.
pub(crate) struct Shared {
    host: Box<dyn Host>,
    trust: Trust,
    arabic: AtomicBool,
    inbox: PathBuf,
    /// Where scanned pages wait for the rest.
    scans: PathBuf,
    session: Mutex<Option<Session>>,
    /// For trusted phones, while one of their networks is there.
    door: Mutex<Option<Door>>,
    /// Why there is no such door although there should be.
    trouble: Mutex<Option<String>>,
    /// The addresses at which it may be used.
    open_at: Mutex<Vec<Ipv4Addr>>,
    offered: Mutex<Vec<PathBuf>>,
    text: Mutex<String>,
    received: Mutex<Vec<Received>>,
    /// How many of them have been announced.
    announced: AtomicUsize,
    found: Mutex<Found>,
    jobs: Mutex<Vec<Arc<files::Job>>>,
    /// What files were like before they were changed from a phone.
    copies: Arc<crate::before::Copies>,
    /// Held while a file is compared and written.
    saving: Mutex<()>,
    #[cfg(feature = "tool-pdf")]
    pdf: Mutex<Option<OpenPdf>>,
    /// The last sign of life from any phone.
    seen: Mutex<Option<Instant>>,
    connections: AtomicUsize,
    identity: tls::Identity,
    /// Why the code was closed, if not by the user.
    closed: Mutex<Option<String>>,
    /// One password after the other.
    entering: Mutex<()>,
    /// Connections that have not shown a secret yet, by where they come from.
    strangers: Mutex<HashMap<IpAddr, usize>>,
    asking: Mutex<Option<Asking>>,
    /// Counts viewers; only the latest one goes on.
    viewer: AtomicUsize,
    is_watched: AtomicBool,
}

/// A port that is listened on, as long as this exists.
struct Door {
    place: SocketAddr,
    stopped: Arc<AtomicBool>,
}

impl Door {
    /// For trusted phones, or for a code with `only` this address. Either way
    /// it listens at every address, so that it survives when one goes and
    /// comes back, and can always be closed. `serve` sorts the connections.
    fn open(shared: &Arc<Shared>, only: Option<Ipv4Addr>, port: u16) -> std::io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))?;
        let place = listener.local_addr()?;
        let stopped = Arc::new(AtomicBool::new(false));
        let (shared, flag) = (shared.clone(), stopped.clone());
        std::thread::Builder::new()
            .name("phone".into())
            .spawn(move || serve::listen(&listener, &shared, &flag, only))?;
        Ok(Self { place, stopped })
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        // Wake the thread that waits for a connection.
        let place = SocketAddr::from((Ipv4Addr::LOCALHOST, self.place.port()));
        std::thread::spawn(move || TcpStream::connect_timeout(&place, Duration::from_secs(2)));
    }
}

impl Shared {
    /// Open or close the door for trusted phones, as the networks are now.
    fn update_door(&self, this: &Arc<Self>) {
        // Held to the end, so that two of these do not get in each other's way.
        let mut door = self.door.lock();
        let addresses = self.trust.open_addresses();
        let is_wanted = !addresses.is_empty();
        *self.open_at.lock() = addresses;
        if !is_wanted {
            *door = None;
            *self.trouble.lock() = None;
        } else if door.is_none() {
            match Door::open(this, None, self.trust.port()) {
                Ok(new) => (*door, *self.trouble.lock()) = (Some(new), None),
                Err(e) => *self.trouble.lock() = Some(format!("Trusted phones cannot connect: {e}")),
            }
        }
    }
}

pub struct Phone {
    shared: Arc<Shared>,
    /// Makes the thread that watches the networks look again.
    ring: Sender<()>,
    is_over: Arc<AtomicBool>,
}

fn is_cable(kind: u32) -> bool {
    kind == 6
}

fn is_wireless(kind: u32) -> bool {
    kind == 71
}

/// The address this PC reaches the internet from.
fn usual_way() -> Option<IpAddr> {
    // Asks Windows which way it would go; nothing is sent.
    let usual = UdpSocket::bind("0.0.0.0:0").and_then(|s| {
        s.connect("192.0.2.1:9")?;
        s.local_addr()
    });
    usual.ok().map(|a| a.ip())
}

/// Addresses of this PC that a phone could reach, the most likely one first.
pub fn addresses() -> Vec<(Ipv4Addr, String)> {
    let usual = usual_way();
    let mut found = Vec::new();
    for adapter in adapters() {
        for (address, _) in &adapter.addresses {
            if let IpAddr::V4(v4) = address
                && !v4.is_link_local()
                && !v4.is_loopback()
            {
                let distance = distance(adapter.kind, !adapter.gateways.is_empty(), usual == Some(*address));
                found.push((distance, *v4, adapter.name.clone()));
            }
        }
    }
    found.sort_by_key(|(distance, ..)| *distance);
    found.into_iter().map(|(_, address, name)| (address, name)).collect()
}

/// Cable and Wi-Fi with a router come first. A VPN takes over the usual way
/// to the internet, but no phone is behind it.
fn distance(kind: u32, has_router: bool, is_usual: bool) -> (bool, bool, bool) {
    (!is_cable(kind) && !is_wireless(kind), !has_router, !is_usual)
}

/// 16 characters without those that look alike.
fn secret() -> Result<String, String> {
    const LETTERS: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let mut bytes = [0; 16];
    os::random(&mut bytes)?;
    Ok(bytes.iter().map(|b| char::from(LETTERS[usize::from(b % 32)])).collect())
}

/// Browsers keep what follows the `#` to themselves. The first page is not
/// encrypted, but it says nothing and leads to the one that is.
fn draw(place: SocketAddr, address: Ipv4Addr, secret: String) -> Result<Code, String> {
    let url = format!("http://{place}/#{secret}");
    let picture = Arc::new(qr::encode(&url).ok_or("The address does not fit into a QR code")?);
    Ok(Code {
        address,
        url,
        picture,
        #[cfg(test)]
        place,
        secret,
    })
}

impl Phone {
    /// Trusted phones can connect from now on; a code is there only after
    /// [`Self::open`].
    pub fn new(inbox: PathBuf, arabic: bool, trust: Trust, host: Box<dyn Host>) -> Result<Self, String> {
        let shared = Arc::new(Shared {
            identity: trust.identity()?,
            closed: Mutex::default(),
            entering: Mutex::default(),
            host,
            trust,
            arabic: AtomicBool::new(arabic),
            inbox,
            scans: std::env::temp_dir().join(format!("rustydash-scan-{}", secret()?)),
            session: Mutex::default(),
            door: Mutex::default(),
            trouble: Mutex::default(),
            open_at: Mutex::default(),
            offered: Mutex::default(),
            text: Mutex::default(),
            received: Mutex::default(),
            announced: AtomicUsize::new(0),
            found: Mutex::default(),
            jobs: Mutex::default(),
            copies: Arc::default(),
            saving: Mutex::default(),
            #[cfg(feature = "tool-pdf")]
            pdf: Mutex::default(),
            seen: Mutex::default(),
            connections: AtomicUsize::new(0),
            strangers: Mutex::default(),
            asking: Mutex::default(),
            viewer: AtomicUsize::new(0),
            is_watched: AtomicBool::new(false),
        });
        let (ring, rung) = bounded(1);
        let is_over = Arc::new(AtomicBool::new(false));
        let (watched, over, wake) = (Arc::downgrade(&shared), is_over.clone(), ring.clone());
        std::thread::Builder::new()
            .name("phone networks".into())
            .spawn(move || {
                let _watch = network::Watch::new(move || {
                    let _ = wake.try_send(());
                });
                while let Some(shared) = watched.upgrade().filter(|_| !over.load(Ordering::Relaxed)) {
                    shared.update_door(&shared);
                    let is_used = shared.trust.is_used();
                    drop(shared);
                    let next =
                        if is_used { rung.recv_timeout(LOOK_EVERY) } else { rung.recv().map_err(Into::into) };
                    if next == Err(RecvTimeoutError::Disconnected) {
                        break;
                    }
                }
            })
            .map_err(|e| format!("The connection could not be opened: {e}"))?;
        Ok(Self { shared, ring, is_over })
    }

    pub fn set_arabic(&self, arabic: bool) {
        self.shared.arabic.store(arabic, Ordering::Relaxed);
    }

    /// Make a new code for one address of this PC. Phones that were let in before
    /// [`Self::leave`] stay, if it is still the same address.
    pub fn open(&self, address: Ipv4Addr) -> Result<(), String> {
        let secret = secret()?;
        *self.shared.closed.lock() = None;
        let is_reused = match &mut *self.shared.session.lock() {
            Some(session) if session.is_shut && session.code.address == address => {
                let place = SocketAddr::from((address, session._door.place.port()));
                session.code = draw(place, address, secret.clone())?;
                (session.is_shut, session.misses, session.used) = (false, 0, Instant::now());
                true
            }
            _ => false,
        };
        if is_reused {
            self.close_when_idle();
            return Ok(());
        }
        let door = Door::open(&self.shared, Some(address), 0)
            .map_err(|e| format!("The connection could not be opened: {e}"))?;
        let code = draw(SocketAddr::from((address, door.place.port())), address, secret)?;
        *self.shared.session.lock() = Some(Session {
            code,
            passes: Vec::new(),
            misses: 0,
            used: Instant::now(),
            is_shut: false,
            _door: door,
        });
        self.close_when_idle();
        Ok(())
    }

    fn close_when_idle(&self) {
        let shared = Arc::downgrade(&self.shared);
        let secret = self.code().map(|c| c.secret);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(20));
                let Some(shared) = shared.upgrade() else { return };
                let mut session = shared.session.lock();
                match &*session {
                    Some(s) if Some(&s.code.secret) != secret.as_ref() => return,
                    Some(s) if s.used.elapsed() > OPEN_FOR => {
                        *session = None;
                        drop(session);
                        shared.host.changed();
                        return;
                    }
                    Some(_) => {}
                    None => return,
                }
            }
        });
    }

    /// The code is not shown any more, and nothing is offered. Trusted phones
    /// stay; others only while they may control this PC, which has to go on
    /// without the page on this PC, until they are away for a while.
    pub fn leave(&self) {
        let goes_on = self.shared.host.may_control();
        {
            let mut session = self.shared.session.lock();
            match &mut *session {
                Some(s) if goes_on && !s.passes.is_empty() => s.is_shut = true,
                _ => *session = None,
            }
        }
        self.shared.offered.lock().clear();
        self.shared.text.lock().clear();
        self.shared.received.lock().clear();
        self.shared.announced.store(0, Ordering::Relaxed);
    }

    /// `None` before [`Self::open`], and when nobody used it for a while.
    pub fn code(&self) -> Option<Code> {
        self.shared.session.lock().as_ref().filter(|s| !s.is_shut).map(|s| s.code.clone())
    }

    /// Why there is no code any more, if not for lack of use.
    pub fn closed(&self) -> Option<String> {
        self.shared.closed.lock().clone()
    }

    /// The phone shows the screen right now.
    pub fn is_watched(&self) -> bool {
        self.shared.is_watched.load(Ordering::Relaxed)
    }

    pub fn offer(&self, files: Vec<PathBuf>) {
        *self.shared.offered.lock() = files;
    }

    pub fn offered(&self) -> Vec<PathBuf> {
        self.shared.offered.lock().clone()
    }

    pub fn set_text(&self, text: &str) {
        text.clone_into(&mut self.shared.text.lock());
    }

    /// Oldest first.
    pub fn received(&self) -> Vec<Received> {
        self.shared.received.lock().clone()
    }

    /// The latest thing that arrived since the last call.
    pub fn take_news(&self) -> Option<Received> {
        let received = self.shared.received.lock();
        let before = self.shared.announced.swap(received.len(), Ordering::Relaxed);
        received.get(before..)?.last().cloned()
    }

    pub fn inbox(&self) -> PathBuf {
        self.shared.inbox.clone()
    }

    /// The page is open on a phone.
    pub fn is_connected(&self) -> bool {
        self.shared.seen.lock().is_some_and(|t| t.elapsed() < GONE_AFTER)
    }

    /// The phone that waits for an answer.
    pub fn asking(&self) -> Option<Asking> {
        self.shared.asking.lock().clone().filter(|a| a.answer.is_none())
    }

    /// Trust the phone that asks, or not. A click that was meant for what was
    /// there a moment ago does not count, and neither does one that may come
    /// from the phone itself, because it controls this PC.
    pub fn answer(&self, yes: bool) {
        let is_watched = self.is_watched();
        if let Some(asking) = &mut *self.shared.asking.lock()
            && asking.since.elapsed() > TOO_SOON
        {
            asking.answer = Some(yes && !is_watched);
        }
    }

    pub fn trust(&self) -> &Trust {
        &self.shared.trust
    }

    /// What phones that are not trusted are asked for; without one, they have to
    /// be let in here. Whoever is connected with the code has to come in again.
    pub fn set_password(&self, password: Option<&str>) -> Result<(), String> {
        self.shared.trust.set_password(password)?;
        let code = self.code();
        *self.shared.session.lock() = None;
        code.map_or(Ok(()), |code| self.open(code.address))
    }

    /// Why trusted phones cannot connect.
    pub fn trouble(&self) -> Option<String> {
        self.shared.trouble.lock().clone()
    }

    /// Whether trusted phones may connect in this network.
    pub fn set_allowed(&self, network: &Network, allowed: bool) -> Result<(), String> {
        self.shared.trust.set_allowed(network, allowed)?;
        self.shared.update_door(&self.shared);
        let _ = self.ring.try_send(());
        Ok(())
    }

    /// The icon on this phone leads nowhere from now on.
    pub fn distrust(&self, device: &Device) -> Result<(), String> {
        self.shared.trust.remove(&device.key)?;
        self.shared.update_door(&self.shared);
        Ok(())
    }
}

impl Drop for Phone {
    fn drop(&mut self) {
        self.is_over.store(true, Ordering::Relaxed);
        let _ = self.ring.try_send(());
        *self.shared.session.lock() = None;
        self.shared.open_at.lock().clear();
        *self.shared.door.lock() = None;
        let _ = std::fs::remove_dir_all(&self.shared.scans);
    }
}

/// The name of our rule in the Windows firewall.
const RULE: &str = "RustyDash (phone)";

/// Let phones through the Windows firewall, for this program and the local
/// network only. Needs administrator rights.
pub fn open_firewall() -> Result<Done, Failure> {
    let program = std::env::current_exe().map_err(|e| Failure::new(e.to_string()))?;
    let program = format!("program={}", program.display());
    let run = |arguments: &[&str]| {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new(os::system_program("netsh.exe"))
            .args(["advfirewall", "firewall"])
            .args(arguments)
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .is_ok_and(|s| s.success())
    };
    if !os::is_elevated() {
        return Err(Failure::windows("The firewall was not changed", 5));
    }
    // Includes the rule that blocks it, left by "Cancel" in Windows' question.
    run(&["delete", "rule", "name=all", "dir=in", &program]);
    // For the program under its old name.
    run(&["delete", "rule", "name=apex-launch (phone)", "dir=in"]);
    let is_added = run(&[
        "add",
        "rule",
        &format!("name={RULE}"),
        "dir=in",
        "action=allow",
        "protocol=TCP",
        "remoteip=localsubnet",
        "profile=any",
        &program,
    ]);
    if is_added {
        Ok(Done { message: "Phones on this network can connect now".into(), then: None })
    } else {
        Err(Failure::new("The firewall was not changed"))
    }
}

#[cfg(test)]
mod tests;
