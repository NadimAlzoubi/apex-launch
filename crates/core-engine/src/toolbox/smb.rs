//! `smb`: is a share reachable, open it, drop stale connections.

use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::NetworkManagement::WNet::{
    CONNECT_UPDATE_PROFILE, NETRESOURCEW, RESOURCE_CONNECTED, RESOURCETYPE_ANY, WNetCancelConnection2W,
    WNetCloseEnum, WNetEnumResourceW, WNetOpenEnumW,
};

use super::task::Outcome;
use super::{Ask, Done, Effect, Failure, Output, Row, Task, Tone};
use crate::os::{self, wide};

const SMB_PORT: u16 = 445;
const OPEN_FILES: u32 = 2401;

struct Connection {
    /// `Z:`, or empty.
    drive: String,
    share: String,
}

impl Connection {
    fn name(&self) -> &str {
        if self.drive.is_empty() { &self.share } else { &self.drive }
    }
}

fn connections() -> Vec<Connection> {
    let mut found = Vec::new();
    let mut list: HANDLE = std::ptr::null_mut();
    // SAFETY: the buffer is aligned and its size is passed; the strings live
    // in the buffer and are copied before the next call.
    unsafe {
        if WNetOpenEnumW(RESOURCE_CONNECTED, RESOURCETYPE_ANY, 0, std::ptr::null(), &mut list) != 0 {
            return found;
        }
        let mut buffer = vec![0u64; 4096];
        loop {
            let (mut count, mut size) = (u32::MAX, (buffer.len() * 8) as u32);
            if WNetEnumResourceW(list, &mut count, buffer.as_mut_ptr().cast(), &mut size) != 0 {
                break;
            }
            for item in std::slice::from_raw_parts(buffer.as_ptr().cast::<NETRESOURCEW>(), count as usize) {
                found.push(Connection {
                    drive: os::from_pointer(item.lpLocalName),
                    share: os::from_pointer(item.lpRemoteName),
                });
            }
        }
        WNetCloseEnum(list);
    }
    found
}

/// The server in `\\server\share`; slashes work too.
fn server(path: &str) -> Option<&str> {
    let name = path.strip_prefix(r"\\")?.split('\\').next()?;
    (!name.is_empty() && !matches!(name, "." | "?")).then_some(name)
}

pub fn smb(ask: &Ask) -> Output {
    let query = ask.query.replace('/', "\\");
    let mut rows = Vec::new();
    if let Some(server) = server(&query) {
        let open = Effect::Open(query.clone());
        if !ask.started {
            rows.push(
                Row::new(format!("Test {query}"), "Is it reachable, and may I open it?")
                    .enter("Start", Effect::Start),
            );
            rows.push(Row::new(format!("Open {query}"), "In Explorer").enter("Open", open));
        } else {
            ask.working(&format!("Connecting to {server}"));
            rows.extend(test(server, &query, ask));
            rows.push(Row::new(format!("Open {query}"), "In Explorer").enter("Open", open));
        }
    }
    let wanted = query.to_lowercase();
    for connection in connections() {
        let related =
            server(&query).is_some_and(|s| connection.share.to_lowercase().contains(&s.to_lowercase()));
        if !(related || connection.share.to_lowercase().contains(&wanted)) {
            continue;
        }
        let drive =
            if connection.drive.is_empty() { String::new() } else { format!("{}  ", connection.drive) };
        rows.push(
            Row::new(format!("{drive}{}", connection.share), "Connected")
                .enter("Test", Effect::Input(format!("smb {}", connection.share)))
                .more("Open", Effect::Open(connection.share.clone()))
                .more("Disconnect…", Effect::Do(Task::Disconnect { name: connection.name().into() })),
        );
    }
    if rows.is_empty() {
        return Output::hint(r"smb \\server\share", "No network share is connected");
    }
    Output::rows(rows)
}

fn test(server: &str, path: &str, ask: &Ask) -> Vec<Row> {
    let Some(address) = (server, SMB_PORT).to_socket_addrs().ok().and_then(|mut a| a.next()) else {
        return vec![
            Row::new(format!("“{server}” is not known"), "Check the name, or try the IP address")
                .tone(Tone::Warning),
        ];
    };
    let start = Instant::now();
    if let Err(e) = TcpStream::connect_timeout(&address, Duration::from_secs(3)) {
        let why = if e.kind() == std::io::ErrorKind::ConnectionRefused {
            "The computer is on, but file sharing is off"
        } else {
            "It is off, or a firewall blocks port 445"
        };
        return vec![Row::new(format!("{server} does not answer"), why).tone(Tone::Warning)];
    }
    let time = start.elapsed().as_millis().max(1);
    let mut rows =
        vec![Row::new(format!("{server} answers in {time} ms"), address.ip().to_string()).tone(Tone::Good)];
    // Only a server was named: there is no folder to look into.
    let has_share = path.trim_start_matches('\\').split('\\').nth(1).is_some_and(|s| !s.is_empty());
    if has_share && !(ask.cancelled)() {
        rows.push(match std::fs::read_dir(Path::new(path)) {
            Ok(entries) => {
                Row::new("The share can be opened", format!("{} items", entries.count())).tone(Tone::Good)
            }
            Err(e) => {
                let why = e.raw_os_error().map_or_else(|| e.to_string(), |code| os::describe(code as u32));
                Row::new("The share cannot be opened", why).tone(Tone::Warning)
            }
        });
    }
    rows
}

pub fn disconnect(name: &str) -> Outcome {
    let wide_name = wide(name);
    // Not forced: open files would lose data.
    // SAFETY: the name is NUL-terminated.
    match unsafe { WNetCancelConnection2W(wide_name.as_ptr(), CONNECT_UPDATE_PROFILE, 0) } {
        0 => Ok(Done::new(format!("Disconnected {name}"))),
        OPEN_FILES => Err(Failure::new(format!("{name} has open files. Close them first"))),
        code => Err(Failure::windows(name, code)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toolbox::run_once;

    #[test]
    fn server_names() {
        assert_eq!(server(r"\\nas\files\a"), Some("nas"));
        for bad in ["", "nas", r"\\", r"\\?\C:\x", r"\\.\pipe"] {
            assert_eq!(server(bad), None, "{bad}");
        }
    }

    #[test]
    fn nothing_is_contacted_before_enter() {
        let rows = run_once(&mut smb, "//no-such-server/share", false).rows;
        assert_eq!(rows[0].effect, Effect::Start);
        assert_eq!(rows[1].effect, Effect::Open(r"\\no-such-server\share".into()));
    }

    #[test]
    fn unknown_connections_cannot_be_dropped() {
        assert!(disconnect(r"\\no-such-server-xyz\share").is_err());
        connections();
    }
}
