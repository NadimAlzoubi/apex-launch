//! Exchange files with a phone over the local network, without an app or the
//! internet: this PC serves one web page, and its address is shown as a QR code.
//!
//! The address contains a random secret, and nothing is served without it. The
//! server exists only while [`Phone`] does. The connection is not encrypted.

pub(crate) mod http;
mod serve;

use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use crate::os;
use crate::toolbox::network::adapters;
use crate::toolbox::qr;
use crate::toolbox::{Done, Failure, Picture};

/// Nobody leaves a door open for the whole day by accident.
const OPEN_FOR: Duration = Duration::from_secs(15 * 60);
/// The page asks for news every two seconds while it is open.
const GONE_AFTER: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Received {
    File(PathBuf),
    Text(String),
}

/// What the server threads work with.
pub(crate) struct Shared {
    token: String,
    arabic: bool,
    inbox: PathBuf,
    offered: Mutex<Vec<PathBuf>>,
    text: Mutex<String>,
    received: Mutex<Vec<Received>>,
    /// The last sign of life from the phone.
    seen: Mutex<Option<Instant>>,
    started: Instant,
    stopped: AtomicBool,
    connections: AtomicUsize,
    /// The phone may see and control this PC.
    remote: AtomicBool,
    /// Counts viewers; only the latest one goes on.
    viewer: AtomicUsize,
    is_watched: AtomicBool,
    changed: Box<dyn Fn() + Send + Sync>,
}

impl Shared {
    fn stop(&self, place: SocketAddr) {
        self.stopped.store(true, Ordering::Relaxed);
        // Wake the thread that waits for a connection.
        std::thread::spawn(move || TcpStream::connect_timeout(&place, Duration::from_secs(2)));
    }
}

pub struct Phone {
    shared: Arc<Shared>,
    place: SocketAddr,
    pub address: Ipv4Addr,
    pub url: String,
    pub picture: Picture,
}

/// Addresses of this PC that a phone could reach, the most likely one first.
pub fn addresses() -> Vec<(Ipv4Addr, String)> {
    // Asks Windows which way it would go; nothing is sent.
    let usual = UdpSocket::bind("0.0.0.0:0").and_then(|s| {
        s.connect("192.0.2.1:9")?;
        s.local_addr()
    });
    let usual = usual.ok().map(|a| a.ip());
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
    const CABLE: u32 = 6;
    const WIRELESS: u32 = 71;
    (!matches!(kind, CABLE | WIRELESS), !has_router, !is_usual)
}

/// 16 characters without those that look alike.
fn secret() -> Result<String, String> {
    const LETTERS: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let mut bytes = [0; 16];
    os::random(&mut bytes)?;
    Ok(bytes.iter().map(|b| char::from(LETTERS[usize::from(b % 32)])).collect())
}

impl Phone {
    /// `changed` is called from other threads whenever there is news.
    pub fn start(
        address: Ipv4Addr,
        inbox: PathBuf,
        arabic: bool,
        changed: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let failed = |e: std::io::Error| format!("The connection could not be opened: {e}");
        let listener = TcpListener::bind((address, 0)).map_err(failed)?;
        let place = listener.local_addr().map_err(failed)?;
        let token = secret()?;
        let url = format!("http://{place}/{token}/");
        let picture = qr::encode(&url).ok_or("The address does not fit into a QR code")?;
        let shared = Arc::new(Shared {
            token,
            arabic,
            inbox,
            offered: Mutex::default(),
            text: Mutex::default(),
            received: Mutex::default(),
            seen: Mutex::default(),
            started: Instant::now(),
            stopped: AtomicBool::new(false),
            connections: AtomicUsize::new(0),
            remote: AtomicBool::new(false),
            viewer: AtomicUsize::new(0),
            is_watched: AtomicBool::new(false),
            changed: Box::new(changed),
        });
        let serving = shared.clone();
        std::thread::Builder::new()
            .name("phone".into())
            .spawn(move || serve::listen(&listener, &serving))
            .map_err(failed)?;
        let phone = Self { shared, place, address, url, picture };
        phone.close_when_idle();
        Ok(phone)
    }

    fn close_when_idle(&self) {
        let (shared, place) = (Arc::downgrade(&self.shared), self.place);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(20));
                let Some(shared) = shared.upgrade().filter(|s| !s.stopped.load(Ordering::Relaxed)) else {
                    return;
                };
                if shared.seen.lock().unwrap_or(shared.started).elapsed() > OPEN_FOR {
                    shared.stop(place);
                    (shared.changed)();
                }
            }
        });
    }

    /// Closed by itself, because nobody used it.
    pub fn is_over(&self) -> bool {
        self.shared.stopped.load(Ordering::Relaxed)
    }

    /// Let the phone see the screen and use mouse and keyboard. The code then
    /// leads right there.
    pub fn set_remote(&mut self, allowed: bool) {
        self.shared.remote.store(allowed, Ordering::Relaxed);
        let page = if allowed { "screen" } else { "" };
        let url = format!("http://{}/{}/{page}", self.place, self.shared.token);
        if let Some(picture) = qr::encode(&url) {
            (self.url, self.picture) = (url, picture);
        }
    }

    pub fn is_remote(&self) -> bool {
        self.shared.remote.load(Ordering::Relaxed)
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

    pub fn inbox(&self) -> PathBuf {
        self.shared.inbox.clone()
    }

    /// The page is open on a phone.
    pub fn is_connected(&self) -> bool {
        self.shared.seen.lock().is_some_and(|t| t.elapsed() < GONE_AFTER)
    }
}

impl Drop for Phone {
    fn drop(&mut self) {
        self.shared.stop(self.place);
    }
}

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
    let is_added = run(&[
        "add",
        "rule",
        "name=apex-launch (phone)",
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
