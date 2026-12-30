//! How fast data moves over the connections of this PC, whether or not they
//! lead to the internet. Windows counts the bytes of every network card; the
//! difference between two looks is the speed. Nothing is sent anywhere.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{RecvTimeoutError, Sender, bounded};
use parking_lot::Mutex;
use windows_sys::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;

use crate::os;
use crate::toolbox::network;

/// `InterfaceAndOperStatusFlags`: a real card, not a filter layered on one.
const HARDWARE: u8 = 1;
const FILTER: u8 = 2;
/// Numbers Windows has for kinds of connections.
const WIFI: u32 = 71;
const MOBILE: [u32; 2] = [243, 244];
const BLUETOOTH_MEDIUM: i32 = 10;

const PAUSE: Duration = Duration::from_secs(1);
/// After a longer pause the average would say nothing about now.
const STALE: Duration = Duration::from_secs(4);
/// Seconds shown in the graph.
pub const HISTORY: usize = 120;

pub(crate) struct Card {
    pub id: u64,
    pub name: String,
    pub kind: &'static str,
    /// Bits per second the connection was made for; 0 when unknown.
    pub link: u64,
    pub is_hardware: bool,
    pub received: u64,
    pub sent: u64,
}

/// Every connection that is up. Filters and loopback are left out.
pub(crate) fn cards() -> Vec<Card> {
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    let mut found = Vec::new();
    // Windows has many hidden virtual cards; this lists the visible ones.
    let visible: HashSet<String> = network::adapters().into_iter().map(|a| a.name).collect();
    // SAFETY: on success the table holds NumEntries rows and is freed once.
    unsafe {
        if GetIfTable2(&mut table) != 0 {
            return found;
        }
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
        for row in rows {
            let flags = row.InterfaceAndOperStatusFlags._bitfield;
            let is_hardware = flags & HARDWARE != 0;
            if row.OperStatus != IfOperStatusUp || flags & FILTER != 0 {
                continue;
            }
            let name = os::narrow(&row.Alias);
            if !is_hardware && !visible.contains(&name) {
                continue;
            }
            let kind = match row.Type {
                _ if !is_hardware => "VPN or virtual",
                _ if row.PhysicalMediumType == BLUETOOTH_MEDIUM => "Bluetooth",
                WIFI => "Wi-Fi",
                kind if MOBILE.contains(&kind) => "Mobile network",
                _ => "Cable or USB",
            };
            let link = row.ReceiveLinkSpeed.max(row.TransmitLinkSpeed);
            found.push(Card {
                id: row.InterfaceLuid.Value,
                name,
                kind,
                link: if link == u64::MAX { 0 } else { link },
                is_hardware,
                received: row.InOctets,
                sent: row.OutOctets,
            });
        }
        FreeMibTable(table.cast());
    }
    found.sort_by(|a, b| b.is_hardware.cmp(&a.is_hardware).then_with(|| a.name.cmp(&b.name)));
    found
}

/// One connection. Speeds are bytes per second.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub name: String,
    pub kind: &'static str,
    pub link: u64,
    pub down: f64,
    pub up: f64,
    /// False for a VPN and the like, whose data passes through a real card as
    /// well and would count twice.
    pub is_counted: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Reading {
    pub down: f64,
    pub up: f64,
    pub highest_down: f64,
    pub highest_up: f64,
    /// Bytes since the program was started.
    pub total_down: u64,
    pub total_up: u64,
    pub lines: Vec<Line>,
    /// Download and upload, the newest last.
    pub history: VecDeque<(f64, f64)>,
}

#[derive(Default)]
struct Counter {
    reading: Reading,
    /// What each card had received and sent.
    last: HashMap<u64, (u64, u64)>,
    at: Option<Instant>,
}

impl Counter {
    fn take(&mut self, now: Instant, cards: Vec<Card>) {
        let seconds = self.at.map(|at| now.duration_since(at)).filter(|gap| *gap < STALE);
        let per_second = |bytes: u64| seconds.map_or(0.0, |s| bytes as f64 / s.as_secs_f64().max(0.05));
        let has_hardware = cards.iter().any(|c| c.is_hardware);
        let reading = &mut self.reading;
        (reading.down, reading.up) = (0.0, 0.0);
        reading.lines.clear();
        let mut current = HashMap::new();
        for card in cards {
            // A card that was connected again starts from zero.
            let (received, sent) = self.last.get(&card.id).map_or((0, 0), |(received, sent)| {
                (card.received.saturating_sub(*received), card.sent.saturating_sub(*sent))
            });
            current.insert(card.id, (card.received, card.sent));
            let (down, up) = (per_second(received), per_second(sent));
            let is_counted = card.is_hardware || !has_hardware;
            if is_counted {
                reading.down += down;
                reading.up += up;
                reading.total_down += received;
                reading.total_up += sent;
            }
            reading.lines.push(Line {
                name: card.name,
                kind: card.kind,
                link: card.link,
                down,
                up,
                is_counted,
            });
        }
        if seconds.is_some() {
            reading.highest_down = reading.highest_down.max(reading.down);
            reading.highest_up = reading.highest_up.max(reading.up);
            reading.history.push_back((reading.down, reading.up));
            if reading.history.len() > HISTORY {
                reading.history.pop_front();
            }
        } else {
            reading.history.clear();
        }
        (self.last, self.at) = (current, Some(now));
    }
}

/// Looks once a second, on a thread that exists only while it is active.
pub struct Meter {
    counter: Arc<Mutex<Counter>>,
    wake: Arc<dyn Fn() + Send + Sync>,
    stop: Option<Sender<()>>,
}

