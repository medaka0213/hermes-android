//! What the desktop program does with its system: keeps the saved sign-in and opens links.
//!
//! The sign-in is a file of the user's own. On Windows it is encrypted for the user (data
//! protection, DPAPI); elsewhere it is readable only by the user (mode 0600). It holds session
//! cookies, never the password.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

use hermes_core::images::MAX_UPLOAD_INPUT;
use hermes_core::session::Vault;
use iced::futures::channel::mpsc;
use iced::futures::stream::BoxStream;

use crate::ui::Picked;

#[derive(Debug)]
struct FileVault {
    path: PathBuf,
}

/// Where this user's files of the program go, or `None` when the system names no place.
fn dir() -> Option<PathBuf> {
    let env = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let dir = if cfg!(windows) {
        env("APPDATA")?.join("Hermes Lite")
    } else if cfg!(target_os = "macos") {
        env("HOME")?.join("Library/Application Support/Hermes Lite")
    } else {
        env("XDG_CONFIG_HOME")
            .or_else(|| env("HOME").map(|h| h.join(".config")))?
            .join("hermes-lite")
    };
    Some(dir)
}

/// The vault for this user, or `None` when the system names no place for it.
pub fn vault() -> Option<Arc<dyn Vault>> {
    Some(Arc::new(FileVault {
        path: dir()?.join("login"),
    }))
}

pub fn settings_path() -> Option<PathBuf> {
    Some(dir()?.join("settings.json"))
}

impl Vault for FileVault {
    fn load(&self) -> Option<Vec<u8>> {
        unprotect(&fs::read(&self.path).ok()?)
    }

    fn store(&self, data: &[u8]) -> Result<(), String> {
        let failed =
            |e: std::io::Error| format!("サインインの状態を保存できませんでした（{}）", e.kind());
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
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

#[cfg(not(unix))]
fn create_dir(dir: &std::path::Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)
}

#[cfg(unix)]
fn write_private(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?
        .write_all(data)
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
    pub fn transform(
        data: &[u8],
        call: impl FnOnce(*const Blob, *mut Blob) -> i32,
    ) -> Option<Vec<u8>> {
        let input = Blob {
            len: u32::try_from(data.len()).ok()?,
            data: data.as_ptr().cast_mut(),
        };
        let mut output = Blob {
            len: 0,
            data: std::ptr::null_mut(),
        };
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
        dpapi::CryptProtectData(
            input,
            null(),
            null(),
            null_mut(),
            null_mut(),
            dpapi::UI_FORBIDDEN,
            output,
        )
    })
}

#[cfg(windows)]
fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
    use std::ptr::{null, null_mut};
    // SAFETY: as in `protect`.
    dpapi::transform(data, |input, output| unsafe {
        dpapi::CryptUnprotectData(
            input,
            null_mut(),
            null(),
            null_mut(),
            null_mut(),
            dpapi::UI_FORBIDDEN,
            output,
        )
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
        let output = Command::new(program)
            .args(arguments)
            .output()
            .ok()
            .filter(|o| o.status.success())?;
        Some(String::from_utf8_lossy(&output.stdout).into_owned())
    };
    let portal = [
        "call",
        "--session",
        "--timeout",
        "2",
        "--dest",
        "org.freedesktop.portal.Desktop",
        "--object-path",
        "/org/freedesktop/portal/desktop",
        "--method",
        "org.freedesktop.portal.Settings.Read",
        "org.freedesktop.appearance",
        "color-scheme",
    ];
    match said("gdbus", &portal) {
        // 1 is "prefer dark"; 0 none and 2 light.
        Some(reply) => reply.contains("uint32 1"),
        None => said(
            "gsettings",
            &["get", "org.gnome.desktop.interface", "color-scheme"],
        )
        .is_some_and(|v| v.contains("prefer-dark")),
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

type PickedChannel = (
    mpsc::UnboundedSender<Picked>,
    Mutex<Option<mpsc::UnboundedReceiver<Picked>>>,
);

fn picked_channel() -> &'static PickedChannel {
    static PICKED: OnceLock<PickedChannel> = OnceLock::new();
    PICKED.get_or_init(|| {
        let (tx, rx) = mpsc::unbounded();
        (tx, Mutex::new(Some(rx)))
    })
}

/// Pictures the file dialog produced. Taken once, when the window starts listening.
pub fn picked_images() -> BoxStream<'static, Picked> {
    match picked_channel()
        .1
        .lock()
        .ok()
        .and_then(|mut taken| taken.take())
    {
        Some(receiver) => Box::pin(receiver),
        None => Box::pin(iced::futures::stream::pending()),
    }
}

