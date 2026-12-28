//! `shutdown 30m`, `sleep 1h`, `cancel`.

use std::os::windows::process::CommandExt;
use std::time::{Duration, SystemTime};

use crossbeam_channel::{RecvTimeoutError, Sender, bounded};
use parking_lot::Mutex;
use windows_sys::Win32::System::Power::SetSuspendState;

use super::task::Outcome;
use super::{Ask, Done, Effect, Failure, Output, Row, Task};
use crate::os;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const NOTHING_SCHEDULED: i32 = 1116;
const ALREADY_SCHEDULED: i32 = 1190;
const MAX_MINUTES: u32 = 7 * 24 * 60;

/// `30m`, `2h`, `1h30m`, or plain minutes.
pub fn minutes(text: &str) -> Option<u32> {
    let (mut total, mut number, mut last_unit) = (0u32, String::new(), ' ');
    for c in text.trim().to_lowercase().chars().filter(|c| !c.is_whitespace()) {
        match c {
            '0'..='9' => number.push(c),
            // Hours come first and each unit once.
            'h' if last_unit == ' ' => {
                total = std::mem::take(&mut number).parse::<u32>().ok()?.checked_mul(60)?;
                last_unit = 'h';
            }
            'm' if last_unit != 'm' => {
                total = total.checked_add(std::mem::take(&mut number).parse().ok()?)?;
                last_unit = 'm';
            }
            _ => return None,
        }
    }
    if !number.is_empty() {
        if last_unit != ' ' {
            return None;
        }
        total = number.parse().ok()?;
    }
    (1..=MAX_MINUTES).contains(&total).then_some(total)
}

pub fn duration(minutes: u32) -> String {
    let part = |n: u32, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    match (minutes / 60, minutes % 60) {
        (0, m) => part(m, "minute"),
        (h, 0) => part(h, "hour"),
        (h, m) => format!("{} {}", part(h, "hour"), part(m, "minute")),
    }
}

fn plan(ask: &Ask, name: &str, verb: &str, task: fn(u32) -> Task) -> Output {
    let Some(minutes) = minutes(ask.query) else {
        return Output::hint(&format!("{name} 30m"), "Minutes or hours: 45m, 2h, 1h30m. At most 7 days");
    };
    let row = Row::new(format!("{verb} in {}", duration(minutes)), "Asks before scheduling");
    Output::one(row.enter("Schedule", Effect::Do(task(minutes))))
}

pub fn shutdown(ask: &Ask) -> Output {
    plan(ask, "shutdown", "Shut down", |minutes| Task::ShutDown { minutes })
}

pub fn sleep(ask: &Ask) -> Output {
    plan(ask, "sleep", "Sleep", |minutes| Task::Sleep { minutes })
}

pub fn cancel(_: &Ask) -> Output {
    let detail = if SLEEP.lock().is_some() { "Sleep is scheduled" } else { "" };
    Output::one(
        Row::new("Cancel scheduled shutdown or sleep", detail)
            .enter("Cancel it", Effect::Do(Task::CancelPower)),
    )
}

/// Run shutdown.exe without a console window; returns its exit code.
fn shutdown_program(arguments: &[&str]) -> Result<i32, Failure> {
    std::process::Command::new(os::system_program("shutdown.exe"))
        .args(arguments)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| o.status.code().unwrap_or(1))
        .map_err(|e| Failure::io("shutdown.exe did not start", &e))
}

pub fn schedule_shutdown(minutes: u32) -> Outcome {
    match shutdown_program(&["/s", "/t", &(minutes * 60).to_string()])? {
        0 => Ok(Done::new(format!("Shutting down in {}", duration(minutes)))),
        ALREADY_SCHEDULED => Err(Failure::new("A shutdown is already scheduled. Type “cancel” first")),
        code => Err(Failure::windows("Could not schedule the shutdown", code as u32)),
    }
}

/// Windows has no scheduled sleep, so a thread waits. Dropping the sender, or
/// quitting the app, cancels it.
static SLEEP: Mutex<Option<Sender<()>>> = Mutex::new(None);

pub fn schedule_sleep(minutes: u32) -> Outcome {
    let (cancel, cancelled) = bounded::<()>(0);
    let wait = Duration::from_secs(u64::from(minutes) * 60);
    let due = SystemTime::now() + wait;
    std::thread::Builder::new()
        .name("sleep timer".into())
        .spawn(move || {
            if cancelled.recv_timeout(wait) != Err(RecvTimeoutError::Timeout) {
                return;
            }
            *SLEEP.lock() = None;
            // The PC slept through the moment and was just woken: stay awake.
            let late = due.elapsed().is_ok_and(|late| late > Duration::from_secs(90));
            if !late {
                // SAFETY: plain values only.
                unsafe { SetSuspendState(false, false, false) };
            }
        })
        .map_err(|e| Failure::io("Could not start the timer", &e))?;
    *SLEEP.lock() = Some(cancel);
    Ok(Done::new(format!("Going to sleep in {}", duration(minutes))))
}

pub fn cancel_all() -> Outcome {
    let sleep = SLEEP.lock().take().is_some();
    let shutdown = match shutdown_program(&["/a"])? {
        0 => true,
        NOTHING_SCHEDULED => false,
        code if !sleep => return Err(Failure::windows("Could not cancel the shutdown", code as u32)),
        _ => false,
    };
    Ok(Done::new(match (shutdown, sleep) {
        (true, true) => "Shutdown and sleep cancelled",
        (true, false) => "Shutdown cancelled",
        (false, true) => "Sleep cancelled",
        (false, false) => "Nothing was scheduled",
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toolbox::run_once;

    #[test]
    fn durations() {
        for (text, expected) in [("30m", 30), ("2h", 120), ("1h30m", 90), ("1 H 5 M", 65), ("45", 45)] {
            assert_eq!(minutes(text), Some(expected), "{text}");
        }
        for bad in ["", "0", "m", "h", "30s", "5m2h", "1h30", "-5m", "8000h", "99999999999", "2h2h", "ten"] {
            assert_eq!(minutes(bad), None, "{bad}");
        }
        assert_eq!(
            [1, 60, 61, 150].map(duration),
            ["1 minute", "1 hour", "1 hour 1 minute", "2 hours 30 minutes"]
        );
    }

    #[test]
    fn unclear_times_schedule_nothing() {
        assert!(run_once(&mut shutdown, "soon", false).hint);
        let row = &run_once(&mut shutdown, "1h", false).rows[0];
        assert_eq!(row.effect, Effect::Do(Task::ShutDown { minutes: 60 }));
    }

    #[test]
    fn a_sleep_timer_can_be_cancelled() {
        schedule_sleep(MAX_MINUTES).unwrap();
        assert!(SLEEP.lock().is_some());
        SLEEP.lock().take();
        assert!(SLEEP.lock().is_none());
    }
}
