//! The screen of this PC on the phone, which can use mouse and keyboard.
//!
//! One WebSocket carries everything. To the phone go pictures of the parts that
//! changed and short JSON messages; back come commands of one line, such as
//! `c 100 200 l 1` for a click. Runs only while [`crate::phone`] allows it.

mod capture;
mod input;
mod socket;

use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex, MutexGuard};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Power::{
    ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IsZoomed, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, ShowWindowAsync,
};

use crate::phone::http::json;
use crate::phone::tls::Wire;
use crate::windows::{self, WindowId};
use capture::{Camera, Place, Seen, Target, Trouble, compress, is_in_front, screens};
use input::Button;
use socket::{BINARY, CLOSE, Message, PONG, TEXT};

pub const PAGE: &str = include_str!("page.html");

/// Between two pictures while something moves, and while nothing does.
const FAST: Duration = Duration::from_millis(33);
const SLOW: Duration = Duration::from_millis(120);
/// The second picture is on its way while the first one is drawn.
const UNANSWERED: u32 = 2;
/// The page says something every ten seconds while it is open.
const SILENCE: Duration = Duration::from_secs(30);
const PICTURE: u8 = 1;
const POINTER: u8 = 2;

struct View {
    target: Target,
    /// 0 fast, 1 balanced, 2 sharp
    quality: u8,
    sent: u32,
    drawn: u32,
    /// Where the last picture was taken.
    place: Place,
    /// Send everything again.
    anew: bool,
    /// The phone did something, so expect a change.
    touched: Instant,
}

struct Session<'a> {
    /// Encrypted in both directions by one piece of state.
    wire: Mutex<&'a mut Wire>,
    /// One message after the other.
    turn: Mutex<()>,
    view: Mutex<View>,
    changed: Condvar,
    is_over: AtomicBool,
}

impl Session<'_> {
    fn send(&self, kind: u8, data: &[u8]) {
        let _turn = self.turn.lock();
        // What the phone says is read between two pieces of a large picture.
        for piece in socket::pack(kind, data).chunks(16 * 1024) {
            let mut wire = self.wire.lock();
            if wire.write_all(piece).is_err() {
                return self.end();
            }
            MutexGuard::unlock_fair(wire);
        }
    }

    /// Everything that has arrived; false when the connection is over.
    fn hear(&self, tcp: &TcpStream, heard: &mut Vec<u8>) -> bool {
        let mut part = [0; 4096];
        let mut wire = self.wire.lock();
        if tcp.set_nonblocking(true).is_err() {
            return false;
        }
        let goes_on = loop {
            match wire.read(&mut part) {
                Ok(0) => break false,
                Ok(count) => heard.extend_from_slice(&part[..count]),
                Err(e) => break e.kind() == ErrorKind::WouldBlock,
            }
            // More than the longest message, and the phone does not wait.
            if heard.len() > 1024 * 1024 {
                break false;
            }
        };
        tcp.set_nonblocking(false).is_ok() && goes_on
    }

    fn tell(&self, name: &str, value: &str) {
        self.send(TEXT, format!("{{\"{name}\":{value}}}").as_bytes());
    }

    fn end(&self) {
        self.is_over.store(true, Ordering::Relaxed);
        self.changed.notify_all();
    }

    fn look_at(&self, target: Target) {
        let mut view = self.view.lock();
        (view.target, view.anew, view.touched) = (target, true, Instant::now());
        self.changed.notify_all();
        drop(view);
        if let Target::Window(window) = target {
            input::bring_to_front(window);
        }
    }

    /// Screens and windows to choose from.
    fn tell_targets(&self) {
        let current = self.view.lock().target;
        let count = screens().len();
        let screens = (0..count).map(|n| {
            format!("{{\"id\":\"s{n}\",\"screen\":{},\"on\":{}}}", n + 1, current == Target::Screen(n))
        });
        let windows = windows::list().into_iter().map(|w| {
            format!(
                "{{\"id\":\"{}\",\"title\":{},\"program\":{},\"on\":{}}}",
                w.id,
                json(&w.title),
                json(&w.program_name()),
                current == Target::Window(w.id)
            )
        });
        let all: Vec<String> = screens.chain(windows).collect();
        self.tell("targets", &format!("[{}]", all.join(",")));
    }
}

