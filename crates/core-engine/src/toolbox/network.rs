//! `port`, `ip`, `ping` and `ssh`.

use std::collections::HashSet;
use std::ffi::c_void;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::ptr::null;

use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses,
    GetExtendedTcpTable, GetExtendedUdpTable, ICMP_ECHO_REPLY, ICMPV6_ECHO_REPLY_LH, IP_ADAPTER_ADDRESSES_LH,
    Icmp6CreateFile, Icmp6SendEcho2, IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho, MIB_TCP6ROW_OWNER_PID,
    MIB_TCPROW_OWNER_PID, MIB_UDP6ROW_OWNER_PID, MIB_UDPROW_OWNER_PID, TCP_TABLE_OWNER_PID_ALL,
    UDP_TABLE_OWNER_PID,
};
use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows_sys::Win32::Networking::WinSock::{
    AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR_IN, SOCKADDR_IN6, SOCKET_ADDRESS,
};

use super::process::{self, choices, identify};
use super::{Ask, Effect, Output, Row, Tone};
use crate::os;

const LISTENING: u32 = 2;
const ESTABLISHED: u32 = 5;
const LOOPBACK_ADAPTER: u32 = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum State {
    Listening,
    Connected(SocketAddr),
    Other,
}

pub(super) struct Socket {
    pub protocol: &'static str,
    pub local: SocketAddr,
    pub state: State,
    pid: u32,
}

impl Socket {
    pub fn is_listening(&self) -> bool {
        self.state == State::Listening
    }

    /// `TCP listening`, `UDP open`, …
    pub fn describe(&self) -> String {
        let what = match self.state {
            State::Connected(to) => format!("connected to {to}"),
            _ if self.protocol == "UDP" => "open".into(),
            _ if self.local.ip().is_loopback() => "listening, this PC only".into(),
            _ => "listening".into(),
        };
        format!("{} {what}", self.protocol)
    }
}

/// What one process listens on and is connected to, in this order.
pub(super) fn of_process(pid: u32) -> Vec<Socket> {
    let mut seen = HashSet::new();
    let mut found: Vec<_> = sockets()
        .into_iter()
        .filter(|s| s.pid == pid && s.state != State::Other)
        // IPv4 and IPv6 are two sockets, but one answer.
        .filter(|s| {
            let to = if let State::Connected(to) = s.state { Some(to) } else { None };
            seen.insert((s.protocol, s.local.port(), to))
        })
        .collect();
    found.sort_by_key(|s| (!s.is_listening(), s.protocol, s.local.port()));
    found
}

/// Rows behind a `u32` count, as the `GetExtended*Table` functions return them.
fn table<R: Copy>(read: impl FnMut(*mut c_void, &mut u32) -> u32) -> Vec<R> {
    let Ok(buffer) = os::grow(read) else { return Vec::new() };
    let start = buffer.as_ptr().cast::<u8>();
    // SAFETY: the buffer begins with the count; rows follow, and the count is
    // capped by what the buffer can hold.
    unsafe {
        let count = (*start.cast::<u32>()) as usize;
        let first = align_of::<R>().max(4);
        let room = (buffer.len() * 8 - first) / size_of::<R>();
        std::slice::from_raw_parts(start.add(first).cast::<R>(), count.min(room)).to_vec()
    }
}

/// Ports are stored in network order in the low half of a u32.
fn port_of(raw: u32) -> u16 {
    (raw as u16).swap_bytes()
}

