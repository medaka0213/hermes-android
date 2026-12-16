//! The Android activity the event loop runs in (added for hermes-android, see `PATCH.md`).
use std::sync::Mutex;

pub use winit::platform::android::activity::AndroidApp;

static APP: Mutex<Option<AndroidApp>> = Mutex::new(None);

/// Sets the activity, as passed to `android_main`, that [`run`](crate::run) creates its event
/// loop in. Call it before `run`.
pub fn set_app(app: AndroidApp) {
    if let Ok(mut slot) = APP.lock() {
        *slot = Some(app);
    }
}

pub(crate) fn app() -> Option<AndroidApp> {
    APP.lock().ok().and_then(|slot| slot.clone())
}
