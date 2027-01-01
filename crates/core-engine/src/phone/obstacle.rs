//! Why a phone does not get through, as far as this PC can tell.

use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::sync::Mutex;
use std::time::Duration;

use super::{firewall, is_cable, is_wireless, network, usual_way};
use crate::toolbox::neighbors::{ask_arp, hosts};
use crate::toolbox::network::{Adapter, adapters};

/// Addresses asked on each side of our own, if the network is that large.
const AROUND: u32 = 127;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Obstacle {
    /// The code leads to this adapter, of a VPN or a virtual machine.
    NoWay(String),
    /// No rule lets phones in.
    FirewallClosed,
    /// A rule keeps them out, left by "Cancel" in Windows' question.
    FirewallBlocks,
    /// Set to block every incoming connection, whatever the rules say.
    FirewallBlocksAll,
    /// Another program, probably this VPN, forbids connections to the router.
    LocalBlocked(Option<String>),
    /// Only the router answers. The phone is somewhere else, or the devices
    /// cannot reach each other.
    Apart { is_wireless: bool },
    /// The Wi-Fi of this PC is weak.
    Weak,
    /// This VPN is on, which can matter.
    Vpn(String),
}

impl Obstacle {
    /// Keeps phones away, and is not just a possibility.
    pub fn is_serious(&self) -> bool {
        !matches!(self, Self::Weak | Self::Vpn(_))
    }
}

fn adapter_of(all: &[Adapter], own: Ipv4Addr) -> Option<(&Adapter, u8)> {
    all.iter().find_map(|a| {
        let (_, prefix) = a.addresses.iter().find(|(ip, _)| *ip == IpAddr::V4(own))?;
        Some((a, *prefix))
    })
}

/// A cable without a router is one to a virtual machine. Wi-Fi without one can
/// be the hotspot of this PC.
fn leads_nowhere(kind: u32, has_router: bool) -> bool {
    !is_wireless(kind) && !(is_cable(kind) && has_router)
}

/// What this PC knows without asking anybody.
pub fn obstacles_here(address: Ipv4Addr) -> Vec<Obstacle> {
    let all = adapters();
    let adapter = adapter_of(&all, address).map(|(a, _)| a);
    let nowhere = adapter.filter(|a| leads_nowhere(a.kind, !a.gateways.is_empty()));
    let mut found: Vec<_> = nowhere.map(|a| Obstacle::NoWay(a.name.clone())).into_iter().collect();
    found.extend(firewall::obstacle());
    found
}

/// What shows only when the network is asked. Takes a few seconds when nobody
/// answers.
pub fn obstacles_around(address: Ipv4Addr) -> Vec<Obstacle> {
    let all = adapters();
    let Some((adapter, prefix)) = adapter_of(&all, address) else { return Vec::new() };
    if leads_nowhere(adapter.kind, !adapter.gateways.is_empty()) {
        return Vec::new();
    }
    let usual = usual_way().filter(|ip| *ip != IpAddr::V4(address));
    let vpn = all
        .iter()
        .find(|a| a.addresses.iter().any(|(ip, _)| Some(*ip) == usual))
        .filter(|a| !is_cable(a.kind) && !is_wireless(a.kind))
        .map(|a| a.name.clone());
    let mut found = Vec::new();
    if adapter.gateways.iter().any(|router| is_forbidden(*router)) {
        found.push(Obstacle::LocalBlocked(vpn.clone()));
    } else if sees_others(adapter, address, prefix) == Some(false) {
        found.push(Obstacle::Apart { is_wireless: is_wireless(adapter.kind) });
    }
    if network::signal(address).is_some_and(|bars| bars <= 1) {
        found.push(Obstacle::Weak);
    }
    if let Some(vpn) = vpn
        && !found.iter().any(|o| matches!(o, Obstacle::LocalBlocked(_)))
    {
        found.push(Obstacle::Vpn(vpn));
    }
    found
}

/// Whether this PC itself forbids it. A router that refuses, or says nothing,
/// is something else.
fn is_forbidden(router: IpAddr) -> bool {
    router.is_ipv4()
        && TcpStream::connect_timeout(&SocketAddr::new(router, 80), Duration::from_secs(1))
            .is_err_and(|e| e.kind() == ErrorKind::PermissionDenied)
}

/// Whether anything but the router is there. Devices answer this question even
/// when their firewall blocks everything else. `None` if it cannot be asked.
fn sees_others(adapter: &Adapter, own: Ipv4Addr, prefix: u8) -> Option<bool> {
    let all = hosts(own, prefix)?;
    let me = u32::from(own);
    let near = (*all.start()).max(me.saturating_sub(AROUND))..=(*all.end()).min(me.saturating_add(AROUND));
    let is_router = |ip: Ipv4Addr| adapter.gateways.contains(&IpAddr::V4(ip));
    let found = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for ip in near.map(Ipv4Addr::from).filter(|ip| *ip != own) {
            let found = &found;
            // Each of them only waits.
            let _ = std::thread::Builder::new().stack_size(128 * 1024).spawn_scoped(scope, move || {
                if let Some(mac) = ask_arp(ip) {
                    found.lock().expect("nobody panics here").push((ip, mac));
                }
            });
        }
    });
    let found = found.into_inner().ok()?;
    // A router may answer in the name of others.
    let routers: Vec<_> = found.iter().filter(|(ip, _)| is_router(*ip)).map(|(_, mac)| *mac).collect();
    Some(found.iter().any(|(_, mac)| !routers.contains(mac)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_networks_have_phones() {
        const TUNNEL: u32 = 53;
        assert!(!leads_nowhere(71, true) && !leads_nowhere(71, false) && !leads_nowhere(6, true));
        assert!(leads_nowhere(6, false) && leads_nowhere(TUNNEL, true));
    }

    #[test]
    fn possible_causes_are_not_serious() {
        assert!(Obstacle::Apart { is_wireless: true }.is_serious());
        assert!(!Obstacle::Weak.is_serious() && !Obstacle::Vpn("x".into()).is_serious());
    }

    #[test]
    fn an_address_that_is_gone_is_no_problem() {
        assert_eq!(obstacles_around(Ipv4Addr::new(192, 0, 2, 7)), []);
    }
}