fn sockets() -> Vec<Socket> {
    let (v4, v6) = (u32::from(AF_INET), u32::from(AF_INET6));
    let address4 = |raw: u32, port| SocketAddr::new(Ipv4Addr::from(raw.to_ne_bytes()).into(), port_of(port));
    let address6 = |raw: [u8; 16], port| SocketAddr::new(Ipv6Addr::from(raw).into(), port_of(port));
    let state = |state, remote| match state {
        LISTENING => State::Listening,
        ESTABLISHED => State::Connected(remote),
        _ => State::Other,
    };
    // SAFETY (all four): buffer and size come from `os::grow` and match.
    let tcp4 = table::<MIB_TCPROW_OWNER_PID>(|b, s| unsafe {
        GetExtendedTcpTable(b, s, 0, v4, TCP_TABLE_OWNER_PID_ALL, 0)
    });
    let tcp6 = table::<MIB_TCP6ROW_OWNER_PID>(|b, s| unsafe {
        GetExtendedTcpTable(b, s, 0, v6, TCP_TABLE_OWNER_PID_ALL, 0)
    });
    let udp4 = table::<MIB_UDPROW_OWNER_PID>(|b, s| unsafe {
        GetExtendedUdpTable(b, s, 0, v4, UDP_TABLE_OWNER_PID, 0)
    });
    let udp6 = table::<MIB_UDP6ROW_OWNER_PID>(|b, s| unsafe {
        GetExtendedUdpTable(b, s, 0, v6, UDP_TABLE_OWNER_PID, 0)
    });
    let mut all = Vec::with_capacity(tcp4.len() + tcp6.len() + udp4.len() + udp6.len());
    all.extend(tcp4.iter().map(|r| Socket {
        protocol: "TCP",
        local: address4(r.dwLocalAddr, r.dwLocalPort),
        state: state(r.dwState, address4(r.dwRemoteAddr, r.dwRemotePort)),
        pid: r.dwOwningPid,
    }));
    all.extend(tcp6.iter().map(|r| Socket {
        protocol: "TCP",
        local: address6(r.ucLocalAddr, r.dwLocalPort),
        state: state(r.dwState, address6(r.ucRemoteAddr, r.dwRemotePort)),
        pid: r.dwOwningPid,
    }));
    all.extend(udp4.iter().map(|r| Socket {
        protocol: "UDP",
        local: address4(r.dwLocalAddr, r.dwLocalPort),
        state: State::Listening,
        pid: r.dwOwningPid,
    }));
    all.extend(udp6.iter().map(|r| Socket {
        protocol: "UDP",
        local: address6(r.ucLocalAddr, r.dwLocalPort),
        state: State::Listening,
        pid: r.dwOwningPid,
    }));
    all
}

/// Processes with open connections to other computers, and how many.
#[cfg(feature = "tool-net-live")]
pub(super) fn connections() -> std::collections::HashMap<u32, usize> {
    let mut found = std::collections::HashMap::new();
    for socket in sockets() {
        let remote = matches!(socket.state, State::Connected(to) if !to.ip().is_loopback());
        if remote || (socket.protocol == "UDP" && !socket.local.ip().is_loopback()) {
            *found.entry(socket.pid).or_default() += usize::from(remote);
        }
    }
    found
}

pub fn port(ask: &Ask) -> Output {
    let number = ask.query.parse::<u32>().ok();
    if number.is_some_and(|n| !(1..=65535).contains(&n)) {
        return Output::hint("port 8080", "Port numbers go from 1 to 65535");
    }
    let names = process::names();
    let wanted = ask.query.to_lowercase();
    let mut seen = HashSet::new();
    let mut found: Vec<(Socket, String)> = sockets()
        .into_iter()
        .filter(|s| s.state != State::Other)
        .filter_map(|socket| {
            let name = names.get(&socket.pid).cloned().unwrap_or_else(|| "Unknown".into());
            let listening = socket.state == State::Listening;
            let matches = match number {
                Some(number) => u32::from(socket.local.port()) == number,
                None => listening && name.to_lowercase().contains(&wanted),
            };
            // IPv4 and IPv6 are two sockets, but one answer.
            let is_new =
                matches && seen.insert((socket.protocol, socket.local.port(), socket.pid, listening));
            is_new.then_some((socket, name))
        })
        .collect();
    found.sort_by_key(|(s, _)| (s.state != State::Listening, s.local.port(), s.protocol, s.pid));
    if found.is_empty() {
        return Output::one(match number {
            Some(number) => {
                Row::new(format!("Port {number} is free"), "Nothing on this PC uses it").tone(Tone::Good)
            }
            None => Row::new(format!("No listening program matches “{}”", ask.query), "Try a port number"),
        });
    }
    found.truncate(100);
    Output::rows(
        found
            .into_iter()
            .map(|(socket, name)| {
                let pid = socket.pid;
                let row = Row::new(
                    format!("{}  {name}", socket.local.port()),
                    format!("{} · PID {pid}", socket.describe()),
                )
                .enter("Copy PID", Effect::Copy(pid.to_string()));
                choices(row, &identify(pid, &name))
            })
            .collect(),
    )
}

pub(crate) struct Adapter {
    pub name: String,
    pub description: String,
    pub mac: Vec<u8>,
    /// The number Windows has for cable, Wi-Fi, tunnel and so on.
    #[cfg(feature = "tool-phone")]
    pub kind: u32,
    /// With the length of the network part.
    pub addresses: Vec<(IpAddr, u8)>,
    pub gateways: Vec<IpAddr>,
    pub dns: Vec<IpAddr>,
}

