//! `net`: throughput now, and which programs cause it.
//!
//! Exact numbers per program need administrator rights (ETW). Without them,
//! the "other I/O" counter of a process is a good estimate: Windows adds all
//! socket traffic to it. It also counts some local traffic, hence "about".

use std::collections::HashMap;
use std::time::{Duration, Instant};

use windows_sys::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows_sys::Win32::System::Threading::{
    GetProcessIoCounters, IO_COUNTERS, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};

use super::process::{self, choices, identify};
use super::{Ask, Effect, Output, Row, Tone, Tool, network};
use crate::os::{self, Handle};

/// `InterfaceAndOperStatusFlags`: a real card, not a filter layered on one.
const HARDWARE: u8 = 1;
const FILTER: u8 = 2;
const PROGRAMS: usize = 6;

struct Card {
    name: String,
    received: u64,
    sent: u64,
}

fn cards() -> HashMap<u64, Card> {
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    let mut found = HashMap::new();
    // SAFETY: on success the table holds NumEntries rows and is freed once.
    unsafe {
        if GetIfTable2(&mut table) != 0 {
            return found;
        }
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
        for row in rows {
            let flags = row.InterfaceAndOperStatusFlags._bitfield;
            if row.OperStatus == IfOperStatusUp && flags & HARDWARE != 0 && flags & FILTER == 0 {
                let card = Card { name: os::narrow(&row.Alias), received: row.InOctets, sent: row.OutOctets };
                found.insert(row.InterfaceLuid.Value, card);
            }
        }
        FreeMibTable(table.cast());
    }
    found
}

fn io_bytes(pid: u32) -> Option<u64> {
    let mut counters = IO_COUNTERS::default();
    // SAFETY: the handle is checked and closed; writes one IO_COUNTERS.
    unsafe {
        let process = Handle::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid))?;
        (GetProcessIoCounters(process.0, &mut counters) != 0).then_some(counters.OtherTransferCount)
    }
}

struct Sample {
    at: Instant,
    cards: HashMap<u64, Card>,
    /// Bytes and open connections by process.
    programs: HashMap<u32, (Option<u64>, usize)>,
}

impl Sample {
    fn take() -> Self {
        let programs = network::connections().into_iter().map(|(pid, n)| (pid, (io_bytes(pid), n))).collect();
        Self { at: Instant::now(), cards: cards(), programs }
    }
}

#[derive(Default)]
pub struct Net {
    last: Option<Sample>,
}

fn rate(bytes_per_second: f64) -> String {
    format!("{}/s", os::size(bytes_per_second as u64))
}

impl Tool for Net {
    fn run(&mut self, ask: &Ask) -> Output {
        // Older samples would give an average over a pause.
        let before = match self.last.take().filter(|s| s.at.elapsed() < Duration::from_secs(4)) {
            Some(sample) => sample,
            None => {
                let sample = Sample::take();
                std::thread::sleep(Duration::from_millis(400));
                sample
            }
        };
        let now = Sample::take();
        let seconds = now.at.duration_since(before.at).as_secs_f64().max(0.05);
        let per_second = |new: u64, old: u64| new.saturating_sub(old) as f64 / seconds;

        let (mut down, mut up) = (0.0, 0.0);
        let mut card_rows = Vec::new();
        for (id, card) in &now.cards {
            let Some(old) = before.cards.get(id) else { continue };
            let (received, sent) = (per_second(card.received, old.received), per_second(card.sent, old.sent));
            down += received;
            up += sent;
            let total = format!("total ↓ {}  ↑ {}", os::size(card.received), os::size(card.sent));
            card_rows.push(Row::new(format!("{}  ↓ {}  ↑ {}", card.name, rate(received), rate(sent)), total));
        }
        card_rows.sort_by(|a, b| a.title.cmp(&b.title));

        let mut programs: Vec<(f64, usize, u32)> = now
            .programs
            .iter()
            .map(|(pid, (bytes, connections))| {
                let old = before.programs.get(pid).and_then(|(bytes, _)| *bytes);
                (bytes.zip(old).map_or(0.0, |(new, old)| per_second(new, old)), *connections, *pid)
            })
            .filter(|(rate, connections, _)| *rate >= 1024.0 || *connections > 0)
            .collect();
        programs.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
        let names = process::names();
        self.last = Some(now);

        let summary = format!("↓ {}  ↑ {}", rate(down), rate(up));
        let mut rows = card_rows;
        if rows.is_empty() {
            rows.push(Row::new("Not connected to a network", "").tone(Tone::Warning));
        }
        for (bytes, connections, pid) in programs.into_iter().take(PROGRAMS) {
            let name = names.get(&pid).cloned().unwrap_or_else(|| "Unknown".into());
            let plural = if connections == 1 { "" } else { "s" };
            let traffic = if bytes >= 1024.0 { format!("about {} · ", rate(bytes)) } else { String::new() };
            let row =
                Row::new(name.clone(), format!("{traffic}{connections} connection{plural} · PID {pid}"))
                    .enter("Copy PID", Effect::Copy(pid.to_string()));
            rows.push(choices(row, &identify(pid, &name)));
        }
        let wanted = ask.query.to_lowercase();
        rows.retain(|r| r.title.to_lowercase().contains(&wanted));
        Output::rows(rows).status(summary)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toolbox::run_once;

    #[test]
    fn measures_twice_and_keeps_the_last_sample() {
        let mut net = Net::default();
        let output = run_once(&mut net, "", false);
        assert!(output.status.unwrap().contains("/s"));
        assert!(net.last.is_some());
        let start = Instant::now();
        run_once(&mut net, "", false);
        assert!(start.elapsed() < Duration::from_millis(390), "the second run must not wait");
    }
}
