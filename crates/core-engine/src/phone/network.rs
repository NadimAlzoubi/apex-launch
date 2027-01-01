//! Which networks this PC is in, as Windows recognizes them again.

use std::net::Ipv4Addr;

use serde::{Deserialize, Serialize};
use windows::Networking::Connectivity::{
    NetworkAdapter, NetworkInformation, NetworkStatusChangedEventHandler,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Network {
    /// Stays the same when the user or Windows renames it.
    pub id: String,
    /// The name of the Wi-Fi, for example.
    pub name: String,
}

fn id_of(adapter: &NetworkAdapter) -> windows::core::Result<String> {
    Ok(format!("{:?}", adapter.NetworkItem()?.NetworkId()?))
}

/// The addresses of this PC, each with its network.
pub fn current() -> Vec<(Ipv4Addr, Network)> {
    let look = || -> windows::core::Result<Vec<(Ipv4Addr, Network)>> {
        let mut networks = Vec::new();
        for profile in NetworkInformation::GetConnectionProfiles()? {
            // Some have no adapter at the moment.
            let Ok(adapter) = profile.NetworkAdapter() else { continue };
            let (Ok(place), Ok(id)) = (adapter.NetworkAdapterId(), id_of(&adapter)) else { continue };
            let name = profile.ProfileName()?.to_string_lossy();
            networks.push((place, Network { id, name }));
        }
        let mut found = Vec::new();
        for host in NetworkInformation::GetHostNames()? {
            let Ok(place) = host.IPInformation().and_then(|i| i.NetworkAdapter()?.NetworkAdapterId()) else {
                continue;
            };
            let Ok(address) = host.CanonicalName()?.to_string_lossy().parse() else { continue };
            if let Some((_, network)) = networks.iter().find(|(p, _)| *p == place) {
                found.push((address, network.clone()));
            }
        }
        Ok(found)
    };
    look().unwrap_or_default()
}

/// How strong its Wi-Fi is, from 0 to 5; none for a cable.
pub(super) fn signal(address: Ipv4Addr) -> Option<u8> {
    let (_, network) = current().into_iter().find(|(own, _)| *own == address)?;
    NetworkInformation::GetConnectionProfiles().ok()?.into_iter().find_map(|profile| {
        let id = id_of(&profile.NetworkAdapter().ok()?).ok()?;
        (id == network.id).then(|| profile.GetSignalBars().ok()?.Value().ok())?
    })
}

/// Calls back whenever a network comes or goes, as long as it exists.
pub struct Watch(Option<i64>);

impl Watch {
    pub fn new(changed: impl Fn() + Send + 'static) -> Self {
        let handler = NetworkStatusChangedEventHandler::new(move |_| {
            changed();
            Ok(())
        });
        Self(NetworkInformation::NetworkStatusChanged(&handler).ok())
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(token) = self.0 {
            let _ = NetworkInformation::RemoveNetworkStatusChanged(token);
        }
    }
}