/// # Safety
/// `address` must describe a valid socket address.
unsafe fn ip_of(address: &SOCKET_ADDRESS) -> Option<IpAddr> {
    if address.lpSockaddr.is_null() {
        return None;
    }
    // SAFETY: the family says which structure it is.
    unsafe {
        match (*address.lpSockaddr).sa_family {
            AF_INET => {
                let raw = (*address.lpSockaddr.cast::<SOCKADDR_IN>()).sin_addr.S_un.S_addr;
                Some(Ipv4Addr::from(raw.to_ne_bytes()).into())
            }
            AF_INET6 => {
                Some(Ipv6Addr::from((*address.lpSockaddr.cast::<SOCKADDR_IN6>()).sin6_addr.u.Byte).into())
            }
            _ => None,
        }
    }
}

/// Connected adapters, the one with the way out first.
pub(crate) fn adapters() -> Vec<Adapter> {
    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST;
    // SAFETY: buffer and size match.
    let read = |buffer: *mut c_void, size: &mut u32| unsafe {
        GetAdaptersAddresses(u32::from(AF_UNSPEC), flags, null(), buffer.cast(), size)
    };
    let Ok(buffer) = os::grow(read) else { return Vec::new() };
    let mut found = Vec::new();
    let mut next = buffer.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    // SAFETY: Windows returned a well-formed linked list inside `buffer`,
    // which outlives this block.
    unsafe {
        macro_rules! list {
            ($first:expr, $item:ident => $value:expr) => {{
                let mut values = Vec::new();
                let mut item = $first;
                while !item.is_null() {
                    let $item = &*item;
                    values.extend($value);
                    item = $item.Next;
                }
                values
            }};
        }
        while !next.is_null() {
            let adapter = &*next;
            next = adapter.Next;
            if adapter.OperStatus != IfOperStatusUp || adapter.IfType == LOOPBACK_ADAPTER {
                continue;
            }
            let length = (adapter.PhysicalAddressLength as usize).min(8);
            found.push(Adapter {
                name: os::from_pointer(adapter.FriendlyName),
                description: os::from_pointer(adapter.Description),
                mac: adapter.PhysicalAddress[..length].to_vec(),
                #[cfg(feature = "tool-phone")]
                kind: adapter.IfType,
                addresses: list!(adapter.FirstUnicastAddress, a =>
                    ip_of(&a.Address).map(|ip| (ip, a.OnLinkPrefixLength))),
                gateways: list!(adapter.FirstGatewayAddress, a => ip_of(&a.Address)),
                dns: list!(adapter.FirstDnsServerAddress, a => ip_of(&a.Address)),
            });
        }
    }
    found.sort_by_key(|a| a.gateways.is_empty());
    found
}

pub(super) fn mac_text(mac: &[u8]) -> String {
    mac.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join("-")
}

pub fn ip(ask: &Ask) -> Output {
    let mut rows = Vec::new();
    let mut later = Vec::new();
    for adapter in adapters() {
        let name = &adapter.name;
        for (address, prefix) in &adapter.addresses {
            let row = |note: &str| {
                Row::new(address.to_string(), format!("{name} · {note}")).copy(address.to_string())
            };
            match address {
                // Self-assigned: the router gave this PC no address.
                IpAddr::V4(v4) if v4.is_link_local() => {
                    rows.push(row("no address from the network (DHCP)").tone(Tone::Warning));
                }
                IpAddr::V4(_) => rows.push(row(&format!("IPv4 /{prefix}"))),
                IpAddr::V6(v6) if v6.is_unicast_link_local() => later.push(row("IPv6, this network only")),
                IpAddr::V6(_) => later.push(row("IPv6")),
            }
        }
        for gateway in &adapter.gateways {
            let text = gateway.to_string();
            let row = Row::new(text.clone(), format!("{name} · default gateway")).copy(text.clone());
            rows.push(row.more("Ping it", Effect::Input(format!("ping {text}"))));
        }
        let mut seen = HashSet::new();
        for dns in adapter.dns.iter().filter(|d| !d.to_string().starts_with("fec0:") && seen.insert(**d)) {
            later.push(Row::new(dns.to_string(), format!("{name} · DNS server")).copy(dns.to_string()));
        }
        if !adapter.mac.is_empty() {
            let mac = mac_text(&adapter.mac);
            later.push(Row::new(mac.clone(), format!("{name} · MAC · {}", adapter.description)).copy(mac));
        }
    }
    if let Ok(name) = std::env::var("COMPUTERNAME") {
        later.push(Row::new(name.clone(), "Name of this PC").copy(name));
    }
    if rows.is_empty() {
        rows.push(Row::new("Not connected to a network", "").tone(Tone::Warning));
    }
    rows.extend(later);
    let wanted = ask.query.to_lowercase();
    rows.retain(|r| format!("{} {}", r.title, r.detail).to_lowercase().contains(&wanted));
    if rows.is_empty() {
        return Output::hint("ip", "Addresses, adapters and gateway of this PC");
    }
    Output::rows(rows)
}

