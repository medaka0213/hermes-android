//! Hermes Desktop Lite: a read-only Hermes Gateway client that keeps memory and CPU low.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::time::Instant;

use hermes_desktop::cli::{self, Cli, USAGE};
use hermes_desktop::platform;

/// The release build on Windows is a window program with no console of its own: messages, the
/// timing lines and the benchmark summary go to the console it was started from, if any.
#[cfg(all(windows, not(debug_assertions)))]
mod console {
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    const MB_ICONERROR: u32 = 0x10;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AttachConsole(process_id: u32) -> i32;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(window: *mut core::ffi::c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
    }

    /// `false` when started without one, as from Explorer.
    pub fn attach() -> bool {
        // SAFETY: no pointers; failure (no parent console, or one already attached) is the return value.
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) != 0 }
    }

    pub fn alert(message: &str) {
        let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        let (text, caption) = (wide(message), wide("Hermes Desktop Lite"));
        // SAFETY: both strings are NUL-terminated and outlive the call; a null owner window is allowed.
        unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), caption.as_ptr(), MB_ICONERROR) };
    }
}

#[cfg(not(all(windows, not(debug_assertions))))]
mod console {
    pub fn attach() -> bool {
        true
    }

    pub fn alert(_message: &str) {}
}

fn main() -> iced::Result {
    let started = Instant::now();
    let console = console::attach();
    let mut opts = match cli::parse(std::env::args().skip(1)) {
        Ok(Cli::Run(opts)) => *opts,
        Ok(Cli::Help) => {
            println!("{USAGE}");
            return Ok(());
        }
        Err(message) => {
            eprintln!("{message}");
            if !console {
                console::alert(&message);
            }
            std::process::exit(2);
        }
    };
    opts.vault = platform::vault();
    opts.open = Some(platform::open_url);
    opts.show_image = Some(platform::show_image);
    opts.pick_images = Some(platform::pick_images);
    opts.pick_files = Some(platform::pick_files);
    opts.voice = platform::voice();
    opts.picked = Some(platform::picked_images);
    opts.settings = platform::settings_path();
    opts.paste_images = Some(platform::paste_images);
    opts.drop_images = Some(platform::drop_images);
    opts.announce = Some(platform::announce);
    opts.announced = Some(platform::announced);
    opts.on_screen = Some(platform::on_screen);
    opts.updater = platform::updater();
    #[cfg(target_os = "linux")]
    {
        opts.night = Some(platform::dark_desktop);
    }
    hermes_desktop::run(opts, started, (1120.0, 760.0))
}
