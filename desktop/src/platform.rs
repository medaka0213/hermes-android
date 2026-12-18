//! What the desktop program does with its system: keeps the saved sign-in and opens links.
//!
//! The sign-in is a file of the user's own. On Windows it is encrypted for the user (data
//! protection, DPAPI); elsewhere it is readable only by the user (mode 0600). It holds session
//! cookies, never the password.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use hermes_core::session::Vault;

#[derive(Debug)]
struct FileVault {
    path: PathBuf,
}

/// Where this user's files of the program go, or `None` when the system names no place.
fn dir() -> Option<PathBuf> {
    let env = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let dir = if cfg!(windows) {
        env("APPDATA")?.join("Hermes Lite")
    } else if cfg!(target_os = "macos") {
        env("HOME")?.join("Library/Application Support/Hermes Lite")
    } else {
        env("XDG_CONFIG_HOME").or_else(|| env("HOME").map(|h| h.join(".config")))?.join("hermes-lite")
    };
    Some(dir)
}

/// The vault for this user, or `None` when the system names no place for it.
pub fn vault() -> Option<Arc<dyn Vault>> {
    Some(Arc::new(FileVault { path: dir()?.join("login") }))
}

pub fn settings_path() -> Option<PathBuf> {
    Some(dir()?.join("settings.json"))
}

impl Vault for FileVault {
    fn load(&self) -> Option<Vec<u8>> {
        unprotect(&fs::read(&self.path).ok()?)
    }

    fn store(&self, data: &[u8]) -> Result<(), String> {
        let failed = |e: std::io::Error| format!("サインインの状態を保存できませんでした（{}）", e.kind());
        let sealed = protect(data).ok_or("サインインの状態を暗号化できませんでした")?;
        let dir = self.path.parent().ok_or("保存先がありません")?;
        create_dir(dir).map_err(failed)?;
        // Written aside and renamed over the old one, so a half-written file is never read.
        let part = self.path.with_extension("part");
        let _ = fs::remove_file(&part);
        write_private(&part, &sealed).map_err(failed)?;
        fs::rename(&part, &self.path).map_err(failed)
    }

    fn clear(&self) -> Result<(), String> {
        hermes_core::session::remove_file(&self.path)
    }
}

#[cfg(unix)]
fn create_dir(dir: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)
}

#[cfg(not(unix))]
fn create_dir(dir: &std::path::Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)
}

#[cfg(unix)]
fn write_private(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?.write_all(data)
}

#[cfg(not(unix))]
fn write_private(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    fs::write(path, data)
}

#[cfg(windows)]
mod dpapi {
    use std::ffi::c_void;

    #[repr(C)]
    pub struct Blob {
        pub len: u32,
        pub data: *mut u8,
    }

    /// Never shows a dialog.
    pub const UI_FORBIDDEN: u32 = 0x1;

    #[link(name = "crypt32")]
    unsafe extern "system" {
        pub fn CryptProtectData(
            input: *const Blob,
            description: *const u16,
            entropy: *const Blob,
            reserved: *mut c_void,
            prompt: *mut c_void,
            flags: u32,
            output: *mut Blob,
        ) -> i32;
        pub fn CryptUnprotectData(
            input: *const Blob,
            description: *mut *mut u16,
            entropy: *const Blob,
            reserved: *mut c_void,
            prompt: *mut c_void,
            flags: u32,
            output: *mut Blob,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn LocalFree(memory: *mut c_void) -> *mut c_void;
    }

    /// Runs `call` on `data` and copies out what it allocated.
    pub fn transform(data: &[u8], call: impl FnOnce(*const Blob, *mut Blob) -> i32) -> Option<Vec<u8>> {
        let input = Blob { len: u32::try_from(data.len()).ok()?, data: data.as_ptr().cast_mut() };
        let mut output = Blob { len: 0, data: std::ptr::null_mut() };
        if call(&input, &mut output) == 0 || output.data.is_null() {
            return None;
        }
        // SAFETY: on success `output` is `len` bytes the call allocated, freed here once.
        let result = unsafe {
            let copy = std::slice::from_raw_parts(output.data, output.len as usize).to_vec();
            LocalFree(output.data.cast());
            copy
        };
        Some(result)
    }
}

#[cfg(windows)]
fn protect(data: &[u8]) -> Option<Vec<u8>> {
    use std::ptr::{null, null_mut};
    // SAFETY: `input` points at `data` for the length of the call, which only reads it; the
    // other pointers are null as the call allows.
    dpapi::transform(data, |input, output| unsafe {
        dpapi::CryptProtectData(input, null(), null(), null_mut(), null_mut(), dpapi::UI_FORBIDDEN, output)
    })
}

#[cfg(windows)]
fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
    use std::ptr::{null, null_mut};
    // SAFETY: as in `protect`.
    dpapi::transform(data, |input, output| unsafe {
        dpapi::CryptUnprotectData(input, null_mut(), null(), null_mut(), null_mut(), dpapi::UI_FORBIDDEN, output)
    })
}