/// A host name or address, taken out of a web address when needed. `None` for
/// anything else; the result is safe to put on a command line.
fn host(text: &str) -> Option<&str> {
    let text = text.split_once("://").map_or(text, |(_, rest)| rest);
    let text = text.split(['/', '?', '#']).next().unwrap_or_default();
    // "name:80", but not an IPv6 address.
    let text = match text.split_once(':') {
        Some((name, port)) if !port.contains(':') => name,
        _ => text,
    };
    let fine = |c: char| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ':');
    (!text.is_empty() && !text.starts_with('-') && text.chars().all(fine)).then_some(text)
}

struct Icmp(HANDLE);

impl Icmp {
    fn new(handle: HANDLE) -> Option<Self> {
        (handle as isize != -1 && !handle.is_null()).then_some(Self(handle))
    }
}

impl Drop for Icmp {
    fn drop(&mut self) {
        // SAFETY: owned and valid by construction.
        unsafe { IcmpCloseHandle(self.0) };
    }
}

/// One echo: the time in milliseconds, or nothing.
fn echo(to: IpAddr) -> Option<u32> {
    const TIMEOUT: u32 = 1500;
    let data = [0x61u8; 32];
    let mut reply = [0u64; 64];
    let size = size_of_val(&reply) as u32;
    // SAFETY: the reply buffer has room for the reply structure, the data and
    // the extra bytes the documentation asks for; handles are closed.
    unsafe {
        match to {
            IpAddr::V4(v4) => {
                let icmp = Icmp::new(IcmpCreateFile())?;
                let raw = u32::from_ne_bytes(v4.octets());
                let (data, reply_to) = (data.as_ptr().cast(), reply.as_mut_ptr().cast());
                let count = IcmpSendEcho(icmp.0, raw, data, 32, null(), reply_to, size, TIMEOUT);
                let answer = &*reply.as_ptr().cast::<ICMP_ECHO_REPLY>();
                (count > 0 && answer.Status == 0).then_some(answer.RoundTripTime)
            }
            IpAddr::V6(v6) => {
                let icmp = Icmp::new(Icmp6CreateFile())?;
                let from = SOCKADDR_IN6 { sin6_family: AF_INET6, ..Default::default() };
                let mut target = SOCKADDR_IN6 { sin6_family: AF_INET6, ..Default::default() };
                target.sin6_addr.u.Byte = v6.octets();
                let count = Icmp6SendEcho2(
                    icmp.0,
                    std::ptr::null_mut(),
                    None,
                    null(),
                    &from,
                    &target,
                    data.as_ptr().cast(),
                    32,
                    null(),
                    reply.as_mut_ptr().cast(),
                    size,
                    TIMEOUT,
                );
                let answer = &*reply.as_ptr().cast::<ICMPV6_ECHO_REPLY_LH>();
                (count > 0 && answer.Status == 0).then_some(answer.RoundTripTime)
            }
        }
    }
}

/// Run a console program in a prompt that stays open. The caller vouches for
/// `command`: it must not contain characters that mean something to cmd.exe.
fn terminal(command: &str) -> Effect {
    Effect::Program { file: os::system_program("cmd.exe"), arguments: format!("/k {command}"), admin: false }
}

fn milliseconds(time: u32) -> String {
    if time == 0 { "under 1 ms".into() } else { format!("{time} ms") }
}