/// Opens the system's file dialog and sends each chosen picture. A dialog that cannot be opened,
/// or a file that cannot be read, is reported as [`Picked::Failed`]. Cancelling sends nothing.
pub fn pick_images() {
    std::thread::spawn(|| {
        let paths = match dialog_paths() {
            Ok(paths) => paths,
            Err(()) => {
                let _ = picked_channel().0.unbounded_send(Picked::Failed);
                return;
            }
        };
        for path in paths {
            let Some(bytes) = read_capped(&path) else {
                let _ = picked_channel().0.unbounded_send(Picked::Failed);
                continue;
            };
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("photo.jpg")
                .to_string();
            let _ = picked_channel()
                .0
                .unbounded_send(Picked::File { name, bytes });
        }
    });
}

fn read_capped(path: &Path) -> Option<Vec<u8>> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_UPLOAD_INPUT as u64 {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    (bytes.len() <= MAX_UPLOAD_INPUT && !bytes.is_empty()).then_some(bytes)
}

/// What a file dialog did. A missing program is [`Dialog::Failed`], so the next one can be tried.
#[derive(Debug, PartialEq, Eq)]
enum Dialog {
    Cancel,
    Chosen(String),
    Failed,
}

/// Paths from the file dialog. `Err` when every dialog failed to run. An empty list is a cancel.
fn dialog_paths() -> Result<Vec<PathBuf>, ()> {
    let output = match dialog_output() {
        Dialog::Cancel => return Ok(Vec::new()),
        Dialog::Chosen(output) => output,
        Dialog::Failed => return Err(()),
    };
    let output = output.trim();
    if output.is_empty() {
        return Ok(Vec::new());
    }
    let paths = if output.contains('\u{1e}') {
        output
            .split('\u{1e}')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .collect()
    } else {
        output
            .lines()
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .collect()
    };
    Ok(paths)
}

fn dialog_output() -> Dialog {
    let title = "画像を添付";
    if cfg!(windows) {
        let script = r#"
Add-Type -AssemblyName System.Windows.Forms
$d = New-Object System.Windows.Forms.OpenFileDialog
$d.Filter = '画像|*.png;*.jpg;*.jpeg;*.gif;*.webp'
$d.Multiselect = $true
$d.Title = '画像を添付'
if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {
  [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false
  $d.FileNames -join [char]0x1e
}
"#;
        // Cancelling the dialog leaves a successful process with no paths. Any other exit is a failure.
        return command_output(
            "powershell.exe",
            &["-NoProfile", "-STA", "-Command", script],
            false,
        );
    }
    let filter = "画像 | *.png *.jpg *.jpeg *.gif *.webp";
    // Zenity and KDialog use exit code 1 for cancel. A missing program, or any other exit, falls
    // through to the next dialog and then to a reported failure.
    match command_output(
        "zenity",
        &[
            "--file-selection",
            "--multiple",
            "--separator",
            "\u{1e}",
            "--title",
            title,
            "--file-filter",
            filter,
        ],
        true,
    ) {
        Dialog::Failed => command_output(
            "kdialog",
            &[
                "--getopenfilename",
                "--multiple",
                "--title",
                title,
                ".",
                filter,
            ],
            true,
        ),
        done => done,
    }
}

/// `cancel_on_one`: exit code 1 is the dialog's cancel, not a crash.
fn command_output(program: &str, arguments: &[&str], cancel_on_one: bool) -> Dialog {
    classify_dialog(
        Command::new(program).args(arguments).output().ok(),
        cancel_on_one,
    )
}

fn classify_dialog(output: Option<std::process::Output>, cancel_on_one: bool) -> Dialog {
    let Some(output) = output else {
        return Dialog::Failed;
    };
    let text = String::from_utf8_lossy(&output.stdout);
    classify_exit(true, output.status.code(), &text, cancel_on_one)
}

/// `started` is false when the program could not be run. Exit code 1 is a cancel only for the
/// dialogs that use it that way.
fn classify_exit(started: bool, code: Option<i32>, stdout: &str, cancel_on_one: bool) -> Dialog {
    if !started {
        return Dialog::Failed;
    }
    if code == Some(0) {
        return if stdout.trim().is_empty() {
            Dialog::Cancel
        } else {
            Dialog::Chosen(stdout.to_string())
        };
    }
    if cancel_on_one && code == Some(1) {
        Dialog::Cancel
    } else {
        Dialog::Failed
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
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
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
        let vault = FileVault {
            path: dir.join("sub").join("login"),
        };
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
            assert_eq!(
                fs::metadata(&vault.path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        vault.clear().unwrap();
        assert_eq!(vault.load(), None);
        vault.clear().unwrap();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_dialog_cancel_is_not_a_crash() {
        assert_eq!(classify_exit(true, Some(0), "", true), Dialog::Cancel);
        assert_eq!(classify_exit(true, Some(1), "", true), Dialog::Cancel);
        assert_eq!(
            classify_exit(true, Some(0), "/a.png", true),
            Dialog::Chosen("/a.png".into())
        );
        assert_eq!(
            classify_exit(true, Some(1), "", false),
            Dialog::Failed,
            "powershell exiting 1 did not cancel"
        );
        assert_eq!(classify_exit(true, Some(2), "", true), Dialog::Failed);
        assert_eq!(classify_exit(false, None, "", true), Dialog::Failed);
    }
}
