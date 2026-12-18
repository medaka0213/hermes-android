//! Hermes Desktop Lite: a read-only Hermes Gateway client that keeps memory and CPU low.
//!
//! The iced UI, shared by the desktop program (`main.rs`) and the Android app (`android/`). What
//! does not depend on the UI is in `hermes-core`.

pub mod access;
pub mod cli;
mod clock;
mod link;
pub mod metrics;
#[cfg(not(target_os = "android"))]
pub mod platform;
mod touch;
pub mod ui;

// The patched winit's Android keyboard logic (vendor/winit/PATCH.md) uses no winit types, and its
// own crate builds that code only for Android: its tests run here, with these.
#[cfg(test)]
#[path = "../vendor/winit/src/platform_impl/android/ime.rs"]
mod winit_android_ime;

use std::time::Instant;

/// Runs the client until its window closes. `size` is the window to open on desktop; on Android
/// the window is the whole screen whatever it says.
pub fn run(opts: ui::Options, started: Instant, size: (f32, f32)) -> iced::Result {
    iced::application(
        move || ui::App::new(opts.clone(), started),
        ui::App::update,
        ui::App::view,
    )
    .title(ui::App::title)
    .subscription(ui::App::subscription)
    .theme(ui::App::theme)
    .window_size(size)
    .run()
}
