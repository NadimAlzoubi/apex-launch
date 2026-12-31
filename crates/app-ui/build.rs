//! Embeds the icon, version information and manifest.
//!
//! The compiled resource file is written directly, so no `rc.exe` (and no
//! Windows SDK beyond the linker's libraries) is needed.

use std::path::PathBuf;

const ICON: u16 = 3;
const GROUP_ICON: u16 = 14;
const VERSION: u16 = 16;
const MANIFEST: u16 = 24;

const MANIFEST_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges>
    <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
  </requestedPrivileges></security></trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application>
    <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
  </application></compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings>
    <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
  </windowsSettings></application>
</assembly>"#;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/rustydash.ico");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let mut file = Vec::new();
    // An empty entry marks this as a 32-bit resource file.
    resource(&mut file, 0, 0, &[]);
    icons(&mut file, &std::fs::read("assets/rustydash.ico").expect("assets/rustydash.ico"));
    resource(&mut file, VERSION, 1, &version_info());
    resource(&mut file, MANIFEST, 1, MANIFEST_XML.as_bytes());

    let path = PathBuf::from(std::env::var_os("OUT_DIR").expect("set by Cargo")).join("rustydash.res");
    std::fs::write(&path, file).expect("OUT_DIR is writable");
    println!("cargo:rustc-link-arg-bins={}", path.display());
}

fn pad(bytes: &mut Vec<u8>) {
    bytes.resize(bytes.len().next_multiple_of(4), 0);
}

fn resource(file: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    const LANGUAGE_EN_US: u16 = 0x0409;
    let language = if kind == 0 { 0 } else { LANGUAGE_EN_US };
    file.extend((data.len() as u32).to_le_bytes());
    file.extend(32u32.to_le_bytes());
    for value in [0xFFFF, kind, 0xFFFF, id] {
        file.extend(value.to_le_bytes());
    }
    file.extend(0u32.to_le_bytes()); // data version
    file.extend(0u16.to_le_bytes()); // memory flags
    file.extend(language.to_le_bytes());
    file.extend([0; 8]); // version, characteristics
    file.extend(data);
    pad(file);
}

/// Split an .ico file into one ICON resource per image plus their GROUP_ICON.
fn icons(file: &mut Vec<u8>, ico: &[u8]) {
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    let mut group = ico[..6].to_vec();
    for (id, entry) in (1u16..).zip(ico[6..].as_chunks::<16>().0.iter().take(count.into())) {
        let number = |at: usize| u32::from_le_bytes(entry[at..at + 4].try_into().expect("4 bytes")) as usize;
        let (size, offset) = (number(8), number(12));
        resource(file, ICON, id, &ico[offset..offset + size]);
        // Same fields, but the file offset becomes a 16-bit resource id.
        group.extend(&entry[..12]);
        group.extend(id.to_le_bytes());
    }
    resource(file, GROUP_ICON, 1, &group);
}

/// One node of the VS_VERSIONINFO tree.
fn node(key: &str, is_text: bool, value: &[u8], value_length: usize, children: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = vec![0, 0];
    bytes.extend((value_length as u16).to_le_bytes());
    bytes.extend(u16::from(is_text).to_le_bytes());
    bytes.extend(key.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    pad(&mut bytes);
    bytes.extend(value);
    for child in children {
        pad(&mut bytes);
        bytes.extend(child);
    }
    let length = bytes.len() as u16;
    bytes[..2].copy_from_slice(&length.to_le_bytes());
    bytes
}

fn version_info() -> Vec<u8> {
    let version = std::env::var("CARGO_PKG_VERSION").expect("set by Cargo");
    let parts: Vec<u32> = version.split(['.', '-']).filter_map(|p| p.parse().ok()).collect();
    let high = (parts[0] << 16) | parts[1];
    let low = parts[2] << 16;
    let fixed: Vec<u8> = [0xFEEF_04BD, 0x1_0000, high, low, high, low, 0x3F, 0, 0x4_0004, 1, 0, 0, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let strings: Vec<Vec<u8>> = [
        ("CompanyName", "RustyDash"),
        ("FileDescription", "RustyDash"),
        ("FileVersion", &version),
        ("InternalName", "RustyDash"),
        ("LegalCopyright", "MIT License"),
        ("OriginalFilename", "rustydash.exe"),
        ("ProductName", "RustyDash"),
        ("ProductVersion", &version),
    ]
    .into_iter()
    .map(|(key, value)| {
        let units: Vec<u16> = value.encode_utf16().chain([0]).collect();
        let bytes: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
        node(key, true, &bytes, units.len(), &[])
    })
    .collect();
    let table = node("040904b0", true, &[], 0, &strings);
    let translation: Vec<u8> = [0x0409u16, 0x04B0].into_iter().flat_map(u16::to_le_bytes).collect();
    node(
        "VS_VERSION_INFO",
        false,
        &fixed,
        fixed.len(),
        &[
            node("StringFileInfo", true, &[], 0, &[table]),
            node("VarFileInfo", true, &[], 0, &[node("Translation", false, &translation, 4, &[])]),
        ],
    )
}
