//! Which connection fetches which bytes. Pure bookkeeping: no network, no disk
//! and no clock of its own, so every rule can be tested on its own.
//!
//! Every part runs `start ≤ confirmed ≤ claimed ≤ end`:
//! - before writing, a connection *claims* the bytes it holds;
//! - after writing, it *confirms* them;
//! - whoever has nothing left takes only from `claimed..end`.
//!
//! So no byte is ever written by two connections, and what is saved as
//! complete has really been written.

use std::time::{Duration, Instant};

/// A connection that brought nothing for this long loses its whole rest.
const STALLED: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
struct Part {
    start: u64,
    confirmed: u64,
    claimed: u64,
    end: u64,
    busy: bool,
    moved: Instant,
}

impl Part {
    fn rest(&self) -> u64 {
        self.end - self.claimed
    }
}

/// Permission to fetch `from..to`. The end may come closer meanwhile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lease {
    pub part: usize,
    pub from: u64,
    pub to: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Claim {
    /// How many of the bytes may be written.
    pub allowed: usize,
    /// Nothing is left to do in this part.
    pub last: bool,
}

/// For drawing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Segment {
    pub start: u64,
    pub done: u64,
    pub end: u64,
    pub busy: bool,
}

pub struct Plan {
    parts: Vec<Part>,
    /// Outside of the missing ranges, so already there at the beginning.
    before: u64,
    /// Smaller pieces are not worth another connection.
    smallest: u64,
    pub steals: usize,
}

impl Plan {
    /// Share out the missing ranges of a file of `size` bytes.
    pub fn new(size: u64, missing: &[(u64, u64)], connections: usize, smallest: u64, now: Instant) -> Self {
        let smallest = smallest.max(1);
        let total: u64 = missing.iter().map(|(from, to)| to - from).sum();
        let connections = connections.max(1) as u64;
        let piece = (total / connections).max(smallest);
        let mut parts = Vec::new();
        for &(from, to) in missing {
            let count = ((to - from) / piece).clamp(1, connections);
            let length = (to - from).div_ceil(count).max(1);
            let mut start = from;
            while start < to {
                let end = to.min(start.saturating_add(length));
                parts.push(Part { start, confirmed: start, claimed: start, end, busy: false, moved: now });
                start = end;
            }
        }
        Self { parts, before: size - total, smallest, steals: 0 }
    }

    pub fn active(&self) -> usize {
        self.parts.iter().filter(|p| p.busy).count()
    }

    pub fn is_complete(&self) -> bool {
        self.parts.iter().all(|p| p.confirmed == p.end)
    }

    pub fn confirmed(&self) -> u64 {
        self.before + self.parts.iter().map(|p| p.confirmed - p.start).sum::<u64>()
    }

    /// Whose rest to take, and where to cut it.
    fn victim(&self, now: Instant) -> Option<(usize, u64)> {
        let (index, part) =
            self.parts.iter().enumerate().filter(|(_, p)| p.busy && p.rest() > 0).max_by_key(|(_, p)| {
                // Waiting for a dead connection costs more than a long range.
                (now.duration_since(p.moved) >= STALLED, p.rest())
            })?;
        if now.duration_since(part.moved) >= STALLED {
            Some((index, part.claimed))
        } else if part.rest() / 2 >= self.smallest {
            Some((index, part.claimed + part.rest().div_ceil(2)))
        } else {
            None
        }
    }

    fn waiting(&self) -> Option<usize> {
        let free = self.parts.iter().enumerate().filter(|(_, p)| !p.busy && p.rest() > 0);
        free.max_by_key(|(_, p)| p.rest()).map(|(index, _)| index)
    }

    pub fn has_work(&self, now: Instant) -> bool {
        self.waiting().is_some() || self.victim(now).is_some()
    }

    /// Work for a connection: a part that nobody fetches, or else a share of
    /// the longest rest of another connection.
    pub fn take(&mut self, now: Instant) -> Option<Lease> {
        let part = match self.waiting() {
            Some(part) => part,
            None => {
                let (victim, cut) = self.victim(now)?;
                let end = std::mem::replace(&mut self.parts[victim].end, cut);
                self.parts.push(Part {
                    start: cut,
                    confirmed: cut,
                    claimed: cut,
                    end,
                    busy: false,
                    moved: now,
                });
                self.steals += 1;
                self.parts.len() - 1
            }
        };
        let taken = &mut self.parts[part];
        taken.busy = true;
        taken.moved = now;
        Some(Lease { part, from: taken.claimed, to: taken.end })
    }

    /// Reserve the next `count` bytes of a part, as far as they still belong to it.
    pub fn claim(&mut self, part: usize, count: usize, now: Instant) -> Claim {
        let part = &mut self.parts[part];
        let allowed = part.rest().min(count as u64);
        part.claimed += allowed;
        part.moved = now;
        Claim { allowed: allowed as usize, last: part.rest() == 0 }
    }

    /// Everything claimed is on its way to the disk; nothing is in between.
    pub fn confirm(&mut self, part: usize) {
        let part = &mut self.parts[part];
        part.confirmed = part.claimed;
    }

    /// The connection is done with the part, finished or not.
    pub fn release(&mut self, part: usize) {
        let part = &mut self.parts[part];
        part.busy = false;
        // Claimed but never written: somebody has to fetch it again.
        part.claimed = part.confirmed;
    }

    /// Without ranges there is no way to go on in the middle.
    pub fn restart(&mut self) {
        for part in &mut self.parts {
            (part.confirmed, part.claimed) = (part.start, part.start);
        }
    }

