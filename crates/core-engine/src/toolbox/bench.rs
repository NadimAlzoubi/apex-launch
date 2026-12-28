//! `bench`: sequential speed of a drive, bypassing the Windows file cache.

use std::io::{Read, Seek, SeekFrom, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_NO_BUFFERING, FILE_FLAG_WRITE_THROUGH, GetDiskFreeSpaceExW,
};

use super::{Ask, Effect, Output, Row, Tone};
use crate::os;

const BLOCK: usize = 4 << 20;
const SIZE: u64 = 256 << 20;
/// Slow sticks stop earlier.
const LIMIT: Duration = Duration::from_secs(8);

/// Unbuffered I/O needs memory aligned to the sector size.
#[repr(align(4096))]
#[derive(Clone, Copy)]
struct Page([u8; 4096]);

fn free_bytes(path: &Path) -> u64 {
    let path = os::wide(&path.to_string_lossy());
    let mut free = 0;
    // SAFETY: the path is NUL-terminated.
    unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    free
}

/// Bytes per second for writing and reading. The test file deletes itself when
/// it is closed, even if the program is stopped.
fn measure(
    folder: &Path,
    size: u64,
    step: &dyn Fn(&'static str) -> bool,
) -> std::io::Result<Option<(f64, f64)>> {
    let path = folder.join(format!("apex-launch-speed-test-{}.tmp", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH | FILE_FLAG_DELETE_ON_CLOSE)
        .open(path)?;
    let mut pages = vec![Page([0; 4096]); BLOCK / 4096];
    // Not compressible, as some drives compress.
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    for chunk in pages.iter_mut().flat_map(|p| p.0.as_chunks_mut::<8>().0) {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        *chunk = seed.to_le_bytes();
    }
    // SAFETY: `Page` is plain bytes without padding.
    let block = unsafe { std::slice::from_raw_parts_mut(pages.as_mut_ptr().cast::<u8>(), BLOCK) };

    let start = Instant::now();
    let mut written = 0;
    while written < size && start.elapsed() < LIMIT {
        if !step("Writing") {
            return Ok(None);
        }
        file.write_all(block)?;
        written += BLOCK as u64;
    }
    let write = written as f64 / start.elapsed().as_secs_f64();
    file.seek(SeekFrom::Start(0))?;
    let start = Instant::now();
    let mut read = 0;
    while read < written && start.elapsed() < LIMIT {
        if !step("Reading") {
            return Ok(None);
        }
        file.read_exact(block)?;
        read += BLOCK as u64;
    }
    Ok(Some((write, read as f64 / start.elapsed().as_secs_f64())))
}

pub fn bench(ask: &Ask) -> Output {
    let root = match ask.folder("bench") {
        Ok(root) => root,
        Err(output) => return output,
    };
    let shown = root.to_string_lossy().into_owned();
    // The root of the system drive is closed to normal users.
    let system = std::env::var("SystemDrive").unwrap_or_default();
    let folder =
        if shown.trim_end_matches('\\').eq_ignore_ascii_case(&system) { std::env::temp_dir() } else { root };
    if free_bytes(&folder) < SIZE * 2 {
        return Output::problem(
            format!("Not enough free space on {shown}"),
            format!("Needs {}", os::size(SIZE * 2)),
        );
    }
    if !ask.started {
        let detail = format!("Writes, reads and deletes a {} file", os::size(SIZE));
        return Output::one(
            Row::new(format!("Test the speed of {shown}"), detail).enter("Start", Effect::Start),
        );
    }
    let last = std::cell::Cell::new("");
    let step = |phase: &'static str| {
        if last.replace(phase) != phase {
            ask.working(phase);
        }
        !(ask.cancelled)()
    };
    let result = measure(&folder, SIZE, &step);
    match result {
        Ok(Some((write, read))) => {
            let speed = |v: f64| format!("{}/s", os::size(v as u64));
            let text = format!("{shown} read {}, write {}", speed(read), speed(write));
            Output::rows(vec![
                Row::new(format!("Read   {}", speed(read)), verdict(read))
                    .tone(Tone::Good)
                    .copy(text.clone()),
                Row::new(format!("Write  {}", speed(write)), verdict(write)).tone(Tone::Good).copy(text),
                Row::new("Test again", shown).enter("Start", Effect::Start),
            ])
            .status("Sequential, without the Windows cache")
        }
        Ok(None) => Output::default(),
        Err(e) => Output::problem(
            format!("{shown} cannot be tested"),
            os::describe(e.raw_os_error().unwrap_or(0) as u32),
        ),
    }
}

fn verdict(speed: f64) -> &'static str {
    match speed / 1e6 {
        ..45.0 => "like USB 2.0 or a slow stick",
        ..220.0 => "like a hard disk or a USB 3 stick",
        ..620.0 => "like a SATA SSD",
        _ => "like an NVMe SSD",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toolbox::run_once;

    #[test]
    fn measures_and_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let (write, read) = measure(dir.path(), BLOCK as u64 * 2, &|_| true).unwrap().unwrap();
        assert!(write > 0.0 && read > 0.0);
        assert!(measure(dir.path(), BLOCK as u64, &|_| false).unwrap().is_none(), "cancelled");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn nothing_is_written_before_enter() {
        assert_eq!(run_once(&mut bench, "C:", false).rows[0].effect, Effect::Start);
        assert!(run_once(&mut bench, "", false).hint);
    }
}
