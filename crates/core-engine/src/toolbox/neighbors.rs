//! `arp` and `scan`: devices on the local network.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::ops::RangeInclusive;

use rayon::prelude::*;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIpNetTable2, MIB_IPNET_TABLE2, SendARP,
};
use windows_sys::Win32::Networking::WinSock::AF_INET;

use super::network::{Adapter, adapters, mac_text};
use super::{Ask, Effect, Output, Row, Tone};

/// Built from the public IEEE registry: `vendor<TAB>prefixes` lines, deflated.
const VENDORS: &[u8] = include_bytes!("../../assets/oui.bin");
/// Larger networks would take minutes and look like an attack.
const MAX_HOSTS: u32 = 1024;
const AT_ONCE: usize = 64;

type Mac = [u8; 6];

/// Unpacked for one listing and then dropped again.
struct Vendors(HashMap<[u8; 3], String>);

impl Vendors {
    fn load() -> Self {
        let text = miniz_oxide::inflate::decompress_to_vec(VENDORS).unwrap_or_default();
        let mut found = HashMap::new();
        for (name, prefixes) in String::from_utf8_lossy(&text).lines().filter_map(|l| l.split_once('\t')) {
            for prefix in prefixes.as_bytes().as_chunks::<6>().0 {
                let number = std::str::from_utf8(prefix).ok().and_then(|p| u32::from_str_radix(p, 16).ok());
                if let Some(number) = number {
                    let [_, a, b, c] = number.to_be_bytes();
                    found.insert([a, b, c], name.to_owned());
                }
            }
        }
        Self(found)
    }

    fn of(&self, mac: Mac) -> &str {
        // Phones make up an address for every network.
        if mac[0] & 2 != 0 {
            return "private address (phone, virtual machine)";
        }
        self.0.get(&[mac[0], mac[1], mac[2]]).map_or("unknown vendor", |v| v)
    }
}

fn table() -> Vec<(Ipv4Addr, Mac)> {
    let mut table: *mut MIB_IPNET_TABLE2 = std::ptr::null_mut();
    let mut found = Vec::new();
    // SAFETY: on success the table holds NumEntries rows and is freed once.
    unsafe {
        if GetIpNetTable2(AF_INET, &mut table) != 0 {
            return found;
        }
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
        for row in rows.iter().filter(|r| r.PhysicalAddressLength == 6) {
            let address = Ipv4Addr::from(row.Address.Ipv4.sin_addr.S_un.S_addr.to_ne_bytes());
            let mac: Mac = row.PhysicalAddress[..6].try_into().expect("six bytes");
            found.push((address, mac));
        }
        FreeMibTable(table.cast());
    }
    found
}

/// Real devices only, each once, in order.
fn devices(mut found: Vec<(Ipv4Addr, Mac)>) -> Vec<(Ipv4Addr, Mac)> {
    // The lowest bit marks group addresses.
    found.retain(|(ip, mac)| mac[0] & 1 == 0 && *mac != [0; 6] && !ip.is_multicast() && !ip.is_broadcast());
    found.sort();
    found.dedup();
    found
}

fn list(found: Vec<(Ipv4Addr, Mac)>, adapters: &[Adapter], query: &str) -> Vec<Row> {
    let vendors = Vendors::load();
    let gateways: Vec<Ipv4Addr> = adapters
        .iter()
        .flat_map(|a| &a.gateways)
        .filter_map(|g| if let std::net::IpAddr::V4(g) = g { Some(*g) } else { None })
        .collect();
    let found = devices(found);
    let mut macs_of: HashMap<Ipv4Addr, usize> = HashMap::new();
    let mut ips_of: HashMap<Mac, usize> = HashMap::new();
    for (ip, mac) in &found {
        *macs_of.entry(*ip).or_default() += 1;
        *ips_of.entry(*mac).or_default() += 1;
    }
    let wanted = query.to_lowercase().replace(':', "-");
    let mut rows: Vec<Row> = found
        .into_iter()
        .map(|(ip, mac)| {
            let text = mac_text(&mac);
            let mut row = Row::new(ip.to_string(), format!("{text} · {}", vendors.of(mac)))
                .copy(ip.to_string())
                .more("Copy MAC", Effect::Copy(text))
                .more("Ping it", Effect::Input(format!("ping {ip}")));
            if macs_of[&ip] > 1 {
                row.detail.push_str(" · IP CONFLICT: two devices use this address");
                row.tone = Tone::Warning;
            } else if ips_of[&mac] > 1 {
                row.detail.push_str(&format!(" · has {} addresses", ips_of[&mac]));
            }
            if gateways.contains(&ip) {
                row.detail.push_str(" · gateway");
            }
            row
        })
        .collect();
    rows.retain(|r| format!("{} {}", r.title, r.detail).to_lowercase().contains(&wanted));
    rows.sort_by_key(|r| r.tone != Tone::Warning);
    rows
}

