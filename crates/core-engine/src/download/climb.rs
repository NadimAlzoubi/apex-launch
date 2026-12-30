//! How many connections are worth it for one file. Like `plan`, pure
//! bookkeeping without a clock of its own.
//!
//! It adds half as many again as long as that makes the download clearly
//! faster, and otherwise goes back to the number before. A server that refuses
//! connections ends the climb at once.

use std::time::{Duration, Instant};

/// Where the automatic choice begins.
pub const START: usize = 6;
/// Less than this is noise and not worth more connections.
const WORTH: f64 = 1.1;
/// The line or the server may be better later, and one measurement can be wrong.
/// So it tries again soon, and then less and less often.
const AGAIN: Duration = Duration::from_secs(60);
/// The first time after this many steps.
const SOON: u32 = 5;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    /// New connections need a moment to become fast.
    Settle,
    /// Counting since the start of the step, from this many bytes.
    Measure(u64),
    /// The best number is known for now.
    Stay,
}

pub struct Climb {
    pub count: usize,
    most: usize,
    /// The number before the last addition and its speed.
    before: Option<(usize, f64)>,
    step: Step,
    since: Instant,
    every: Duration,
    /// How long to stay before the next try.
    again: Duration,
}

impl Climb {
    /// Always `count` connections.
    pub fn fixed(count: usize, now: Instant) -> Self {
        Self { count, most: count, before: None, step: Step::Stay, since: now, every: AGAIN, again: AGAIN }
    }

    pub fn automatic(start: usize, most: usize, every: Duration, now: Instant) -> Self {
        let again = AGAIN.min(every * SOON);
        Self { count: start.min(most), most, before: None, step: Step::Settle, since: now, every, again }
    }

    /// `done` bytes are there; `is_full` when all the connections really work.
    pub fn tick(&mut self, done: u64, is_full: bool, now: Instant) {
        let passed = now.duration_since(self.since);
        if self.most == self.count && self.before.is_none() {
            return;
        }
        match self.step {
            Step::Stay if passed >= self.again => {
                self.again = AGAIN.min(self.again * 2);
                self.go(Step::Settle, now);
            }
            Step::Stay => {}
            // A speed with fewer connections says nothing about this number.
            _ if !is_full => self.go(Step::Settle, now),
            Step::Settle if passed >= self.every => self.go(Step::Measure(done), now),
            Step::Measure(from) if passed >= self.every => {
                let speed = done.saturating_sub(from) as f64 / passed.as_secs_f64();
                match self.before.take() {
                    Some((count, slower)) if speed < slower * WORTH => {
                        self.count = count;
                        self.go(Step::Stay, now);
                    }
                    _ if self.count < self.most => {
                        self.before = Some((self.count, speed));
                        self.count = (self.count + self.count.div_ceil(2)).min(self.most);
                        self.go(Step::Settle, now);
                    }
                    _ => self.go(Step::Stay, now),
                }
            }
            _ => {}
        }
    }

    /// The server accepts only this many.
    pub fn refused(&mut self, accepted: usize, now: Instant) {
        if self.step != Step::Stay || self.before.is_some() {
            if let Some((count, _)) = self.before.take() {
                self.count = count;
            }
            self.count = self.count.min(accepted.max(START)).max(1);
        }
        self.again = AGAIN;
        self.go(Step::Stay, now);
    }

    fn go(&mut self, step: Step, now: Instant) {
        (self.step, self.since) = (step, now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A while with a line where `speed` depends on the connections.
    fn run(speed: impl Fn(usize) -> u64) -> Vec<usize> {
        let mut now = Instant::now();
        let mut climb = Climb::automatic(START, 32, Duration::from_secs(2), now);
        let (mut done, mut counts) = (0, vec![climb.count]);
        for _ in 0..80 {
            now += Duration::from_millis(200);
            done += speed(climb.count) / 5;
            climb.tick(done, true, now);
            if counts.last() != Some(&climb.count) {
                counts.push(climb.count);
            }
        }
        counts
    }

    #[test]
    fn climbs_while_it_pays() {
        // Every connection is limited: all the way up.
        assert_eq!(run(|n| n as u64 * 100_000), [6, 9, 14, 21, 32]);
        // The line is full: one try, and back.
        assert_eq!(run(|_| 1_000_000), [6, 9, 6]);
        // Full at nine connections.
        assert_eq!(run(|n| n.min(9) as u64 * 100_000), [6, 9, 14, 9]);
    }

    #[test]
    fn a_wrong_measurement_is_corrected_soon() {
        let mut now = Instant::now();
        let mut climb = Climb::automatic(START, 32, Duration::from_secs(2), now);
        let mut done = 0;
        for second in 0..60 {
            now += Duration::from_secs(1);
            // Nothing arrives while the first addition is measured.
            done += if (4..10).contains(&second) { 0 } else { climb.count as u64 * 100_000 };
            climb.tick(done, true, now);
        }
        assert_eq!(climb.count, 32);
    }

    #[test]
    fn a_refusal_ends_it() {
        let now = Instant::now();
        let mut climb = Climb::automatic(START, 32, Duration::from_secs(1), now);
        climb.tick(0, true, now + Duration::from_secs(1));
        climb.tick(100, true, now + Duration::from_secs(2));
        assert_eq!(climb.count, 9);
        climb.refused(8, now + Duration::from_secs(2));
        assert_eq!(climb.count, 6);
        for second in 3..60 {
            climb.tick(second * 100, true, now + Duration::from_secs(second));
        }
        assert_eq!(climb.count, 6);
    }

    #[test]
    fn a_fixed_number_stays_and_idle_ones_prove_nothing() {
        let now = Instant::now();
        let mut fixed = Climb::fixed(16, now);
        let mut idle = Climb::automatic(START, 32, Duration::from_secs(1), now);
        for second in 0..200 {
            fixed.tick(second * 1000, true, now + Duration::from_secs(second));
            idle.tick(second * 1000, false, now + Duration::from_secs(second));
        }
        assert_eq!((fixed.count, idle.count), (16, START));
    }
}
