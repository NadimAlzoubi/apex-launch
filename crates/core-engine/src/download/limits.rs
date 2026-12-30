//! How many connections the whole program has, and who may use them.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use parking_lot::{Condvar, Mutex};

#[derive(Default)]
struct Table {
    held: HashMap<u64, usize>,
    waiting: HashMap<u64, usize>,
}

impl Table {
    fn held(&self, download: u64) -> usize {
        self.held.get(&download).copied().unwrap_or(0)
    }

    fn total(&self) -> usize {
        self.held.values().sum()
    }

    /// Does another download wait that has at least `less` fewer connections?
    fn poorer(&self, download: u64, less: usize) -> bool {
        let own = self.held(download);
        self.waiting.keys().any(|other| *other != download && self.held(*other) + less <= own)
    }
}

fn less(counts: &mut HashMap<u64, usize>, download: u64) {
    if let Some(count) = counts.get_mut(&download) {
        *count -= 1;
        if *count == 0 {
            counts.remove(&download);
        }
    }
}

/// Shared by all downloads.
pub struct Slots {
    limit: usize,
    table: Mutex<Table>,
    freed: Condvar,
}

/// The right to one connection, given back when dropped.
pub struct Permit {
    slots: Arc<Slots>,
    download: u64,
}

impl Slots {
    pub fn new(limit: usize) -> Arc<Self> {
        Arc::new(Self { limit: limit.max(1), table: Mutex::default(), freed: Condvar::new() })
    }

    /// Wait for a free connection; `None` once `stopped` says so.
    pub fn acquire(self: &Arc<Self>, download: u64, stopped: &dyn Fn() -> bool) -> Option<Permit> {
        let mut table = self.table.lock();
        *table.waiting.entry(download).or_default() += 1;
        let may = loop {
            if stopped() {
                break false;
            }
            if table.total() < self.limit && !table.poorer(download, 1) {
                break true;
            }
            // Gives the lock back while it waits.
            self.freed.wait_for(&mut table, Duration::from_millis(100));
        };
        less(&mut table.waiting, download);
        if may {
            *table.held.entry(download).or_default() += 1;
        }
        drop(table);
        self.freed.notify_all();
        may.then(|| Permit { slots: self.clone(), download })
    }

    #[cfg(test)]
    fn held(&self, download: u64) -> usize {
        self.table.lock().held(download)
    }
}

impl Permit {
    /// Give the connection to a download with clearly fewer ones, if one is
    /// waiting. Decided and done in one step, so that not all connections of
    /// a download leave at once.
    pub fn is_needed_elsewhere(&mut self) -> bool {
        let mut table = self.slots.table.lock();
        let needed = table.total() >= self.slots.limit && table.poorer(self.download, 2);
        if needed {
            less(&mut table.held, self.download);
            // Nothing is left for the drop to give back.
            self.download = u64::MAX;
        }
        drop(table);
        if needed {
            self.slots.freed.notify_all();
        }
        needed
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        if self.download != u64::MAX {
            less(&mut self.slots.table.lock().held, self.download);
            self.slots.freed.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newcomer_gets_a_fair_share() {
        let slots = Slots::new(4);
        let mut rich: Vec<Permit> = (0..4).map(|_| slots.acquire(1, &|| false).unwrap()).collect();
        // Nobody waits, so nobody has to leave; and nobody else gets in.
        assert!(rich.iter_mut().all(|p| !p.is_needed_elsewhere()));
        let tries = std::cell::Cell::new(0);
        assert!(slots.acquire(1, &|| tries.replace(tries.get() + 1) > 0).is_none());

        let threads: Vec<_> = (0..3)
            .map(|_| {
                let slots = slots.clone();
                std::thread::spawn(move || slots.acquire(2, &|| false))
            })
            .collect();
        while slots.table.lock().waiting.get(&2) != Some(&3) {
            std::thread::yield_now();
        }
        let start = std::time::Instant::now();
        while slots.held(2) < 2 {
            rich.retain_mut(|p| !p.is_needed_elsewhere());
            assert!(start.elapsed() < Duration::from_secs(5));
        }
        // Two each; the third one waits until a connection is really free.
        assert_eq!((slots.held(1), rich.len()), (2, 2));
        assert!(rich.iter_mut().all(|p| !p.is_needed_elsewhere()));
        rich.clear();
        let permits: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!((slots.held(1), slots.held(2)), (0, 3));
        drop(permits);
        assert_eq!(slots.table.lock().total(), 0);
    }
}
