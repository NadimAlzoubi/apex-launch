//! Phones that may come back without a new code, and the networks where they may.
//!
//! Each phone has a secret of its own in the address behind its icon. Only a hash
//! of it is kept here, so the file cannot be used to get in. The same goes for the
//! password that all other phones are asked for.

use std::net::Ipv4Addr;
use std::path::PathBuf;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use super::network::Network;
use crate::os::Moment;
use crate::{hash, os, seal};

/// Always the same one, because it is part of the address behind the icon.
const PORT: u16 = 47_815;
const MOST_PHONES: usize = 20;
const LONGEST_NAME: usize = 40;
const SHORTEST_PASSWORD: usize = 6;
pub(super) const LONGEST_PASSWORD: usize = 200;
/// Phones from before this connected without encryption, so others may have
/// seen their secrets. They have to be trusted again.
const VERSION: u8 = 2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub name: String,
    /// The SHA-256 of its secret.
    pub key: String,
    /// Dates.
    pub added: String,
    pub seen: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Known {
    version: u8,
    port: u16,
    password: Option<String>,
    networks: Vec<Network>,
    phones: Vec<Device>,
}

impl Default for Known {
    fn default() -> Self {
        Self { version: 0, port: PORT, password: None, networks: Vec::new(), phones: Vec::new() }
    }
}

type Look = dyn Fn() -> Vec<(Ipv4Addr, Network)> + Send + Sync;

pub struct Trust {
    file: PathBuf,
    known: Mutex<Known>,
    look: Box<Look>,
}

/// More bits than anybody can try: it is good for a long time.
fn secret() -> Result<String, String> {
    Ok(super::secret()? + &super::secret()?)
}

/// A name that is short and looks like one: nothing that turns the letters
/// around it, or hides.
pub(super) fn clean(name: &str) -> String {
    let is_hidden = |c: char| matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}');
    let name: String =
        name.chars().filter(|c| !c.is_control() && !is_hidden(*c)).take(LONGEST_NAME).collect();
    if name.trim().is_empty() { "Phone".into() } else { name.trim().into() }
}

impl Trust {
    /// `file` keeps what is known; it need not exist yet.
    pub fn new(file: PathBuf) -> Self {
        Self::with_networks(file, PORT, super::network::current)
    }

    /// `port` is for a file that does not exist yet.
    pub(super) fn with_networks(
        file: PathBuf,
        port: u16,
        look: impl Fn() -> Vec<(Ipv4Addr, Network)> + Send + Sync + 'static,
    ) -> Self {
        // An unreadable file trusts nobody.
        let known = std::fs::read_to_string(&file).ok().and_then(|text| toml::from_str(&text).ok());
        let mut known = known.unwrap_or(Known { port, ..Known::default() });
        if known.version < VERSION {
            known.phones.clear();
            known.version = VERSION;
        }
        Self { file, known: Mutex::new(known), look: Box::new(look) }
    }

    /// Change what is known, on the disk first.
    fn change<T>(&self, change: impl FnOnce(&mut Known) -> T) -> Result<T, String> {
        let mut known = self.known.lock();
        let mut new = known.clone();
        let result = change(&mut new);
        if new != *known {
            let failed = |e: String| format!("Not saved: {e}");
            let text = toml::to_string(&new).map_err(|e| failed(e.to_string()))?;
            let part = self.file.with_extension("new");
            std::fs::write(&part, text)
                .and_then(|()| std::fs::rename(&part, &self.file))
                .map_err(|e| failed(e.to_string()))?;
            *known = new;
        }
        Ok(result)
    }

    pub fn phones(&self) -> Vec<Device> {
        self.known.lock().phones.clone()
    }

    /// The network that an address of this PC belongs to.
    pub fn network(&self, address: Ipv4Addr) -> Option<Network> {
        (self.look)().into_iter().find(|(a, _)| *a == address).map(|(_, network)| network)
    }

    pub fn allows(&self, network: &Network) -> bool {
        self.known.lock().networks.iter().any(|n| n.id == network.id)
    }

    pub(super) fn set_allowed(&self, network: &Network, allowed: bool) -> Result<(), String> {
        self.change(|known| {
            known.networks.retain(|n| n.id != network.id);
            if allowed {
                known.networks.push(network.clone());
            }
        })
    }

