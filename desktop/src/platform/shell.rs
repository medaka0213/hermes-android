//! The desktop around the window: its screens, its notifications, and pictures on its clipboard.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use iced::futures::channel::mpsc;
use iced::futures::stream::BoxStream;
use iced::{Point, Size};

use super::{MAX_PICK, picked_channel, send_pictures};
use crate::ui::Picked;

type Clicks = (mpsc::UnboundedSender<String>, Mutex<Option<mpsc::UnboundedReceiver<String>>>);

fn clicks() -> &'static Clicks {
    static CLICKS: OnceLock<Clicks> = OnceLock::new();
    CLICKS.get_or_init(|| {
        let (tx, rx) = mpsc::unbounded();
        (tx, Mutex::new(Some(rx)))
    })
}

/// The conversations of the notifications that were clicked. Taken once, as the window starts.
pub fn announced() -> BoxStream<'static, String> {
    match clicks().1.lock().ok().and_then(|mut taken| taken.take()) {
        Some(receiver) => Box::pin(receiver),
        None => Box::pin(iced::futures::stream::pending()),
    }
}

/// Shows a notification about the conversation `session`.
pub fn announce(title: String, body: String, session: String) {
    #[cfg(windows)]
    windows::announce(title, body, session);
    #[cfg(not(windows))]
    {
        let _ = session;
        std::thread::spawn(move || {
            let mut command = if cfg!(target_os = "macos") {
                // The words are arguments of the script, not part of it.
                let script = "on run argv\ndisplay notification (item 2 of argv) with title (item 1 of argv)\nend run";
                let mut command = std::process::Command::new("osascript");
                command.args(["-e", script]);
                command
            } else {
                let mut command = std::process::Command::new("notify-send");
                command.args(["--app-name=Hermes Lite", "--"]);
                command
            };
            // A desktop without the program shows none.
            let _ = command.arg(title).arg(body).stderr(std::process::Stdio::null()).status();
        });
    }
}

/// Where to open a window that was left at `at`, in pixels, on a screen with so many of them to a
/// unit; none if its title bar would be on no screen, to be dragged by.
pub fn on_screen((at, density): (Point, f32), size: Size) -> Option<Point> {
    let (x, y) = ((at.x + size.width * density / 2.0) as i32, (at.y + 12.0 * density) as i32);
    #[cfg(windows)]
    let unit = windows::screen_at(x, y)?;
    // One scale goes for all the screens of X11. Wayland places its windows itself.
    #[cfg(target_os = "linux")]
    let unit = if x11_screen_at(x, y)? { density } else { return None };
    // macOS moves a window into view.
    #[cfg(not(any(windows, target_os = "linux")))]
    let unit = {
        let _ = (x, y);
        density
    };
    Some(Point::new(at.x / unit, at.y / unit))
}

/// Whether the point is on a screen of X11, if that can be asked.
#[cfg(target_os = "linux")]
fn x11_screen_at(x: i32, y: i32) -> Option<bool> {
    use x11rb::connection::Connection as _;
    use x11rb::protocol::randr::ConnectionExt as _;
    let (server, screen) = x11rb::connect(None).ok()?;
    let root = server.setup().roots.get(screen)?.root;
    let screens = server.randr_get_monitors(root, true).ok()?.reply().ok()?.monitors;
    Some(screens.iter().any(|s| {
        let (left, top) = (i32::from(s.x), i32::from(s.y));
        (left..left + i32::from(s.width)).contains(&x) && (top..top + i32::from(s.height)).contains(&y)
    }))
}

/// Reads the picture on the clipboard, or the picture files copied there, for the pick `id`, and
/// sends them as [`super::pick_images`] does. Nothing there counts as a cancelled pick.
pub fn paste_images(id: u64) {
    std::thread::spawn(move || match clipboard() {
        Copied::Nothing => {
            let _ = picked_channel().0.unbounded_send(Picked::Expect { id, count: 0 });
        }
        Copied::Picture(bytes) => {
            let sender = &picked_channel().0;
            let _ = sender.unbounded_send(Picked::Expect { id, count: 1 });
            let _ = sender.unbounded_send(Picked::File { id, name: "clipboard.png".into(), bytes });
        }
        Copied::Files(paths) => send_pictures(id, paths.into_iter().filter(|p| is_picture(p)).take(MAX_PICK).collect()),
    });
}