pub fn arp(ask: &Ask) -> Output {
    let mut rows = list(table(), &adapters(), ask.query);
    if rows.is_empty() {
        rows.push(Row::new("No devices known", "This PC has not talked to a matching one yet"));
    }
    rows.push(Row::new("Look for more devices", "scan").enter("Scan", Effect::Input("scan".into())));
    Output::rows(rows)
}

/// All host addresses of a network, without this PC's own.
pub(crate) fn hosts(own: Ipv4Addr, prefix: u8) -> Option<RangeInclusive<u32>> {
    if !(16..=30).contains(&prefix) {
        return None;
    }
    let mask = u32::MAX << (32 - prefix);
    let (first, last) = (u32::from(own) & mask, u32::from(own) | !mask);
    (last - first <= MAX_HOSTS).then_some(first + 1..=last - 1)
}

pub(crate) fn ask_arp(ip: Ipv4Addr) -> Option<Mac> {
    let mut mac = [0u8; 8];
    let mut length = 6u32;
    // SAFETY: up to `length` bytes are written, and the buffer has eight.
    let code = unsafe { SendARP(u32::from_ne_bytes(ip.octets()), 0, mac.as_mut_ptr().cast(), &mut length) };
    (code == 0 && length == 6).then(|| mac[..6].try_into().expect("six bytes"))
}

pub fn scan(ask: &Ask) -> Output {
    let adapters = adapters();
    let network = adapters.iter().filter(|a| !a.gateways.is_empty()).find_map(|a| {
        a.addresses.iter().find_map(|(ip, prefix)| match ip {
            std::net::IpAddr::V4(ip) => Some((a.name.clone(), *ip, *prefix)),
            std::net::IpAddr::V6(_) => None,
        })
    });
    let Some((name, own, prefix)) = network else {
        return Output::problem("Not connected to an IPv4 network", "");
    };
    let Some(range) = hosts(own, prefix) else {
        return Output::problem(
            format!("The network {own}/{prefix} is too large to scan"),
            format!("At most {MAX_HOSTS} addresses. “arp” shows the devices already known"),
        );
    };
    let count = range.clone().count();
    if !ask.started {
        let row = Row::new(format!("Scan {count} addresses on {name}"), format!("{own}/{prefix}"));
        return Output::one(row.enter("Start", Effect::Start));
    }
    ask.working(&format!("Asking {count} addresses"));
    // The calls mostly wait, so many more threads than cores are fine.
    let Ok(pool) = rayon::ThreadPoolBuilder::new().num_threads(AT_ONCE).build() else {
        return Output::problem("The scan could not start", "");
    };
    let cancelled = ask.cancelled;
    let mut found: Vec<(Ipv4Addr, Mac)> = pool.install(|| {
        range
            .into_par_iter()
            .map(Ipv4Addr::from)
            .filter(|ip| *ip != own && !cancelled())
            .filter_map(|ip| ask_arp(ip).map(|mac| (ip, mac)))
            .collect()
    });
    // Seen before but silent now, or a second device on one address.
    let answered = found.len();
    found.extend(
        table()
            .into_iter()
            .filter(|(ip, mac)| found.iter().any(|(other, other_mac)| other == ip && other_mac != mac))
            .collect::<Vec<_>>(),
    );
    let mut rows = list(found, &adapters, ask.query);
    if rows.is_empty() {
        rows.push(Row::new("No other device answered", "Guest networks often hide devices from each other"));
    }
    Output::rows(rows).status(format!("{answered} devices answered"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vendors_are_looked_up() {
        let vendors = Vendors::load();
        assert!(vendors.0.len() > 30_000);
        assert!(vendors.of([0x00, 0x00, 0x0C, 1, 2, 3]).contains("Cisco"));
        assert!(vendors.of([0xDA, 0, 0, 1, 2, 3]).contains("private"));
    }

    #[test]
    fn conflicts_come_first() {
        let ip = |last| Ipv4Addr::new(192, 168, 1, last);
        let mac = |last| [0, 0, 0x0C, 0, 0, last];
        let found =
            vec![(ip(2), mac(2)), (ip(9), mac(3)), (ip(9), mac(4)), (ip(255), [0xFF; 6]), (ip(2), mac(2))];
        let rows = list(found, &[], "");
        assert_eq!(rows.len(), 3);
        assert!(rows[0].title == "192.168.1.9" && rows[0].detail.contains("CONFLICT"));
        assert!(!rows[2].detail.contains("CONFLICT"));
    }

    #[test]
    fn network_ranges() {
        let own = Ipv4Addr::new(192, 168, 1, 20);
        assert_eq!(hosts(own, 24).unwrap().count(), 254);
        assert_eq!(hosts(own, 30).unwrap().count(), 2);
        assert_eq!(hosts(own, 16), None);
        assert_eq!(hosts(own, 32), None);
    }

    #[test]
    fn the_table_can_be_read() {
        // May be empty on a PC without a network; must not fail.
        list(table(), &adapters(), "");
    }
}