    /// The end of a file of unknown size was reached.
    pub fn close(&mut self) {
        for part in &mut self.parts {
            part.end = part.confirmed;
        }
    }

    /// The ranges that are not confirmed, in order and joined.
    pub fn missing(&self) -> Vec<(u64, u64)> {
        let mut ranges: Vec<_> =
            self.parts.iter().filter(|p| p.confirmed < p.end).map(|p| (p.confirmed, p.end)).collect();
        ranges.sort_unstable();
        let mut joined: Vec<(u64, u64)> = Vec::new();
        for (from, to) in ranges {
            match joined.last_mut() {
                Some(last) if last.1 == from => last.1 = to,
                _ => joined.push((from, to)),
            }
        }
        joined
    }

    pub fn segments(&self) -> Vec<Segment> {
        let mut all: Vec<_> = self
            .parts
            .iter()
            .filter(|p| p.end > p.start)
            .map(|p| Segment { start: p.start, done: p.confirmed, end: p.end, busy: p.busy })
            .collect();
        all.sort_unstable_by_key(|s| s.start);
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_are_even_and_not_too_small() {
        let now = Instant::now();
        let plan = Plan::new(1000, &[(0, 1000)], 4, 10, now);
        assert_eq!(plan.missing(), [(0, 1000)]);
        assert_eq!(plan.segments().iter().map(|s| s.end - s.start).collect::<Vec<_>>(), [250; 4]);
        // Also when the size does not divide evenly.
        assert_eq!(Plan::new(1000, &[(0, 1000)], 6, 10, now).segments().len(), 6);
        assert_eq!(Plan::new(1000, &[(0, 1000)], 4, 600, now).segments().len(), 1);
        assert!(Plan::new(0, &[], 4, 10, now).is_complete());
        // What was there before counts.
        let plan = Plan::new(1000, &[(100, 200), (900, 1000)], 4, 10, now);
        assert_eq!((plan.confirmed(), plan.missing()), (800, vec![(100, 200), (900, 1000)]));
    }

    #[test]
    fn half_of_the_longest_rest_is_stolen() {
        let now = Instant::now();
        let mut plan = Plan::new(1000, &[(0, 1000)], 2, 50, now);
        let (first, second) = (plan.take(now).unwrap(), plan.take(now).unwrap());
        assert_eq!((first.to - first.from, second.to - second.from), (500, 500));
        // The first one finishes; the second one has 400 left.
        assert_eq!(plan.claim(first.part, 700, now), Claim { allowed: 500, last: true });
        plan.confirm(first.part);
        plan.release(first.part);
        plan.claim(second.part, 100, now);
        let stolen = plan.take(now).unwrap();
        assert_eq!((stolen.from, stolen.to, plan.steals), (second.from + 300, second.to, 1));
        // The victim notices at its next claim.
        assert_eq!(plan.claim(second.part, 400, now), Claim { allowed: 200, last: true });
    }

    #[test]
    fn small_rests_are_left_alone_unless_stalled() {
        let now = Instant::now();
        let mut plan = Plan::new(100, &[(0, 100)], 1, 80, now);
        let lease = plan.take(now).unwrap();
        plan.claim(lease.part, 30, now);
        assert_eq!(plan.take(now), None);
        let later = now + STALLED;
        assert!(plan.has_work(later));
        let all = plan.take(later).unwrap();
        assert_eq!((all.from, all.to), (30, 100));
        // What was already claimed still belongs to the first one.
        plan.confirm(lease.part);
        assert_eq!(plan.claim(lease.part, 10, later), Claim { allowed: 0, last: true });
        assert_eq!(plan.missing(), [(30, 100)]);
    }

    #[test]
    fn unwritten_claims_are_fetched_again() {
        let now = Instant::now();
        let mut plan = Plan::new(100, &[(0, 100)], 1, 10, now);
        let lease = plan.take(now).unwrap();
        plan.claim(lease.part, 40, now);
        assert_eq!((plan.confirmed(), plan.missing()), (0, vec![(0, 100)]));
        plan.release(lease.part);
        assert_eq!(plan.take(now).unwrap().from, 0);
    }

    /// Many random orders of events; every byte is written exactly once.
    #[test]
    fn no_byte_twice_and_none_forgotten() {
        let mut seed = 7u64;
        let mut random = move |below: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % below
        };
        for round in 0..300 {
            let mut now = Instant::now();
            let size = 1 + random(5000);
            let mut written = vec![0u8; size as usize];
            let mut plan = Plan::new(size, &[(0, size)], 1 + random(8) as usize, 1 + random(200), now);
            let mut leases: Vec<(Lease, u64)> = Vec::new();
            while !plan.is_complete() {
                now += Duration::from_millis(random(1500));
                if leases.len() < 8
                    && random(3) == 0
                    && let Some(lease) = plan.take(now)
                {
                    leases.push((lease, lease.from));
                }
                if leases.is_empty() {
                    continue;
                }
                let at = random(leases.len() as u64) as usize;
                let (lease, position) = &mut leases[at];
                let claim = plan.claim(lease.part, 1 + random(300) as usize, now);
                let is_lost = random(20) == 0;
                if !is_lost {
                    for _ in 0..claim.allowed {
                        written[*position as usize] += 1;
                        *position += 1;
                    }
                    plan.confirm(lease.part);
                }
                if is_lost || claim.last {
                    plan.release(lease.part);
                    leases.swap_remove(at);
                }
            }
            assert!(written.iter().all(|n| *n == 1), "round {round}");
            assert_eq!((plan.confirmed(), plan.missing()), (size, vec![]));
        }
    }
}
