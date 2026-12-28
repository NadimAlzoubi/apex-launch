//! `print`: hand a file to the program that prints its type.

use windows_sys::Win32::Graphics::Printing::{
    EnumPrintersW, GetDefaultPrinterW, PRINTER_ENUM_CONNECTIONS, PRINTER_ENUM_LOCAL, PRINTER_INFO_2W,
    PRINTER_INFO_4W,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

use super::task::Outcome;
use super::{Ask, Done, Effect, Failure, Output, Row, Task};
use crate::os::{self, wide};

/// Level 4 comes from the registry and is fast; level 2 asks each printer.
fn printers<T, R>(level: u32, read: impl Fn(&T) -> R) -> Vec<R> {
    let mut count = 0;
    let buffer = os::grow(|buffer, size| {
        let flags = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS;
        // SAFETY: buffer and size match.
        let ok =
            unsafe { EnumPrintersW(flags, std::ptr::null(), level, buffer.cast(), *size, size, &mut count) };
        if ok != 0 { 0 } else { os::last_error() }
    });
    let Ok(buffer) = buffer else { return Vec::new() };
    // SAFETY: Windows wrote `count` structures of the type for this level.
    let found = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<T>(), count as usize) };
    found.iter().map(read).collect()
}

fn names() -> Vec<String> {
    // SAFETY: the strings live in the buffer that is being read.
    printers(4, |p: &PRINTER_INFO_4W| unsafe { os::from_pointer(p.pPrinterName) })
}

/// Printers and the number of waiting documents.
pub fn waiting() -> Vec<(String, u32)> {
    // SAFETY: as above.
    printers(2, |p: &PRINTER_INFO_2W| unsafe { (os::from_pointer(p.pPrinterName), p.cJobs) })
}

fn default_printer() -> Option<String> {
    let mut buffer = [0u16; 512];
    let mut length = buffer.len() as u32;
    // SAFETY: `length` is the size of the buffer in characters.
    (unsafe { GetDefaultPrinterW(buffer.as_mut_ptr(), &mut length) } != 0).then(|| os::narrow(&buffer))
}

pub fn print(ask: &Ask) -> Output {
    if ask.query.is_empty() {
        return Output::hint("print report.pdf", "A file name or a full path");
    }
    let files: Vec<String> = ask.files().into_iter().filter(|f| std::path::Path::new(f).is_file()).collect();
    if files.is_empty() {
        return Output::hint("print report.pdf", "No such file found");
    }
    let default = default_printer();
    let printers = names();
    let rows = files.into_iter().take(8).map(|file| {
        let name = file.rsplit('\\').next().unwrap_or(&file).to_owned();
        let on = |printer: Option<String>| Effect::Do(Task::Print { file: file.clone(), printer });
        let to = default.as_deref().unwrap_or("no default printer");
        let mut row = Row::new(format!("Print {name}"), format!("{to} · {file}")).enter("Print", on(None));
        for printer in &printers {
            row = row.more(format!("Print on {printer}"), on(Some(printer.clone())));
        }
        row.more("Open instead", Effect::Open(file.clone()))
    });
    Output::rows(rows.collect())
}

pub fn send(file: &str, printer: Option<&str>) -> Outcome {
    let name = file.rsplit('\\').next().unwrap_or(file);
    let verb = wide(if printer.is_some() { "printto" } else { "print" });
    let (path, argument) = (wide(file), printer.map(|p| wide(&format!("\"{p}\""))));
    // SAFETY: every string is NUL-terminated and outlives the call.
    let code = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            path.as_ptr(),
            argument.as_ref().map_or(std::ptr::null(), |a| a.as_ptr()),
            std::ptr::null(),
            SW_HIDE,
        )
    } as usize;
    match code {
        33.. => Ok(Done::new(format!("Sent {name} to {}", printer.unwrap_or("the default printer")))),
        31 => Err(Failure::new(format!("No installed program prints this type of file: {name}"))),
        code => Err(Failure::windows(name, code as u32)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toolbox::run_once;

    #[test]
    fn printers_can_be_listed() {
        assert_eq!(names().len(), waiting().len());
        if let Some(default) = default_printer() {
            assert!(names().contains(&default));
        }
    }

    #[test]
    fn files_are_found_before_printing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a b.txt");
        std::fs::write(&file, "x").unwrap();
        let row = run_once(&mut print, file.to_str().unwrap(), false).rows.remove(0);
        assert_eq!(row.title, "Print a b.txt");
        assert!(matches!(row.effect, Effect::Do(Task::Print { printer: None, .. })));
        assert!(run_once(&mut print, r"C:\no\such.pdf", false).hint);
        assert!(run_once(&mut print, dir.path().to_str().unwrap(), false).hint, "folders do not print");
    }

    #[test]
    fn missing_files_fail() {
        assert!(send(r"C:\no\such.pdf", None).is_err());
    }
}