impl Meter {
    /// `wake` is called after every look.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        let mut counter = Counter::default();
        counter.take(Instant::now(), cards());
        Self { counter: Arc::new(Mutex::new(counter)), wake: Arc::new(wake), stop: None }
    }

    pub fn set_active(&mut self, active: bool) {
        if !active {
            self.stop = None;
        } else if self.stop.is_none() {
            let (stop, stopped) = bounded::<()>(0);
            let (counter, wake) = (self.counter.clone(), self.wake.clone());
            let started = std::thread::Builder::new().name("speed".into()).spawn(move || {
                loop {
                    let cards = cards();
                    counter.lock().take(Instant::now(), cards);
                    wake();
                    if stopped.recv_timeout(PAUSE) != Err(RecvTimeoutError::Timeout) {
                        break;
                    }
                }
            });
            self.stop = started.ok().map(|_| stop);
        }
    }

    pub fn reading(&self) -> Reading {
        self.counter.lock().reading.clone()
    }
}

/// "1.5 MB/s"
pub fn rate(bytes_per_second: f64) -> String {
    format!("{}/s", os::size(bytes_per_second as u64))
}

/// "12.6 Mbit/s", as internet providers count.
pub fn bits(bits_per_second: f64) -> String {
    let (mut value, mut unit) = (bits_per_second / 1000.0, "kbit/s");
    for next in ["Mbit/s", "Gbit/s"] {
        if value >= 1000.0 {
            (value, unit) = (value / 1000.0, next);
        }
    }
    if value >= 100.0 || value.fract() < 0.05 {
        format!("{value:.0} {unit}")
    } else {
        format!("{value:.1} {unit}")
    }
}

/// A round number at least as large, for the top of the graph.
pub fn ceiling(highest: f64) -> f64 {
    let mut unit = 1024.0;
    loop {
        for step in [10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1024.0, 2048.0, 5120.0] {
            if highest <= step * unit {
                return step * unit;
            }
        }
        unit *= 1024.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(id: u64, is_hardware: bool, received: u64, sent: u64) -> Card {
        Card { id, name: id.to_string(), kind: "Wi-Fi", link: 0, is_hardware, received, sent }
    }

    #[test]
    fn speed_is_the_difference_over_time() {
        let (mut counter, start) = (Counter::default(), Instant::now());
        let after = |seconds| start + Duration::from_secs(seconds);
        // What a card counted before the program started does not matter.
        counter.take(start, vec![card(1, true, 5000, 900), card(2, false, 0, 0)]);
        assert_eq!((counter.reading.down, counter.reading.total_down), (0.0, 0));
        // The VPN runs over the first card.
        counter.take(after(2), vec![card(1, true, 9000, 1000), card(2, false, 3800, 90)]);
        let reading = &counter.reading;
        assert_eq!((reading.down, reading.up), (2000.0, 50.0));
        assert_eq!((reading.lines[1].down, reading.lines[1].is_counted), (1900.0, false));
        // Connected again: counts from zero, and that is not a speed.
        counter.take(after(3), vec![card(1, true, 10, 0)]);
        assert_eq!((counter.reading.down, counter.reading.highest_down), (0.0, 2000.0));
        assert_eq!(counter.reading.history.len(), 2);
        // Hidden for a while: the total goes on, the graph begins again.
        counter.take(after(60), vec![card(1, true, 1010, 0)]);
        let reading = &counter.reading;
        assert_eq!((reading.down, reading.total_down, reading.history.len()), (0.0, 5000, 0));
        // Without a real card, as in some virtual machines, the others count.
        counter.take(after(61), vec![card(2, false, 0, 0)]);
        counter.take(after(62), vec![card(2, false, 700, 0)]);
        assert_eq!(counter.reading.down, 700.0);
        counter.take(after(63), vec![]);
        assert!(counter.reading.lines.is_empty());
    }

    #[test]
    fn the_history_is_limited() {
        let (mut counter, start) = (Counter::default(), Instant::now());
        for second in 0..300 {
            counter.take(start + Duration::from_secs(second), vec![card(1, true, second * 10, 0)]);
        }
        assert_eq!(counter.reading.history.len(), HISTORY);
    }

    #[test]
    fn numbers_are_readable() {
        assert_eq!(rate(1_572_864.0), "1.5 MB/s");
        assert_eq!(
            [0.0, 9_600.0, 54e6, 866.7e6, 1e9, 2.5e9].map(bits),
            ["0 kbit/s", "9.6 kbit/s", "54 Mbit/s", "867 Mbit/s", "1 Gbit/s", "2.5 Gbit/s"]
        );
        assert_eq!(ceiling(0.0), 10.0 * 1024.0);
        assert_eq!(ceiling(3.0 * 1024.0 * 1024.0), 5.0 * 1024.0 * 1024.0);
        assert_eq!(ceiling(6.0 * 1024.0 * 1024.0), 10.0 * 1024.0 * 1024.0);
        assert!(ceiling(9e12) >= 9e12);
    }

    #[test]
    fn the_meter_runs_only_while_active() {
        let (sender, looks) = crossbeam_channel::unbounded();
        let mut meter = Meter::new(move || {
            let _ = sender.send(());
        });
        assert!(looks.is_empty());
        meter.set_active(true);
        looks.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(meter.reading().history.len(), 1);
        meter.set_active(false);
        while Arc::strong_count(&meter.counter) > 1 {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