/// Answer the request of the page and stay with it until it goes away.
/// `goes_on` ends it from this side, `alive` hears about every sign of life.
pub fn serve(
    wire: &mut Wire,
    key: &str,
    mut heard: Vec<u8>,
    goes_on: &(dyn Fn() -> bool + Sync),
    alive: &dyn Fn(),
) {
    let greeting = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Accept: {}\r\n\r\n",
        socket::accept(key)
    );
    // Small messages must not wait for more.
    let Ok(tcp) = wire.get_ref().stream.try_clone() else { return };
    let _ = tcp.set_nodelay(true);
    let _ = tcp.set_write_timeout(Some(Duration::from_secs(10)));
    let _ = tcp.set_read_timeout(Some(Duration::from_millis(500)));
    if wire.write_all(greeting.as_bytes()).is_err() {
        return;
    }
    let session = Session {
        wire: Mutex::new(wire),
        turn: Mutex::new(()),
        view: Mutex::new(View {
            target: Target::Screen(0),
            quality: 1,
            sent: 0,
            drawn: 0,
            place: Place::default(),
            anew: true,
            touched: Instant::now(),
        }),
        changed: Condvar::new(),
        is_over: AtomicBool::new(false),
    };
    std::thread::scope(|scope| {
        scope.spawn(|| {
            show(&session, goes_on);
            session.end();
            session.send(CLOSE, &[]);
            let _ = tcp.shutdown(std::net::Shutdown::Both);
        });
        session.tell_targets();
        let mut hands = Hands { session: &session, held: Vec::new(), pressed: Vec::new() };
        let mut last = Instant::now();
        // Something may have come along with the request.
        let mut is_new = true;
        'over: while !session.is_over.load(Ordering::Relaxed) {
            if is_new {
                is_new = false;
                let goes_on = session.hear(&tcp, &mut heard);
                loop {
                    match socket::take(&mut heard) {
                        Ok(Some(message)) => {
                            last = Instant::now();
                            match message {
                                Message::Text(line) => {
                                    alive();
                                    hands.obey(&line);
                                }
                                Message::Ping(data) => session.send(PONG, &data),
                                Message::Pong => {}
                            }
                        }
                        Ok(None) if goes_on => break,
                        _ => break 'over,
                    }
                }
            }
            // Windows does not wake a thread that reads when the connection
            // ends on this side, so it only looks whether there is something.
            match tcp.peek(&mut [0]) {
                Ok(0) => break,
                Ok(_) => is_new = true,
                Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                    if last.elapsed() > SILENCE {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        session.end();
    });
}

fn show(session: &Session<'_>, goes_on: &dyn Fn() -> bool) {
    // SAFETY: no preconditions. Ends with this thread.
    unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED) };
    let (mut camera, mut seen) = (Camera::default(), Seen::default());
    let (mut said, mut pointer) = ("", None);
    let mut moved = Instant::now();
    while !session.is_over.load(Ordering::Relaxed) && goes_on() {
        let begun = Instant::now();
        let (target, quality) = {
            let mut view = session.view.lock();
            if view.sent.wrapping_sub(view.drawn) >= UNANSWERED {
                session.changed.wait_for(&mut view, Duration::from_millis(500));
                continue;
            }
            if std::mem::take(&mut view.anew) {
                seen.forget();
            }
            moved = moved.max(view.touched);
            (view.target, view.quality)
        };
        let (widest, rough, sharp) = match quality {
            0 => (1000, 40, 70),
            1 => (1920, 55, 88),
            _ => (3840, 75, 94),
        };
        let shot = camera.take(target, widest);
        let state = match &shot {
            Ok(_) if is_protected() => "admin",
            Ok(_) => "",
            Err(Trouble::Gone) => "gone",
            Err(Trouble::Minimized) => "minimized",
            Err(Trouble::Locked) => "locked",
        };
        if said != state {
            said = state;
            session.tell("note", &json(state));
        }
        let shot = match shot {
            Ok(shot) => shot,
            Err(trouble) => {
                if trouble == Trouble::Gone {
                    session.look_at(Target::Screen(0));
                    session.tell_targets();
                }
                let mut view = session.view.lock();
                session.changed.wait_for(&mut view, Duration::from_millis(400));
                continue;
            }
        };
        let parts = seen.update(shot.pixels, shot.width, shot.height, begun);
        if parts.iter().any(|p| !p.is_sharp) {
            moved = begun;
        }
        let number = {
            let mut view = session.view.lock();
            view.place = shot.place;
            if !parts.is_empty() {
                view.sent = view.sent.wrapping_add(1);
            }
            view.sent
        };
        if !parts.is_empty() {
            let pictures = compress(shot.pixels, shot.width, &parts, rough, sharp);
            let mut data = vec![PICTURE];
            data.extend(number.to_be_bytes());
            for size in [shot.width, shot.height, parts.len()] {
                data.extend((size as u16).to_be_bytes());
            }
            for (part, picture) in parts.iter().zip(&pictures) {
                for size in [part.x, part.y, part.width, part.height] {
                    data.extend((size as u16).to_be_bytes());
                }
                data.extend((picture.len() as u32).to_be_bytes());
                data.extend_from_slice(picture);
            }
            session.send(BINARY, &data);
        }
        let (x, y) = capture::cursor();
        let now = shot.place.part(x, y);
        if pointer != Some(now) {
            pointer = Some(now);
            let (x, y) = now.unwrap_or_default();
            let mut data = vec![POINTER, u8::from(now.is_some())];
            data.extend(x.to_be_bytes());
            data.extend(y.to_be_bytes());
            session.send(BINARY, &data);
        }
        let is_quiet = moved.elapsed() > Duration::from_secs(1) && !seen.is_rough();
        let pause = if is_quiet || shot.is_covered { SLOW } else { FAST };
        if let Some(rest) = pause.checked_sub(begun.elapsed()) {
            let mut view = session.view.lock();
            // A touch ends a long rest, but not the pace.
            if is_quiet {
                session.changed.wait_for(&mut view, rest);
            } else {
                drop(view);
                std::thread::sleep(rest);
            }
        }
    }
}

