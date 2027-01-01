//! Puts the program's icon in the Windows executable, as resource 1: what Explorer, the taskbar
//! and the notifications (src/platform/shell.rs) show. Written here as a compiled resource file,
//! which the MSVC linker takes as it is, so that no resource compiler is needed.

use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=android/apk/build.gradle");
    let version = read_gradle_version().unwrap_or_else(|| std::env::var("CARGO_PKG_VERSION").unwrap_or_default());
    println!("cargo:rustc-env=HERMES_VERSION={version}");
    let target = |name: &str| std::env::var(name).unwrap_or_default();
    if target("CARGO_CFG_TARGET_OS") != "windows" || target("CARGO_CFG_TARGET_ENV") != "msvc" {
        return;
    }
    let icon = std::fs::read("assets/icon.ico").expect("assets/icon.ico");
    let out = Path::new(&target("OUT_DIR")).join("icon.res");
    std::fs::write(&out, resources(&icon)).expect("icon.res");
    println!("cargo:rustc-link-arg-bins={}", out.display());
}

fn read_gradle_version() -> Option<String> {
    let text = std::fs::read_to_string("android/apk/build.gradle").ok()?;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("versionName '")
            && let Some(ver) = rest.strip_suffix('\'')
            && !ver.is_empty()
        {
            return Some(ver.to_string());
        }
    }
    None
}

/// The pictures of an `.ico` file as icon resources, and the group (1) that names them.
fn resources(icon: &[u8]) -> Vec<u8> {
    const ICON: u16 = 3;
    const GROUP: u16 = 14;
    let count = u16::from_le_bytes([icon[4], icon[5]]);
    // A resource file begins with an empty resource.
    let mut out = Vec::new();
    push(&mut out, 0, 0, &[]);
    let mut group = icon[..6].to_vec();
    for at in 0..count {
        let entry = &icon[6 + usize::from(at) * 16..][..16];
        let word = |i: usize| u32::from_le_bytes([entry[i], entry[i + 1], entry[i + 2], entry[i + 3]]) as usize;
        let (size, offset) = (word(8), word(12));
        push(&mut out, ICON, at + 1, &icon[offset..offset + size]);
        // The group has the picture's number where the file has its offset.
        group.extend_from_slice(&entry[..12]);
        group.extend_from_slice(&(at + 1).to_le_bytes());
    }
    push(&mut out, GROUP, 1, &group);
    out
}

fn push(out: &mut Vec<u8>, kind: u16, name: u16, data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&32u32.to_le_bytes());
    for id in [kind, name] {
        out.extend_from_slice(&[0xFF, 0xFF]);
        out.extend_from_slice(&id.to_le_bytes());
    }
    // Data version, memory flags (discardable, as resource compilers say), language, version and
    // characteristics.
    out.extend_from_slice(&0u32.to_le_bytes());
    let flags: u16 = if kind == 0 { 0 } else { 0x1030 };
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&[0; 10]);
    out.extend_from_slice(data);
    out.resize(out.len().next_multiple_of(4), 0);
}