/// Reads dropped files for the pick `id`.
pub fn drop_images(id: u64, paths: Vec<PathBuf>) {
    std::thread::spawn(move || send_pictures(id, paths.into_iter().take(MAX_PICK).collect()));
}

fn is_picture(path: &std::path::Path) -> bool {
    let kind = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    matches!(kind.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp")
}

enum Copied {
    Nothing,
    Picture(Vec<u8>),
    Files(Vec<PathBuf>),
}

#[cfg(windows)]
fn clipboard() -> Copied {
    windows::clipboard()
}

#[cfg(not(windows))]
fn clipboard() -> Copied {
    // Wayland's, then X11's. Neither is asked for on macOS, which has no such program.
    let programs: [(&str, &[&str]); 2] =
        [("wl-paste", &["--no-newline", "--type", "image/png"]), ("xclip", &["-selection", "clipboard", "-t", "image/png", "-o"])];
    for (program, arguments) in programs {
        let output = std::process::Command::new(program).args(arguments).stderr(std::process::Stdio::null()).output();
        if let Some(output) = output.ok().filter(|o| o.status.success() && !o.stdout.is_empty()) {
            return Copied::Picture(output.stdout);
        }
    }
    Copied::Nothing
}

/// A bitmap as the clipboard has it (a header, its masks or colours, the rows), as a file.
#[cfg(any(windows, test))]
fn bitmap_file(dib: &[u8]) -> Option<Vec<u8>> {
    let word = |at: usize| dib.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let header = word(0)? as usize;
    let depth = u16::from_le_bytes([*dib.get(14)?, *dib.get(15)?]);
    let (compression, used) = (word(16)?, word(32)? as usize);
    // Only the oldest header keeps its colour masks behind it.
    let masks = if header == 40 && compression == 3 { 12 } else { 0 };
    let colours = if used > 0 { used } else if depth <= 8 { 1 << depth } else { 0 };
    let start = header.checked_add(masks)?.checked_add(colours.checked_mul(4)?)?;
    if header < 40 || start >= dib.len() {
        return None;
    }
    let mut file = Vec::with_capacity(14 + dib.len());
    file.extend_from_slice(b"BM");
    file.extend_from_slice(&u32::try_from(14 + dib.len()).ok()?.to_le_bytes());
    file.extend_from_slice(&[0; 4]);
    file.extend_from_slice(&u32::try_from(14 + start).ok()?.to_le_bytes());
    file.extend_from_slice(dib);
    Some(file)
}

#[cfg(windows)]
mod windows {
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::ptr::{null, null_mut};
    use std::sync::Mutex;
    use std::time::Duration;

    use hermes_core::images::MAX_UPLOAD_INPUT;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint};
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use windows_sys::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI, SetThreadDpiAwarenessContext,
    };
    use windows_sys::Win32::UI::Shell::{
        DragQueryFileW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_NONE, NIM_ADD, NIM_DELETE, NIN_BALLOONTIMEOUT,
        NIN_BALLOONUSERCLICK, NOTIFYICONDATAW, Shell_NotifyIconW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, HWND_MESSAGE, IDI_APPLICATION, LoadIconW, MSG, PostMessageW,
        RegisterClassW, WM_APP, WM_LBUTTONUP, WNDCLASSW,
    };

    use super::Copied;

    /// The program's icon in its resources (see build.rs).
    const ICON: usize = 1;
    /// There is a notification to show.
    const SHOW: u32 = WM_APP + 1;
    /// The shell tells what became of it.
    const TOLD: u32 = WM_APP + 2;
    const CF_DIB: u32 = 8;
    const CF_HDROP: u32 = 15;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    /// `text` in a fixed buffer, cut before a character it would split, and ended with a NUL.
    fn fill(buffer: &mut [u16], text: &str) {
        let mut at = 0;
        for c in text.chars() {
            let mut units = [0; 2];
            let units = c.encode_utf16(&mut units);
            if at + units.len() >= buffer.len() {
                break;
            }
            buffer[at..at + units.len()].copy_from_slice(units);
            at += units.len();
        }
        buffer[at..].fill(0);
    }

    struct Notification {
        title: String,
        body: String,
        session: String,
    }

    static WAITING: Mutex<VecDeque<Notification>> = Mutex::new(VecDeque::new());
    /// The conversation of the notification shown.
    static SHOWN: Mutex<Option<String>> = Mutex::new(None);

    /// The window that shows notifications, on a thread of its own; as a number, 0 for none.
    fn receiver() -> usize {
        static RECEIVER: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        *RECEIVER.get_or_init(|| {
            let (tell, told) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                // SAFETY: the class and window belong to this thread, which runs their messages
                // until the process ends; the strings outlive the calls they are given to.
                unsafe {
                    let class = wide("HermesLiteNotifications");
                    let instance = GetModuleHandleW(null());
                    let kind = WNDCLASSW { lpfnWndProc: Some(on_message), hInstance: instance, lpszClassName: class.as_ptr(), ..std::mem::zeroed() };
                    RegisterClassW(&kind);
                    let window = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), 0, 0, 0, 0, 0, HWND_MESSAGE, null_mut(), instance, null());
                    let _ = tell.send(window as usize);
                    if window.is_null() {
                        return;
                    }
                    let mut message: MSG = std::mem::zeroed();
                    while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                        DispatchMessageW(&message);
                    }
                }
            });
            told.recv_timeout(Duration::from_secs(2)).unwrap_or(0)
        })
    }

    fn icon_data(window: HWND) -> NOTIFYICONDATAW {
        // SAFETY: all zeroes is a valid value of this plain structure.
        let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = window;
        data.uID = 1;
        data
    }

    unsafe extern "system" fn on_message(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        match message {
            SHOW => {
                let next = WAITING.lock().ok().and_then(|mut waiting| waiting.pop_front());
                if let Some(next) = next {
                    let mut data = icon_data(window);
                    data.uFlags = NIF_ICON | NIF_INFO | NIF_MESSAGE | NIF_TIP;
                    data.uCallbackMessage = TOLD;
                    data.dwInfoFlags = NIIF_NONE;
                    fill(&mut data.szTip, "Hermes Lite");
                    fill(&mut data.szInfoTitle, &next.title);
                    fill(&mut data.szInfo, &next.body);
                    // SAFETY: a resource of this program, or the system's own icon; `data` outlives
                    // the calls. One shown before gives way: its icon is removed first.
                    unsafe {
                        data.hIcon = LoadIconW(GetModuleHandleW(null()), ICON as *const u16);
                        if data.hIcon.is_null() {
                            data.hIcon = LoadIconW(null_mut(), IDI_APPLICATION);
                        }
                        Shell_NotifyIconW(NIM_DELETE, &icon_data(window));
                        Shell_NotifyIconW(NIM_ADD, &data);
                    }
                    if let Ok(mut shown) = SHOWN.lock() {
                        *shown = Some(next.session);
                    }
                }
                0
            }
            TOLD => {
                let what = lparam as u32;
                let clicked = what == NIN_BALLOONUSERCLICK || what == WM_LBUTTONUP;
                if clicked || what == NIN_BALLOONTIMEOUT {
                    // SAFETY: as above.
                    unsafe { Shell_NotifyIconW(NIM_DELETE, &icon_data(window)) };
                    let session = SHOWN.lock().ok().and_then(|mut shown| shown.take());
                    if let Some(session) = session.filter(|_| clicked) {
                        let _ = super::clicks().0.unbounded_send(session);
                    }
                }
                0
            }
            // SAFETY: the arguments are the ones the system called with.
            _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
        }
    }

    pub fn announce(title: String, body: String, session: String) {
        let window = receiver();
        if window == 0 {
            return;
        }
        if let Ok(mut waiting) = WAITING.lock() {
            waiting.push_back(Notification { title, body, session });
        }
        // SAFETY: the window lives as long as the process.
        unsafe { PostMessageW(window as HWND, SHOW, 0, 0) };
    }

    /// If the pixel is on a screen: how many pixels a new window counts to a unit. It is made on
    /// the first screen and moved from there, by that screen's units.
    pub fn screen_at(x: i32, y: i32) -> Option<f32> {
        // SAFETY: the pointers are to locals. The thread is told the real pixels only for these
        // questions: winit asks for them for the whole program later.
        unsafe {
            let before = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let there = !MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL).is_null();
            let first = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
            let (mut dpi, mut same) = (96, 96);
            let known = GetDpiForMonitor(first, MDT_EFFECTIVE_DPI, &mut dpi, &mut same) == 0;
            if !before.is_null() {
                SetThreadDpiAwarenessContext(before);
            }
            there.then_some(if known { dpi as f32 / 96.0 } else { 1.0 })
        }
    }

    /// The bytes the clipboard, which is open, has in `format`.
    ///
    /// # Safety
    /// The clipboard is open on this thread.
    unsafe fn data(format: u32) -> Option<Vec<u8>> {
        // SAFETY: the handle stays valid while the clipboard is open; the bytes are read between
        // lock and unlock, no more of them than the block has.
        unsafe {
            let handle = GetClipboardData(format);
            if handle.is_null() {
                return None;
            }
            let size = GlobalSize(handle);
            if size == 0 || size > MAX_UPLOAD_INPUT {
                return None;
            }
            let bytes = GlobalLock(handle);
            if bytes.is_null() {
                return None;
            }
            let copy = std::slice::from_raw_parts(bytes.cast::<u8>(), size).to_vec();
            GlobalUnlock(handle);
            Some(copy)
        }
    }

    pub fn clipboard() -> Copied {
        // SAFETY: closed below whatever was found; what is asked for in between is copied.
        unsafe {
            // Another program may have it open for a moment.
            let open = (0..5).any(|again| {
                if again > 0 {
                    std::thread::sleep(Duration::from_millis(20));
                }
                OpenClipboard(null_mut()) != 0
            });
            if !open {
                return Copied::Nothing;
            }
            let found = read_open();
            CloseClipboard();
            found
        }
    }

    /// # Safety
    /// The clipboard is open on this thread.
    unsafe fn read_open() -> Copied {
        // SAFETY: the caller's; the paths are asked for with their own lengths.
        unsafe {
            let dropped = GetClipboardData(CF_HDROP);
            if !dropped.is_null() {
                let count = DragQueryFileW(dropped, u32::MAX, null_mut(), 0);
                let path = |at| {
                    let mut name = vec![0u16; DragQueryFileW(dropped, at, null_mut(), 0) as usize + 1];
                    let length = DragQueryFileW(dropped, at, name.as_mut_ptr(), name.len() as u32) as usize;
                    PathBuf::from(String::from_utf16_lossy(&name[..length]))
                };
                return Copied::Files((0..count.min(64)).map(path).collect());
            }
            let png = RegisterClipboardFormatW(wide("PNG").as_ptr());
            if let Some(bytes) = data(png) {
                return Copied::Picture(bytes);
            }
            data(CF_DIB).and_then(|dib| super::bitmap_file(&dib)).map_or(Copied::Nothing, Copied::Picture)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn words_are_cut_at_a_whole_character() {
            let mut buffer = [7u16; 5];
            fill(&mut buffer, "ab😀😀");
            assert_eq!(String::from_utf16(&buffer[..4]).unwrap(), "ab😀");
            assert_eq!(buffer[4], 0);
        }

        #[test]
        fn a_window_is_on_a_screen_or_far_off() {
            assert_eq!(screen_at(90_000, 90_000), None);
            // The first screen begins at the origin.
            assert!(screen_at(10, 10).is_some_and(|unit| unit >= 1.0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clipboard_bitmap_becomes_a_picture_that_can_be_attached() {
        // 2×2, 32 bits a pixel, bottom row first.
        let mut dib = Vec::new();
        for word in [40u32, 2, 2, 1 | 32 << 16, 0, 16, 0, 0, 0, 0] {
            dib.extend_from_slice(&word.to_le_bytes());
        }
        dib.extend_from_slice(&[0x20; 16]);
        let file = bitmap_file(&dib).unwrap();
        assert!(hermes_core::images::encode_for_upload(&file).is_ok());
        assert!(bitmap_file(&dib[..30]).is_none());
    }

    #[test]
    fn only_picture_files_are_pasted() {
        assert!(is_picture(std::path::Path::new("a/B.PNG")));
        assert!(!is_picture(std::path::Path::new("a/notes.txt")) && !is_picture(std::path::Path::new("png")));
    }
}