pub fn ping(ask: &Ask) -> Output {
    let Some(host) = host(ask.query) else {
        return Output::hint("ping server", "A name or an address");
    };
    let keep = terminal(&format!("ping -t {host}"));
    if !ask.started {
        let row = Row::new(format!("Ping {host}"), "Four tries").enter("Start", Effect::Start);
        return Output::one(row.more("Keep pinging in a terminal", keep));
    }
    ask.working(&format!("Looking up {host}"));
    let address = match (host, 0u16).to_socket_addrs() {
        Ok(found) => {
            let mut found: Vec<IpAddr> = found.map(|a| a.ip()).collect();
            found.sort_by_key(IpAddr::is_ipv6);
            found.first().copied()
        }
        Err(_) => None,
    };
    let Some(address) = address else {
        return Output::problem(
            format!("“{host}” is not known"),
            "No DNS entry, or no connection to the DNS server",
        );
    };
    let mut times = Vec::new();
    let show = |times: &[Option<u32>]| {
        let good: Vec<u32> = times.iter().copied().flatten().collect();
        let (title, tone) = if good.is_empty() {
            (format!("No answer from {host}"), Tone::Warning)
        } else {
            let average = good.iter().sum::<u32>() / good.len() as u32;
            let lost = times.len() - good.len();
            let loss = if lost > 0 { format!(", {lost} of {} lost", times.len()) } else { String::new() };
            let tone = if lost > 0 { Tone::Warning } else { Tone::Good };
            (format!("{host}: {}{loss}", milliseconds(average)), tone)
        };
        let detail = if good.is_empty() && times.len() == 4 {
            format!("{address} · it may be off, or a firewall ignores pings")
        } else {
            address.to_string()
        };
        let mut rows = vec![
            Row::new(title.clone(), detail)
                .tone(tone)
                .copy(format!("{title} ({address})"))
                .more("Copy address", Effect::Copy(address.to_string()))
                .more("Ping again", Effect::Start)
                .more("Keep pinging in a terminal", keep.clone()),
        ];
        rows.extend(times.iter().enumerate().map(|(i, time)| {
            let answer = time.map_or_else(|| "no answer".into(), milliseconds);
            Row::new(format!("Reply {}", i + 1), answer)
        }));
        Output::rows(rows)
    };
    for round in 0..4 {
        if round > 0 {
            std::thread::sleep(std::time::Duration::from_millis(400));
        }
        if (ask.cancelled)() {
            break;
        }
        times.push(echo(address));
        (ask.report)(show(&times));
    }
    show(&times)
}

#[derive(Debug, Default, PartialEq, Eq)]
struct SshHost {
    alias: String,
    name: String,
    user: String,
    port: String,
}

/// The named hosts in an OpenSSH client configuration.
fn ssh_hosts(config: &str) -> Vec<SshHost> {
    let mut hosts: Vec<SshHost> = Vec::new();
    // Hosts that the current block applies to.
    let mut block = 0..0;
    for line in config.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let (key, value) = line.split_once([' ', '\t', '=']).unwrap_or((line, ""));
        let value = value.trim_start_matches([' ', '\t', '=']).trim().trim_matches('"');
        let set = |hosts: &mut Vec<SshHost>, field: fn(&mut SshHost) -> &mut String| {
            for host in &mut hosts[block.clone()] {
                let field = field(host);
                // The first value counts, as in OpenSSH.
                if field.is_empty() {
                    value.clone_into(field);
                }
            }
        };
        match key.to_ascii_lowercase().as_str() {
            "host" => {
                let start = hosts.len();
                let named = value.split_whitespace().filter(|a| !a.contains(['*', '?', '!']));
                hosts.extend(named.map(|alias| SshHost { alias: alias.into(), ..SshHost::default() }));
                block = start..hosts.len();
            }
            "match" => block = 0..0,
            "hostname" => set(&mut hosts, |h| &mut h.name),
            "user" => set(&mut hosts, |h| &mut h.user),
            "port" => set(&mut hosts, |h| &mut h.port),
            _ => {}
        }
    }
    hosts
}

/// `alias`, `host` or `user@host`; nothing that ssh or cmd.exe would read as an
/// option or a second command.
fn is_ssh_target(text: &str) -> bool {
    let fine = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '@');
    !text.is_empty() && !text.starts_with('-') && text.chars().all(fine)
}

