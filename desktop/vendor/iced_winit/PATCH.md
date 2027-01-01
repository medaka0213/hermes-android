# iced_winit 0.14.1, patched for Android

This is `iced_winit` 0.14.1 as published on crates.io (MIT, Copyright 2019 Héctor Ramón, Iced
contributors; see `LICENSE`), used through `[patch.crates-io]` in `desktop/Cargo.toml` so that the
client also runs on Android (issues #29 and #31) and handles IME preedit ranges safely on all
platforms. Every change is marked `PATCH (hermes-android)`. Apart from the lint line in
`Cargo.toml`, the three places that reach a window's surface through `window::surface_mut` (which
on Windows and Linux always gives it), and the IME preedit selection normalization, the changes are
under `cfg(target_os = "android")`.

| Where | Change | Why |
| --- | --- | --- |
| `src/preedit.rs` (new), `src/conversion.rs` (`Ime::Preedit`), `src/window.rs` (`Preedit::update`) | Normalizes IME preedit selection ranges (`start <= end`, clamped to `content.len()` and UTF-8 char boundaries) before slicing | Wayland IMEs (`zwp_text_input_v3`) can send inverted preedit cursor ranges (`cursor_begin > cursor_end`), which panicked with `byte range starts at N but ends at M` |
| `src/android.rs` (new), `lib.rs` `run` | `android::set_app` keeps the `AndroidApp` from `android_main`; `run` builds the event loop with it | winit cannot make an event loop on Android without the activity, and `run` gives no way to pass one |
| `lib.rs` `Runner` (`resumed`, `deferred`, `next_control`) | A window asked for before the first `resumed` is made when it comes | Before that there is no native window, and the tiny-skia compositor panics making a surface without one |
| `window.rs` `Window::surface`, `surface_mut`; `lib.rs` `Runner::suspended`, `run_instance` (`Suspended`, `Resumed`, redraws) | On Android a window's surface is an `Option`: dropped on `Suspended` (before winit's `suspended` returns), made again on the next `Resumed`; nothing is drawn in between | Android destroys the native window when the app goes to the background, and winit asks for every surface on it to be gone by then; drawing to the old one, or remaking it while there is none, panics |
| `src/conversion.rs` `window_event` (keys) | On Android the key and text come from `KeyEvent` itself, as on Wasm | winit's `modifier_supplement` does not exist on Android |
| `window/state.rs` `State::update` (`modifier_keys`), `lib.rs` `run_instance` (window events) | On Android the modifier keys' own presses and releases set the modifiers, and a change is sent as `ModifiersChanged` before the key | winit sends no `ModifiersChanged` on Android, so Ctrl+A and the like never reached the widgets |
| `window.rs` `Window::enable_ime`, `disable_ime`; `lib.rs` `run_instance` (window events) | On Android a finger coming down marks the window with its height, and a field that still takes text at the next redraw asks for the input method again if the finger came down by its caret | Back puts the soft keyboard away while the field keeps its focus, and iced asks for the input method only when it changes, so tapping the field did not bring the keyboard back (the patched winit shows it again: `vendor/winit/PATCH.md`). A touch elsewhere, such as scrolling the conversation, leaves the keyboard away (#34) |
| `Cargo.toml` `[lints.rust]` | `deprecated = "allow"` | `futures-channel` 0.3.32 deprecates `try_next`, which this release calls; a path crate's lints are not capped |

Not changed: within one batch of events, iced checks every event against the cursor where the
batch ends, so a touch that starts beside a button and lifts on it can press it. The client's
touch targets act on release and only when the finger did not travel (`desktop/src/ui.rs`,
`tappable` and `action`), so this does not reach them.

To move to a newer iced, copy the new `iced_winit` from the registry over this directory and
apply the same changes, or drop the patch once iced supports Android itself.
