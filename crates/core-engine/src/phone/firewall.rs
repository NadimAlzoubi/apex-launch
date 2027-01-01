//! Whether the Windows firewall lets phones reach this program. Only reads.

use windows::Win32::NetworkManagement::WindowsFirewall::{
    INetFwPolicy2, NET_FW_PROFILE_TYPE2, NET_FW_PROFILE2_DOMAIN, NET_FW_PROFILE2_PRIVATE,
    NET_FW_PROFILE2_PUBLIC, NetFwPolicy2,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};

use super::Obstacle;
use crate::os::{Hive, Key, expand_variables};

const RULES: &str = r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules";

/// The kinds of network this PC is in now, where the firewall is switched on.
struct Policy {
    names: Vec<&'static str>,
    blocks_all: bool,
}

fn policy() -> windows::core::Result<Policy> {
    const KINDS: [(NET_FW_PROFILE_TYPE2, &str); 3] = [
        (NET_FW_PROFILE2_DOMAIN, "Domain"),
        (NET_FW_PROFILE2_PRIVATE, "Private"),
        (NET_FW_PROFILE2_PUBLIC, "Public"),
    ];
    // SAFETY: plain COM calls on an object that lives until the end of this
    // function. COM stays ready for the thread, which ends after the check.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let firewall: INetFwPolicy2 = CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER)?;
        let current = firewall.CurrentProfileTypes()?;
        let mut policy = Policy { names: Vec::new(), blocks_all: false };
        for (kind, name) in KINDS.into_iter().filter(|(kind, _)| current & kind.0 != 0) {
            if firewall.get_FirewallEnabled(kind)?.as_bool() {
                policy.names.push(name);
                policy.blocks_all |= firewall.get_BlockAllInboundTraffic(kind)?.as_bool();
            }
        }
        Ok(policy)
    }
}

/// What a rule as Windows stores it (`v2.30|Action=Allow|Active=TRUE|…`) means
/// for connections to this program: `Some(true)` lets them in.
fn verdict(rule: &str, program: &str, networks: &[&str]) -> Option<bool> {
    let all = |name: &str| -> Vec<&str> {
        rule.split('|')
            .filter_map(|part| part.split_once('='))
            .filter(|(key, _)| *key == name)
            .map(|(_, value)| value)
            .collect()
    };
    let is = |name: &str, value: &str| all(name).first().is_some_and(|v| v.eq_ignore_ascii_case(value));
    let app = expand_variables(all("App").first()?, |name| std::env::var(name).ok());
    let kinds = all("Profile");
    let applies = is("Active", "TRUE")
        && is("Dir", "In")
        && app.to_lowercase() == program.to_lowercase()
        && all("Protocol").first().is_none_or(|p| *p == "6")
        && (kinds.is_empty() || kinds.iter().any(|k| networks.contains(k)));
    applies.then(|| is("Action", "Allow"))
}

/// Nothing when it cannot be read: better silent than wrong.
pub(super) fn obstacle() -> Option<Obstacle> {
    let policy = policy().ok()?;
    if policy.names.is_empty() {
        return None;
    }
    if policy.blocks_all {
        return Some(Obstacle::FirewallBlocksAll);
    }
    let program = std::env::current_exe().ok()?.display().to_string();
    let rules = Key::open(Hive::Machine, RULES)?.values();
    let verdicts: Vec<bool> =
        rules.iter().filter_map(|r| verdict(&r.text()?, &program, &policy.names)).collect();
    // One that blocks wins over any that allows.
    if verdicts.contains(&false) {
        Some(Obstacle::FirewallBlocks)
    } else if verdicts.is_empty() && !rules.is_empty() {
        Some(Obstacle::FirewallClosed)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_are_understood() {
        let ours = r"C:\Programs\RustyDash\rustydash.exe";
        let ask = |rule: &str| verdict(rule, ours, &["Public"]);
        let rule = |action: &str, more: &str| {
            format!(
                r"v2.30|Action={action}|Active=TRUE|Dir=In|App=c:\programs\rustydash\RustyDash.exe|{more}Name=x|"
            )
        };
        assert_eq!(ask(&rule("Allow", "Protocol=6|RA4=LocalSubnet|")), Some(true));
        assert_eq!(ask(&rule("Block", "Protocol=6|Profile=Private|Profile=Public|")), Some(false));
        assert_eq!(ask(&rule("Allow", "")), Some(true));
        // For other networks, another protocol, switched off, outwards, or of another program.
        assert_eq!(ask(&rule("Allow", "Profile=Private|")), None);
        assert_eq!(ask(&rule("Block", "Protocol=17|")), None);
        assert_eq!(ask(&rule("Allow", "").replace("TRUE", "FALSE")), None);
        assert_eq!(ask(&rule("Allow", "").replace("Dir=In", "Dir=Out")), None);
        assert_eq!(ask(&rule("Allow", "").replace("programs", "other")), None);
        assert_eq!(ask("v2.30|Action=Allow|Active=TRUE|Dir=In|Name=no program|"), None);
    }

    #[test]
    fn this_pc_can_be_asked() {
        let policy = policy().unwrap();
        assert!(policy.names.len() <= 3);
        assert!(!Key::open(Hive::Machine, RULES).unwrap().values().is_empty());
    }
}