pub fn ssh(ask: &Ask) -> Output {
    let client = os::windows_folder().join(r"System32\OpenSSH\ssh.exe");
    let client = if client.is_file() { client.to_string_lossy().into_owned() } else { "ssh".into() };
    let connect = |target: &str| terminal(&format!("{client} {target}"));
    let config = std::env::var("USERPROFILE").map(|home| format!(r"{home}\.ssh\config")).unwrap_or_default();
    let hosts = ssh_hosts(&std::fs::read_to_string(&config).unwrap_or_default());
    let wanted = ask.query.to_lowercase();
    let mut rows: Vec<Row> = hosts
        .iter()
        .filter(|h| is_ssh_target(&h.alias))
        .filter(|h| h.alias.to_lowercase().contains(&wanted) || h.name.to_lowercase().contains(&wanted))
        .map(|h| {
            let user = if h.user.is_empty() { String::new() } else { format!("{}@", h.user) };
            let port = if h.port.is_empty() { String::new() } else { format!(" port {}", h.port) };
            let name = if h.name.is_empty() { &h.alias } else { &h.name };
            let mut row = Row::new(h.alias.clone(), format!("{user}{name}{port}"))
                .enter("Connect", connect(&h.alias))
                .more("Copy address", Effect::Copy(name.clone()));
            if host(name).is_some() {
                row = row.more("Ping it", Effect::Input(format!("ping {name}")));
            }
            row
        })
        .collect();
    rows.sort_by_key(|r| !r.title.eq_ignore_ascii_case(ask.query));
    if is_ssh_target(ask.query) && !hosts.iter().any(|h| h.alias.eq_ignore_ascii_case(ask.query)) {
        let row = Row::new(format!("Connect to {}", ask.query), "Not in your SSH configuration");
        rows.push(row.enter("Connect", connect(ask.query)));
    }
    if rows.is_empty() {
        return Output::hint("ssh user@server", "Hosts from ~/.ssh/config appear here");
    }
    Output::rows(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toolbox::{Task, run_once};
    use std::net::{TcpListener, UdpSocket};

    #[test]
    fn finds_this_process_by_port() {
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let number = tcp.local_addr().unwrap().port();
        let row = run_once(&mut port, &number.to_string(), false).rows.remove(0);
        assert!(row.title.starts_with(&number.to_string()), "{}", row.title);
        assert!(row.detail.contains("this PC only"), "{}", row.detail);
        assert_eq!(row.effect, Effect::Copy(std::process::id().to_string()));
        // It must not offer to end itself.
        assert!(!row.more.iter().any(|c| matches!(c.effect, Effect::Do(Task::EndProcess(_)))));
        drop(tcp);
        let udp = UdpSocket::bind("[::1]:0").unwrap();
        let number = udp.local_addr().unwrap().port();
        assert!(
            run_once(&mut port, &number.to_string(), false).rows.iter().any(|r| r.detail.contains("UDP"))
        );
    }

    #[test]
    fn port_numbers_are_checked() {
        assert!(run_once(&mut port, "0", false).hint && run_once(&mut port, "70000", false).hint);
        assert_eq!(port_of(0x901F), 8080);
        assert!(!run_once(&mut port, "", false).rows.is_empty());
    }

    #[test]
    fn this_pc_has_a_name() {
        assert!(run_once(&mut ip, "", false).rows.iter().any(|r| r.detail == "Name of this PC"));
    }

    #[test]
    fn hosts_are_taken_apart_safely() {
        assert_eq!(host("https://example.com/a?b"), Some("example.com"));
        assert_eq!(host("nas:8080"), Some("nas"));
        assert_eq!(host("::1"), Some("::1"));
        for bad in ["", "-t", "a b", "a&calc", "a|b", "%PATH%", "\"x"] {
            assert_eq!(host(bad), None, "{bad}");
        }
    }

    #[test]
    fn pings_this_pc() {
        assert!(echo("127.0.0.1".parse().unwrap()).is_some());
        assert!(echo("::1".parse().unwrap()).is_some());
        assert_eq!(run_once(&mut ping, "localhost", false).rows[0].effect, Effect::Start);
    }

    #[test]
    fn ssh_configuration() {
        let hosts = ssh_hosts(
            "# work\nHost web web-old\n  HostName 10.0.0.4\n  User deploy\n  User other\nHost *\n User all\n\
             Host=db\n\tPort = 2222\nMatch host x\n User y\n",
        );
        let find = |alias: &str| hosts.iter().find(|h| h.alias == alias).unwrap();
        assert_eq!(hosts.len(), 3);
        assert_eq!((&*find("web").name, &*find("web-old").user), ("10.0.0.4", "deploy"));
        assert_eq!((&*find("db").port, &*find("db").user), ("2222", ""));
    }

    #[test]
    fn ssh_targets_cannot_carry_commands() {
        assert!(is_ssh_target("me@server-1.local"));
        for bad in ["", "-oProxyCommand=calc", "a b", "a&b", "a\"b", "a%b"] {
            assert!(!is_ssh_target(bad), "{bad}");
        }
    }
}
