//! Hermes Desktop Lite: a read-only Hermes Gateway client that keeps memory and CPU low.
//!
//! The iced UI, shared by the desktop program (`main.rs`) and the Android app (`android/`). What
//! does not depend on the UI is in `hermes-core`.

pub mod access;
pub mod cli;
mod clock;
mod highlight;
mod link;
#[cfg(not(target_os = "android"))]
mod fonts;
pub mod metrics;
#[cfg(not(target_os = "android"))]
pub mod platform;
mod pane;
mod select;
mod touch;
pub mod ui;

// The patched winit's Android keyboard logic (vendor/winit/PATCH.md) uses no winit types, and its
// own crate builds that code only for Android: its tests run here, with these.
#[cfg(test)]
#[path = "../vendor/winit/src/platform_impl/android/ime.rs"]
mod winit_android_ime;

// The patched iced_winit's IME preedit range guard (vendor/iced_winit/PATCH.md) uses std only and
// lives under the excluded vendor/ tree: its tests run here too.
#[cfg(test)]
#[path = "../vendor/iced_winit/src/preedit.rs"]
mod iced_winit_preedit;

use std::time::Instant;

/// Runs the client until its window closes. `size` is the window to open on desktop the first time,
/// before it was left some other way; on Android the window is the whole screen whatever it says.
pub fn run(opts: ui::Options, started: Instant, size: (f32, f32)) -> iced::Result {
    let place = opts.settings.as_deref().and_then(ui::kept_place).filter(|_| !opts.touch);
    let mut window = iced::window::Settings { size: size.into(), ..Default::default() };
    if let Some(place) = place {
        window.size = place.size;
        window.maximized = place.maximized;
        // A screen it was on may be gone.
        if let Some(at) = place.at.and_then(|at| opts.on_screen?(at, place.size)) {
            window.position = iced::window::Position::Specific(at);
        }
    }
    if !opts.touch {
        // iced opens a window larger by what everything in it is drawn larger by. This is the size
        // of the window itself.
        let scale = opts.settings.as_deref().map_or(1.0, ui::kept_scale);
        window.size = iced::Size::new(window.size.width / scale, window.size.height / scale);
    }
    #[cfg(not(target_os = "android"))]
    {
        fonts::choose();
        window.min_size = Some(iced::Size::new(360.0, 320.0));
        window.icon = iced::window::icon::from_rgba(include_bytes!("../assets/icon-64.rgba").to_vec(), 64, 64).ok();
    }
    #[cfg(target_os = "linux")]
    {
        // Matches the installed .desktop file so Wayland and X11 group the window and show its icon.
        window.platform_specific.application_id = "io.github.medaka0213.hermes.lite".into();
    }
    // A desktop window is remembered as it closes; Android's is not closed this way.
    let touch = opts.touch;
    iced::application(move || ui::App::new(opts.clone(), started), ui::App::update, ui::App::view)
        .title(ui::App::title)
        .subscription(ui::App::subscription)
        .theme(ui::App::theme)
        .scale_factor(ui::App::scale)
        .window(window)
        .exit_on_close_request(touch)
        .run()
}