    /// Saves asking Windows for the networks.
    pub(super) fn has_networks(&self) -> bool {
        !self.known.lock().networks.is_empty()
    }

    /// Addresses of this PC where trusted phones may connect now.
    pub(super) fn open_addresses(&self) -> Vec<Ipv4Addr> {
        {
            let known = self.known.lock();
            if known.phones.is_empty() || known.networks.is_empty() {
                return Vec::new();
            }
        }
        (self.look)().into_iter().filter(|(_, n)| self.allows(n)).map(|(a, _)| a).collect()
    }

    /// Is there anything to wait for?
    pub fn is_used(&self) -> bool {
        let known = self.known.lock();
        !known.phones.is_empty() && !known.networks.is_empty()
    }

    pub(super) fn port(&self) -> u16 {
        self.known.lock().port
    }

    pub fn has_password(&self) -> bool {
        self.known.lock().password.is_some()
    }

    /// What phones that are not trusted are asked for; `None` for nothing.
    pub(super) fn set_password(&self, password: Option<&str>) -> Result<(), String> {
        let password = match password {
            Some(password) if password.chars().count() < SHORTEST_PASSWORD => {
                return Err("The password needs at least 6 characters".into());
            }
            Some(password) if password.len() > LONGEST_PASSWORD => return Err("Too large".into()),
            Some(password) => Some(seal::of_password(password)?),
            None => None,
        };
        self.change(|known| known.password = password)
    }

    pub(super) fn is_password(&self, password: &str) -> bool {
        let known = self.known.lock().password.clone();
        known.is_some_and(|known| seal::is_password(password, &known))
    }

    /// Beside the list of phones.
    pub(super) fn identity(&self) -> Result<super::tls::Identity, String> {
        #[cfg(test)]
        return Ok(super::tls::Identity::for_tests());
        #[cfg(not(test))]
        super::tls::Identity::load(&self.file.with_file_name("phone.key"))
    }

    /// The secret for a new phone.
    pub(super) fn add(&self, name: &str) -> Result<String, String> {
        let secret = secret()?;
        let key = hash::hex_of(secret.as_bytes()).ok_or("Windows cannot compute SHA-256")?;
        let name = clean(name);
        let today = Moment::now().date();
        self.change(|known| {
            if known.phones.len() >= MOST_PHONES {
                return Err("Too many trusted phones. Remove one first".to_owned());
            }
            let is_free = |name: &str| known.phones.iter().all(|p| p.name != name);
            let mut names = std::iter::once(name.to_owned()).chain((2..).map(|n| format!("{name} {n}")));
            let name = names.find(|n| is_free(n)).unwrap_or_default();
            known.phones.push(Device { name, key, added: today.clone(), seen: today });
            Ok(())
        })??;
        Ok(secret)
    }

    /// Take back what [`Self::add`] did.
    pub(super) fn take_back(&self, secret: &str) -> Result<(), String> {
        self.remove(&hash::hex_of(secret.as_bytes()).unwrap_or_default())
    }

    pub(super) fn remove(&self, key: &str) -> Result<(), String> {
        self.change(|known| known.phones.retain(|p| p.key != key))
    }

    /// Whether this is the secret of a trusted phone, whose visit is noted.
    pub(super) fn admits(&self, secret: &str) -> bool {
        let Some(key) = hash::hex_of(secret.as_bytes()) else { return false };
        let today = Moment::now().date();
        let last = self.known.lock().phones.iter().find(|p| p.key == key).map(|p| p.seen.clone());
        let Some(last) = last else { return false };
        if last != today {
            // Once a day; without it the phone comes in all the same.
            let _ = self.change(|known| {
                for phone in known.phones.iter_mut().filter(|p| p.key == key) {
                    phone.seen.clone_from(&today);
                }
            });
        }
        true
    }
}

/// The name of this PC on the local network, which stays when its address does
/// not. Windows answers to it, and so far iPhones and newer Androids ask.
pub(super) fn local_name() -> Option<String> {
    let key = os::Key::open(os::Hive::Machine, r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters")?;
    let name = key.value("Hostname")?.text()?;
    let is_plain = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    is_plain.then(|| format!("{}.local", name.to_ascii_lowercase()))
}
