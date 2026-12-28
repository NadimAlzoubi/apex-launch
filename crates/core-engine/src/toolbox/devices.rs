//! `com` and `usb`: connected ports and peripherals.

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_ALLCLASSES, DIGCF_PRESENT, HDEVINFO, SETUP_DI_REGISTRY_PROPERTY, SP_DEVINFO_DATA, SPDRP_CLASS,
    SPDRP_DEVICEDESC, SPDRP_FRIENDLYNAME, SPDRP_MFG, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo,
    SetupDiGetClassDevsW, SetupDiGetDeviceInstanceIdW, SetupDiGetDeviceRegistryPropertyW,
};

use super::{Ask, Effect, Output, Row, Tone};
use crate::os::{self, wide};

struct Devices(HDEVINFO);

impl Drop for Devices {
    fn drop(&mut self) {
        // SAFETY: owned and valid by construction.
        unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

struct Device {
    name: String,
    maker: String,
    class: String,
    id: String,
}

/// Connected devices, optionally only those of one bus such as `USB`.
fn devices(bus: Option<&str>) -> Vec<Device> {
    let bus = bus.map(wide);
    let filter = bus.as_ref().map_or(std::ptr::null(), |b| b.as_ptr());
    // SAFETY: the filter is null or NUL-terminated.
    let set = unsafe {
        SetupDiGetClassDevsW(std::ptr::null(), filter, std::ptr::null_mut(), DIGCF_PRESENT | DIGCF_ALLCLASSES)
    };
    if set == -1 {
        return Vec::new();
    }
    let set = Devices(set);
    let mut found = Vec::new();
    for index in 0.. {
        let mut data = SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
        // SAFETY: `data` has its size set, as the API requires.
        if unsafe { SetupDiEnumDeviceInfo(set.0, index, &mut data) } == 0 {
            break;
        }
        let property = |which: SETUP_DI_REGISTRY_PROPERTY| {
            let mut text = [0u16; 512];
            let size = size_of_val(&text) as u32 - 2;
            // SAFETY: at most `size` bytes are written, leaving a NUL.
            unsafe {
                let none = std::ptr::null_mut();
                SetupDiGetDeviceRegistryPropertyW(
                    set.0,
                    &data,
                    which,
                    none,
                    text.as_mut_ptr().cast(),
                    size,
                    std::ptr::null_mut(),
                )
            };
            os::narrow(&text)
        };
        let mut id = [0u16; 256];
        // SAFETY: the length matches the buffer.
        unsafe {
            SetupDiGetDeviceInstanceIdW(set.0, &data, id.as_mut_ptr(), id.len() as u32, std::ptr::null_mut())
        };
        let friendly = property(SPDRP_FRIENDLYNAME);
        found.push(Device {
            name: if friendly.is_empty() { property(SPDRP_DEVICEDESC) } else { friendly },
            maker: property(SPDRP_MFG),
            class: property(SPDRP_CLASS),
            id: os::narrow(&id),
        });
    }
    found
}

fn row(device: &Device) -> Row {
    let parts = [&device.maker, &device.class].map(|p| if p.starts_with('(') { "" } else { p.as_str() });
    let detail: Vec<&str> = parts.into_iter().filter(|p| !p.is_empty()).collect();
    Row::new(device.name.clone(), detail.join(" · "))
        .copy(device.name.clone())
        .more("Copy hardware ID", Effect::Copy(device.id.clone()))
        .more("Open Device Manager", Effect::Open(os::system_program("devmgmt.msc")))
}

/// `USB Serial Port (COM3)` -> `COM3`
fn port_name(name: &str) -> Option<&str> {
    let inner = name.strip_suffix(')')?.rsplit_once('(')?.1;
    (inner.strip_prefix("COM")?.parse::<u16>().is_ok()).then_some(inner)
}

pub fn com(ask: &Ask) -> Output {
    let wanted = ask.query.to_lowercase();
    let mut rows: Vec<(u16, Row)> = devices(None)
        .iter()
        .filter(|d| d.class.eq_ignore_ascii_case("Ports") && d.name.to_lowercase().contains(&wanted))
        .filter_map(|device| {
            let port = port_name(&device.name)?;
            let mut row = row(device);
            row.title = format!("{port}  {}", device.name.trim_end_matches(&format!("({port})")).trim());
            Some((port[3..].parse().unwrap_or(0), row.copy(port)))
        })
        .collect();
    if rows.is_empty() {
        return Output::one(Row::new(
            "No COM port found",
            "Is the cable plugged in and its driver installed? “usb” lists all devices",
        ));
    }
    rows.sort_by_key(|(number, _)| *number);
    Output::rows(rows.into_iter().map(|(_, row)| row).collect())
}

pub fn usb(ask: &Ask) -> Output {
    let wanted = ask.query.to_lowercase();
    let mut found: Vec<Device> =
        ["USB", "USBSTOR", "USBPRINT"].into_iter().flat_map(|b| devices(Some(b))).collect();
    let plumbing = |d: &Device| {
        let name = d.name.to_lowercase();
        name.contains("hub") || name.contains("composite") || name.contains("host controller")
    };
    found.retain(|d| format!("{} {} {}", d.name, d.maker, d.class).to_lowercase().contains(&wanted));
    found.sort_by_key(|d| (plumbing(d), d.class.to_lowercase(), d.name.to_lowercase()));
    if found.is_empty() {
        return Output::one(Row::new("No matching USB device", ""));
    }
    let count = found.iter().filter(|d| !plumbing(d)).count();
    let rows = found.iter().map(|d| {
        if d.class.is_empty() { row(d).tone(Tone::Warning).more_detail("no driver") } else { row(d) }
    });
    Output::rows(rows.collect()).status(format!("{count} USB devices"))
}

impl Row {
    fn more_detail(mut self, text: &str) -> Self {
        self.detail = if self.detail.is_empty() { text.into() } else { format!("{} · {text}", self.detail) };
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_names() {
        assert_eq!(port_name("USB-SERIAL CH340 (COM12)"), Some("COM12"));
        for other in ["Printer Port (LPT1)", "COM3", "Device (COMx)", ""] {
            assert_eq!(port_name(other), None, "{other}");
        }
    }

    #[test]
    fn devices_have_names() {
        let all = devices(None);
        assert!(all.len() > 5 && all.iter().all(|d| !d.id.is_empty()));
    }
}