/// Programs started as administrator ignore the input of others.
fn is_protected() -> bool {
    windows::is_out_of_reach(windows::foreground())
}

/// Does what the phone says, and lets go of everything at the end.
struct Hands<'a> {
    session: &'a Session<'a>,
    held: Vec<u16>,
    pressed: Vec<Button>,
}

impl Drop for Hands<'_> {
    fn drop(&mut self) {
        self.hold(Vec::new());
        for button in std::mem::take(&mut self.pressed) {
            input::press(button, true);
        }
    }
}

impl Hands<'_> {
    fn hold(&mut self, keys: Vec<u16>) {
        for key in self.held.iter().filter(|k| !keys.contains(k)) {
            input::hold(*key, true);
        }
        for key in keys.iter().filter(|k| !self.held.contains(k)) {
            input::hold(*key, false);
        }
        self.held = keys;
    }

    fn point(&self, x: Option<&str>, y: Option<&str>) -> Option<()> {
        let place = self.session.view.lock().place;
        let (x, y) = place.at(x?.parse().ok()?, y?.parse().ok()?);
        input::move_to(x, y);
        Some(())
    }

    /// Input goes to the window in front, so it has to be the right one.
    fn reach(&self) {
        let target = self.session.view.lock().target;
        if let Target::Window(window) = target
            && !is_in_front(window)
        {
            input::bring_to_front(window);
            // Until the program has noticed.
            for _ in 0..10 {
                std::thread::sleep(Duration::from_millis(15));
                if is_in_front(window) {
                    break;
                }
            }
        }
    }

    fn obey(&mut self, line: &str) -> Option<()> {
        let (name, rest) = line.split_once(' ').unwrap_or((line, ""));
        let mut words = rest.split(' ');
        match name {
            // Drawn up to this picture.
            "f" => {
                let mut view = self.session.view.lock();
                view.drawn = rest.parse().ok()?;
                self.session.changed.notify_all();
                return Some(());
            }
            "." => return Some(()),
            _ => {}
        }
        match name {
            "p" => self.point(words.next(), words.next())?,
            "r" => {
                let (dx, dy): (i32, i32) = (words.next()?.parse().ok()?, words.next()?.parse().ok()?);
                let (x, y) = capture::cursor();
                let place = self.session.view.lock().place;
                // Stays on what the phone shows.
                let on = |at: i32, by: i32, start: i32, size: i32| {
                    at.saturating_add(by).clamp(start, start + (size - 1).max(0))
                };
                input::move_to(on(x, dx, place.x, place.width), on(y, dy, place.y, place.height));
            }
            // Click at a place, or `-` where the pointer is.
            "c" => {
                let (x, y) = (words.next()?, words.next()?);
                let button = Button::named(words.next()?)?;
                let times: u8 = words.next()?.parse().ok()?;
                self.reach();
                if x != "-" {
                    self.point(Some(x), Some(y))?;
                    std::thread::sleep(Duration::from_millis(10));
                }
                for _ in 0..times.min(3) {
                    input::press(button, false);
                    input::press(button, true);
                }
            }
            "d" => {
                let button = Button::named(rest)?;
                self.reach();
                if !self.pressed.contains(&button) {
                    self.pressed.push(button);
                    input::press(button, false);
                }
            }
            "u" => {
                let button = Button::named(rest)?;
                if let Some(at) = self.pressed.iter().position(|b| *b == button) {
                    self.pressed.remove(at);
                    input::press(button, true);
                }
            }
            "w" => {
                let mut amount = || words.next()?.parse::<i32>().ok().map(|n| n.clamp(-2400, 2400));
                let (x, y) = (amount()?, amount()?);
                self.reach();
                input::wheel(x, y);
            }
            "t" => {
                self.reach();
                input::write(rest);
            }
            "k" => {
                let keys = input::keys(rest)?;
                self.reach();
                input::strike(&keys);
            }
            "h" => {
                let keys = if rest.is_empty() { Vec::new() } else { input::keys(rest)? };
                self.hold(keys);
            }
            "l" => self.session.tell_targets(),
            "o" => {
                let target = match rest.strip_prefix('s') {
                    Some(number) => Target::Screen(number.parse().ok()?),
                    None => Target::Window(known(rest)?),
                };
                self.session.look_at(target);
                self.session.tell_targets();
            }
            "a" => {
                let (what, window) = (words.next()?, known(words.next()?)?);
                match what {
                    "close" => windows::close(window),
                    "minimize" => arrange(window, SW_MINIMIZE),
                    "size" => {
                        // SAFETY: tolerates stale handles.
                        let is_large = unsafe { IsZoomed(window as HWND) } != 0;
                        arrange(window, if is_large { SW_RESTORE } else { SW_MAXIMIZE });
                    }
                    _ => return None,
                }
                std::thread::sleep(Duration::from_millis(250));
                self.session.tell_targets();
            }
            "q" => {
                let mut view = self.session.view.lock();
                (view.quality, view.anew) = (rest.parse::<u8>().ok()?.min(2), true);
            }
            // What is selected there, for the phone.
            "copy" => {
                self.reach();
                input::strike(&input::keys("ctrl+c")?);
                std::thread::sleep(Duration::from_millis(250));
                let text = windows::clipboard_text().unwrap_or_default();
                self.session.tell("copied", &json(&text));
            }
            _ => return None,
        }
        self.session.view.lock().touched = Instant::now();
        self.session.changed.notify_all();
        Some(())
    }
}

/// Only windows from our own list can be chosen.
fn known(id: &str) -> Option<WindowId> {
    let id: WindowId = id.parse().ok()?;
    windows::list().iter().any(|w| w.id == id).then_some(id)
}

fn arrange(window: WindowId, how: i32) {
    // SAFETY: tolerates stale handles.
    unsafe { ShowWindowAsync(window as HWND, how) };
}
