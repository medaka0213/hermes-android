# iced_winit 0.14.1, patched for Android

This is `iced_winit` 0.14.1 as published on crates.io (MIT, Copyright 2019 Héctor Ramón, Iced
contributors; see `LICENSE`), used through `[patch.crates-io]` in `desktop/Cargo.toml` so that the
client also runs as an Android NativeActivity (issue #29). Every change is marked `PATCH
(hermes-android)` and, except the lint line in `Cargo.toml`, is under
`cfg(target_os = "android")`: Windows and Linux build the released code.

| Where | Change | Why |
| --- | --- | --- |
| `src/android.rs` (new), `lib.rs` `run` | `android::set_app` keeps the `AndroidApp` from `android_main`; `run` builds the event loop with it | winit cannot make an event loop on Android without the activity, and `run` gives no way to pass one |
| `lib.rs` `Runner` (`resumed`, `deferred`, `next_control`) | A window asked for before the first `resumed` is made when it comes | Before that there is no native window, and the tiny-skia compositor panics making a surface without one |
| `lib.rs` `Runner::suspended`, `run_instance` (`suspended`) | Nothing is drawn while suspended; on the next `resumed`, every window gets a new surface | Android destroys the native window when the app goes to the background; drawing to the old one, or remaking it while there is none, panics |
| `src/conversion.rs` `window_event` (keys) | On Android the key and text come from `KeyEvent` itself, as on Wasm | winit's `modifier_supplement` does not exist on Android |
| `Cargo.toml` `[lints.rust]` | `deprecated = "allow"` | `futures-channel` 0.3.32 deprecates `try_next`, which this release calls; a path crate's lints are not capped |

To move to a newer iced, copy the new `iced_winit` from the registry over this directory and
apply the same changes, or drop the patch once iced supports Android itself.