#[cfg(not(windows))]
fn protect(data: &[u8]) -> Option<Vec<u8>> {
    Some(data.to_vec())
}

#[cfg(not(windows))]
fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
    Some(data.to_vec())
}

/// Whether the Linux desktop asks for dark: from the settings portal (GNOME, KDE and others), else
/// GNOME's own setting. The windowing library does not say without a further dependency.
#[cfg(target_os = "linux")]
pub fn dark_desktop() -> bool {
    let said = |program: &str, arguments: &[&str]| {
        let output = Command::new(program).args(arguments).output().ok().filter(|o| o.status.success())?;
        Some(String::from_utf8_lossy(&output.stdout).into_owned())
    };
    let portal = [
        "call", "--session", "--timeout", "2", "--dest", "org.freedesktop.portal.Desktop", "--object-path",
        "/org/freedesktop/portal/desktop", "--method", "org.freedesktop.portal.Settings.Read", "org.freedesktop.appearance",
        "color-scheme",
    ];
    match said("gdbus", &portal) {
        // 1 is "prefer dark"; 0 none and 2 light.
        Some(reply) => reply.contains("uint32 1"),
        None => said("gsettings", &["get", "org.gnome.desktop.interface", "color-scheme"]).is_some_and(|v| v.contains("prefer-dark")),
    }
}

/// Opens a web address in the user's browser. The address goes as one argument, never through
/// a shell.
pub fn open_url(url: String) {
    let mut command = if cfg!(windows) {
        let mut c = Command::new("rundll32.exe");
        c.arg("url.dll,FileProtocolHandler");
        c
    } else if cfg!(target_os = "macos") {
        Command::new("open")
    } else {
        Command::new("xdg-open")
    };
    match command.arg(url).spawn() {
        // Waited for on a thread, so no zombie is left behind.
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(error) => eprintln!("open: {error}"),
    }
}

/// Shows an image with the system's viewer, from a file only this user can read.
pub fn show_image(bytes: Vec<u8>, name: String) {
    let dir = std::env::temp_dir().join(format!("hermes-media-{}", std::process::id()));
    if create_dir(&dir).is_err() {
        return;
    }
    // The viewer is chosen by the extension, so only that is kept: a long name would not fit a file
    // name, and a name is not needed.
    let kind = std::path::Path::new(&name)
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| (1..=8).contains(&e.len()) && e.chars().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or("png");
    // One file for each opening: it is not written over, and a viewer may still hold the last.
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let path = dir.join(format!("{at}.{kind}"));
    if write_private(&path, &bytes).is_ok() {
        open_url(path.to_string_lossy().into_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_vault_reads_back_what_it_stored() {
        let dir = std::env::temp_dir().join(format!("hermes-vault-test-{}", std::process::id()));
        let vault = FileVault { path: dir.join("sub").join("login") };
        assert_eq!(vault.load(), None);
        vault.store(b"first").unwrap();
        vault.store(b"session=secret").unwrap();
        assert_eq!(vault.load().as_deref(), Some(&b"session=secret"[..]));
        let raw = fs::read(&vault.path).unwrap();
        if cfg!(windows) {
            assert!(!raw.windows(6).any(|w| w == b"secret"), "encrypted on disk");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&vault.path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        vault.clear().unwrap();
        assert_eq!(vault.load(), None);
        vault.clear().unwrap();
        let _ = fs::remove_dir_all(dir);
    }
}
