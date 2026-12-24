//! The Hermes client on Android: a GameActivity (`HermesActivity` in `apk/`) whose
//! `android_main` runs the same iced UI as the desktop program (issues #29 and #31).
//!
//! Arguments come from `files/args` in the app's own storage, one per line, as the desktop
//! program takes them on its command line (`--url`, `--token-file`, `--bench` ...). Without it the
//! app opens on the sign-in screen. Output (the timing lines, the benchmark summary) goes to
//! logcat under the tag `hermes`.

#![cfg(target_os = "android")]

mod watch;

use std::ffi::c_void;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::FromRawFd;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::sync::atomic::{AtomicI32, Ordering};
use std::thread::JoinHandle;
use std::time::Instant;

use hermes_core::session::Vault;
use hermes_desktop::access::Node;
use hermes_desktop::cli::{self, Cli};
use hermes_desktop::ui::{Insets, Notices, Options, Reception, Voice, VoiceEvent};
use iced::futures::channel::mpsc;
use iced::futures::stream::BoxStream;
use jni::EnvUnowned;
use jni::objects::{JByteArray, JClass, JObject, JString};
use winit::platform::android::activity::AndroidApp;
use winit::platform::android::activity::ndk::configuration::UiModeNight;

const SYSTEM_FONTS: &str = "/system/fonts";
/// Japanese first: the CJK collection also covers Latin, so it is the default face. The symbols
/// font has the triangles of the tool toggles (▸ ▾), which the CJK one lacks. Mapped, not read
/// into memory (fontdb's `memmap`).
const FONTS: [&str; 4] =
    ["NotoSansCJK-Regular.ttc", "DroidSansMono.ttf", "NotoSansSymbols-Regular-Subsetted.ttf", "NotoColorEmoji.ttf"];

static APP: OnceLock<AndroidApp> = OnceLock::new();

#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    let started = Instant::now();
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("hermes")
            // iced and winit describe every window and surface at info.
            .with_filter(android_logger::FilterBuilder::new().parse("warn,hermes_android=info").build()),
    );
    std::panic::set_hook(Box::new(|info| log::error!("{info}")));
    let output = forward_output();
    load_fonts();
    let files = app.internal_data_path();
    let opts = options(files.as_deref());
    let _ = APP.set(app.clone());
    iced_winit::android::set_app(app);
    if let Err(error) = hermes_desktop::run(opts, started, (412.0, 892.0)) {
        log::error!("{error}");
    }
    // The last lines (a benchmark's summary) may still be in the pipe.
    if let Some(output) = output {
        finish_output(output);
    }
    // winit makes one event loop per process: a later start of the activity needs a fresh one.
    // `_exit`, not `exit`: the static destructors it would run take apart what other threads are
    // still using (the renderer's locks, references the text input holds), which aborts.
    // SAFETY: ends the process; there is nothing of ours left to flush.
    unsafe { libc::_exit(0) };
}

/// The options from `files/args`, with relative paths taken from `files`; the defaults (the
/// sign-in screen) when there is no such file or it does not parse.
fn options(files: Option<&Path>) -> Options {
    let mut opts = files
        .and_then(|dir| std::fs::read_to_string(dir.join("args")).ok())
        .map(|text| text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect::<Vec<_>>())
        .and_then(|args| match cli::parse(args) {
            Ok(Cli::Run(opts)) => Some(*opts),
            Ok(Cli::Help) => None,
            Err(message) => {
                log::error!("files/args: {message}");
                None
            }
        })
        .unwrap_or_default();
    if let Some(dir) = files {
        let inside = |path: &mut Option<PathBuf>| {
            if let Some(p) = path.as_mut().filter(|p| p.is_relative()) {
                *p = dir.join(&*p);
            }
        };
        inside(&mut opts.token_file);
        inside(&mut opts.metrics);
    }
    opts.touch = true;
    opts.insets = Some(insets);
    opts.copy = Some(copy);
    opts.paste = Some(paste);
    opts.select = Some(select);
    opts.show_image = Some(show_image);
    opts.pick_images = Some(pick_image);
    opts.pick_files = Some(pick_file);
    opts.voice = Some(Arc::new(AndroidVoice));
    opts.picked = Some(picked_images);
    opts.reader = Some(describe);
    opts.reading = Some(reading_changes);
    opts.open = Some(open_link);
    if let Some(dir) = files {
        opts.vault = Some(Arc::new(KeystoreVault { path: dir.join("login") }));
    }
    opts.notices = Some(Arc::new(AndroidNotices));
    opts.shares = Some(shares);
    opts.night = Some(night);
    opts.bars = Some(dark_bars);
    opts.settings = files.map(|dir| dir.join("settings.json"));
    opts
}

type Opened = (mpsc::UnboundedSender<String>, Mutex<Option<mpsc::UnboundedReceiver<String>>>);

/// Tapped notifications, on their way from the activity's thread to the app's.
fn opened() -> &'static Opened {
    static OPENED: OnceLock<Opened> = OnceLock::new();
    OPENED.get_or_init(|| {
        let (tx, rx) = mpsc::unbounded();
        (tx, Mutex::new(Some(rx)))
    })
}

/// `HermesActivity.onOpen`: a notification of this conversation was tapped.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_medaka0213_hermes_lite_HermesActivity_onOpen<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    session: JString<'caller>,
) {
    env.with_env(|env| -> jni::errors::Result<()> {
        let _ = opened().0.unbounded_send(session.try_to_string(env)?);
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>();
}

type Reading = (mpsc::UnboundedSender<bool>, Mutex<Option<mpsc::UnboundedReceiver<bool>>>);

/// Whether a screen reader is on, as the activity says it.
fn reading() -> &'static Reading {
    static READING: OnceLock<Reading> = OnceLock::new();
    READING.get_or_init(|| {
        let (tx, rx) = mpsc::unbounded();
        (tx, Mutex::new(Some(rx)))
    })
}

fn reading_changes() -> BoxStream<'static, bool> {
    match reading().1.lock().ok().and_then(|mut taken| taken.take()) {
        Some(receiver) => Box::pin(receiver),
        None => Box::pin(iced::futures::stream::pending()),
    }
}

/// `HermesActivity.onReading`: a screen reader was turned on or off.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_medaka0213_hermes_lite_HermesActivity_onReading<'caller>(
    _env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    on: jni::sys::jboolean,
) {
    let _ = reading().0.unbounded_send(on);
}

fn picked_images() -> BoxStream<'static, hermes_desktop::ui::Picked> {
    taken_picked()
}

type PickedCh = (mpsc::UnboundedSender<hermes_desktop::ui::Picked>, Mutex<Option<mpsc::UnboundedReceiver<hermes_desktop::ui::Picked>>>);

fn picked_channel() -> &'static PickedCh {
    static PICKED: OnceLock<PickedCh> = OnceLock::new();
    PICKED.get_or_init(|| {
        let (tx, rx) = mpsc::unbounded();
        (tx, Mutex::new(Some(rx)))
    })
}

fn taken_picked() -> BoxStream<'static, hermes_desktop::ui::Picked> {
    match picked_channel().1.lock().ok().and_then(|mut taken| taken.take()) {
        Some(receiver) => Box::pin(receiver),
        None => Box::pin(iced::futures::stream::pending()),
    }
}

/// `HermesActivity.onImagePickExpected`: how many pictures of this launch will follow. Zero is a cancel.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_medaka0213_hermes_lite_HermesActivity_onImagePickExpected<'caller>(
    _env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    id: jni::sys::jlong,
    count: jni::sys::jint,
) {
    let count = u32::try_from(count).unwrap_or(0);
    let _ = picked_channel().0.unbounded_send(hermes_desktop::ui::Picked::Expect { id: id as u64, count });
}

/// `HermesActivity.onImagePicked`: a document the picker returned, or a read that failed.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_medaka0213_hermes_lite_HermesActivity_onImagePicked<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    id: jni::sys::jlong,
    name: JString<'caller>,
    data: JByteArray<'caller>,
) {
    env.with_env(|env| -> jni::errors::Result<()> {
        let name = name.try_to_string(env).unwrap_or_else(|_| "photo.jpg".into());
        let id = id as u64;
        // `as_ref` is implemented for both the array and `JObject`; the null check wants the object.
        let picked = if AsRef::<JObject>::as_ref(&data).as_raw().is_null() {
            hermes_desktop::ui::Picked::Failed { id }
        } else {
            match env.convert_byte_array(&data) {
                Ok(bytes) if !bytes.is_empty() => hermes_desktop::ui::Picked::File { id, name, bytes },
                _ => hermes_desktop::ui::Picked::Failed { id },
            }
        };
        let _ = picked_channel().0.unbounded_send(picked);
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>();
}

fn pick_image(id: u64) {
    with_activity(|env, activity| {
        env.call_method(activity, jni::jni_str!("pickImage"), jni::jni_sig!("(J)V"), &[jni::JValue::Long(id as jni::sys::jlong)])?;
        Ok(())
    });
}

fn pick_file(id: u64) {
    with_activity(|env, activity| {
        env.call_method(activity, jni::jni_str!("pickFile"), jni::jni_sig!("(J)V"), &[jni::JValue::Long(id as jni::sys::jlong)])?;
        Ok(())
    });
}

type Voices = (mpsc::UnboundedSender<VoiceEvent>, Mutex<Option<mpsc::UnboundedReceiver<VoiceEvent>>>);

/// What came of recording and playing, on its way from the activity's thread to the app's.
fn voices() -> &'static Voices {
    static VOICES: OnceLock<Voices> = OnceLock::new();
    VOICES.get_or_init(|| {
        let (tx, rx) = mpsc::unbounded();
        (tx, Mutex::new(Some(rx)))
    })
}

/// `HermesActivity.onVoice`: `kind` is one of the numbers in `Voices.java`.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_medaka0213_hermes_lite_HermesActivity_onVoice<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    kind: jni::sys::jint,
    id: jni::sys::jlong,
    text: JString<'caller>,
    sound: JByteArray<'caller>,
) {
    env.with_env(|env| -> jni::errors::Result<()> {
        let id = id as u64;
        let event = match kind {
            0 => VoiceEvent::Started { id },
            1 => VoiceEvent::Recorded { id, mime: text.try_to_string(env)?, sound: env.convert_byte_array(&sound)? },
            2 => VoiceEvent::Played { id },
            _ => VoiceEvent::Failed { id, reason: text.try_to_string(env)? },
        };
        let _ = voices().0.unbounded_send(event);
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>();
}

/// The microphone and the player, through `HermesActivity`.
#[derive(Debug)]
struct AndroidVoice;

impl Voice for AndroidVoice {
    fn record(&self, id: u64) {
        with_activity(|env, activity| {
            env.call_method(activity, jni::jni_str!("record"), jni::jni_sig!("(J)V"), &[jni::JValue::Long(id as jni::sys::jlong)])?;
            Ok(())
        });
    }

    fn finish(&self) {
        call_plain(jni::jni_str!("finishRecording"));
    }

    fn cancel(&self) {
        call_plain(jni::jni_str!("cancelRecording"));
    }

    fn play(&self, id: u64, mime: String, sound: Vec<u8>) {
        with_activity(|env, activity| {
            let mime = env.new_string(&mime)?;
            let sound = env.byte_array_from_slice(&sound)?;
            let arguments = [jni::JValue::Long(id as jni::sys::jlong), jni::JValue::Object(&mime), jni::JValue::Object(&sound)];
            env.call_method(activity, jni::jni_str!("playSound"), jni::jni_sig!("(JLjava/lang/String;[B)V"), &arguments)?;
            Ok(())
        });
    }

    fn silence(&self) {
        call_plain(jni::jni_str!("stopSound"));
    }

    fn events(&self) -> BoxStream<'static, VoiceEvent> {
        match voices().1.lock().ok().and_then(|mut taken| taken.take()) {
            Some(receiver) => Box::pin(receiver),
            None => Box::pin(iced::futures::stream::pending()),
        }
    }
}

/// Shows an image full screen, to zoom into (`HermesActivity.showImage`).
fn show_image(bytes: Vec<u8>, name: String) {
    with_activity(|env, activity| {
        let bytes = env.byte_array_from_slice(&bytes)?;
        let name = env.new_string(&name)?;
        let arguments = [jni::JValue::Object(&bytes), jni::JValue::Object(&name)];
        env.call_method(activity, jni::jni_str!("showImage"), jni::jni_sig!("([BLjava/lang/String;)V"), &arguments)?;
        Ok(())
    });
}

/// What is on screen, for `HermesActivity.describe`: the labels in one string, and for each its
/// bounds and what it is: the sum of pressed (1), typed in (2), chosen (4) and dead (8).
fn describe(nodes: &[Node]) {
    let labels = nodes.iter().map(|n| n.label.replace('\u{1f}', " ")).collect::<Vec<_>>().join("\u{1f}");
    let places: Vec<f32> = nodes
        .iter()
        .flat_map(|n| {
            let kind = [n.pressable, n.editable, n.selected, n.disabled]
                .iter()
                .enumerate()
                .fold(0u8, |sum, (bit, on)| sum | (u8::from(*on) << bit));
            [n.bounds[0], n.bounds[1], n.bounds[2], n.bounds[3], f32::from(kind)]
        })
        .collect();
    with_activity(|env, activity| {
        let labels = env.new_string(&labels)?;
        let array = env.new_float_array(places.len())?;
        array.set_region(env, 0, &places)?;
        let arguments = [jni::JValue::Object(&labels), jni::JValue::Object(&array)];
        env.call_method(activity, jni::jni_str!("describe"), jni::jni_sig!("(Ljava/lang/String;[F)V"), &arguments)?;
        Ok(())
    });
}

/// Text other apps shared, on its way as the tapped notifications are.
fn shared() -> &'static Opened {
    static SHARED: OnceLock<Opened> = OnceLock::new();
    SHARED.get_or_init(|| {
        let (tx, rx) = mpsc::unbounded();
        (tx, Mutex::new(Some(rx)))
    })
}

fn shares() -> BoxStream<'static, String> {
    taken(shared())
}

/// The receiving end of one of those channels, the first time it is asked for.
fn taken(channel: &'static Opened) -> BoxStream<'static, String> {
    match channel.1.lock().ok().and_then(|mut taken| taken.take()) {
        Some(receiver) => Box::pin(receiver),
        None => Box::pin(iced::futures::stream::pending()),
    }
}

/// `HermesActivity.onShare`: another app shared this text.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_medaka0213_hermes_lite_HermesActivity_onShare<'caller>(
    mut env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    text: JString<'caller>,
) {
    env.with_env(|env| -> jni::errors::Result<()> {
        let _ = shared().0.unbounded_send(text.try_to_string(env)?);
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>();
}

/// Calls a method of the activity that takes a boolean.
fn call_flag(method: &'static jni::strings::JNIStr, flag: bool) {
    with_activity(|env, activity| {
        env.call_method(activity, method, jni::jni_sig!("(Z)V"), &[jni::JValue::Bool(flag)])?;
        Ok(())
    });
}

/// Calls a method of the activity that takes nothing and returns nothing.
fn call_plain(method: &'static jni::strings::JNIStr) {
    with_activity(|env, activity| {
        env.call_method(activity, method, jni::jni_sig!("()V"), &[])?;
        Ok(())
    });
}

/// Notifications through `HermesActivity`, which runs the receiving service.
#[derive(Debug)]
struct AndroidNotices;

impl Notices for AndroidNotices {
    fn reception(&self) -> Reception {
        let state = with_activity(|env, activity| env.call_method(activity, jni::jni_str!("reception"), jni::jni_sig!("()I"), &[])?.i());
        match state {
            Some(1) => Reception::On,
            Some(2) => Reception::Blocked,
            _ => Reception::Off,
        }
    }

    fn set_reception(&self, on: bool) {
        call_flag(jni::jni_str!("setReception"), on);
    }

    fn preview(&self) -> bool {
        with_activity(|env, activity| env.call_method(activity, jni::jni_str!("preview"), jni::jni_sig!("()Z"), &[])?.z()).unwrap_or(true)
    }

    fn set_preview(&self, preview: bool) {
        call_flag(jni::jni_str!("setPreview"), preview);
    }

    fn test(&self) {
        call_plain(jni::jni_str!("testNotification"));
    }

    fn settings(&self) {
        call_plain(jni::jni_str!("notificationSettings"));
    }

    fn signed_in(&self) {
        call_plain(jni::jni_str!("signedIn"));
    }

    fn signed_out(&self) {
        call_plain(jni::jni_str!("signedOut"));
    }

    fn viewing(&self, session: Option<&str>) {
        with_activity(|env, activity| {
            let session = env.new_string(session.unwrap_or_default())?;
            let signature = jni::jni_sig!("(Ljava/lang/String;)V");
            env.call_method(activity, jni::jni_str!("viewing"), signature, &[jni::JValue::Object(&session)])?;
            Ok(())
        });
    }

    fn opens(&self) -> BoxStream<'static, String> {
        taken(opened())
    }
}

/// Whether the system is in dark mode now.
fn night() -> bool {
    APP.get().is_some_and(|app| app.config().ui_mode_night() == UiModeNight::Yes)
}

/// Draws the system bars' icons to be read on a dark or a light background, through
/// `HermesActivity.setDarkBars`.
fn dark_bars(dark: bool) {
    call_flag(jni::jni_str!("setDarkBars"), dark);
}

/// Where the system bars, the display cutout and the keyboard cover the window, in pixels: left,
/// top, right, bottom. Set by `HermesActivity` on Android's main thread.
static COVERED: [AtomicI32; 4] = [const { AtomicI32::new(0) }; 4];

/// `HermesActivity.onInsets`: called whenever the insets change, before the activity tells the
/// native side (which the patched winit passes on as a resize, so that the app asks again).
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_medaka0213_hermes_lite_HermesActivity_onInsets(
    _env: *mut c_void,
    _class: *mut c_void,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
) {
    for (edge, px) in COVERED.iter().zip([left, top, right, bottom]) {
        edge.store(px, Ordering::Relaxed);
    }
}

/// What the status bar, the navigation bar, the cutout and the keyboard cover, in logical
/// pixels. GameActivity gives the app the whole window and draws nothing there itself.
fn insets() -> Insets {
    let Some(app) = APP.get() else { return Insets::default() };
    let scale = app.config().density().map_or(1.0, |dpi| dpi as f32 / 160.0);
    let [left, top, right, bottom] = COVERED.each_ref().map(|px| px.load(Ordering::Relaxed).max(0) as f32 / scale);
    Insets { top, right, bottom, left }
}

/// Runs `call` with the activity, on the current thread attached to the Java VM.
fn with_activity<T>(call: impl FnOnce(&mut jni::Env, &JObject) -> jni::errors::Result<T>) -> Option<T> {
    let app = APP.get()?;
    // SAFETY: the VM pointer is the process's own, valid for as long as it runs.
    let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let activity = app.activity_as_ptr();
    let result = vm.attach_current_thread(|env| -> jni::errors::Result<T> {
        // SAFETY: a global reference android-activity holds for as long as `app` lives; it is
        // only borrowed here, never deleted.
        let activity = unsafe { JObject::from_raw(env, activity.cast()) };
        let result = call(env, &activity);
        // A Java exception left pending would break the next call on this thread.
        if env.exception_check() {
            env.exception_clear();
        }
        result
    });
    result.map_err(|error| log::warn!("jni: {error}")).ok()
}

/// Puts `text` on the clipboard, through `HermesActivity.copyText` (window_clipboard has no
/// Android support).
fn copy(text: String) {
    with_activity(|env, activity| {
        let text = env.new_string(&text)?;
        env.call_method(activity, jni::jni_str!("copyText"), jni::jni_sig!("(Ljava/lang/String;)V"), &[jni::JValue::Object(&text)])?;
        Ok(())
    });
}

/// What is on the clipboard, through `HermesActivity.clipboardText`.
fn paste() -> Option<String> {
    with_activity(|env, activity| {
        let text = env.call_method(activity, jni::jni_str!("clipboardText"), jni::jni_sig!("()Ljava/lang/String;"), &[])?.l()?;
        if text.is_null() {
            return Ok(None);
        }
        env.cast_local::<JString>(text)?.try_to_string(env).map(Some)
    })
    .flatten()
}

/// Shows a text to select from, through `HermesActivity.selectText`.
fn select(text: String) {
    with_activity(|env, activity| {
        let text = env.new_string(&text)?;
        env.call_method(activity, jni::jni_str!("selectText"), jni::jni_sig!("(Ljava/lang/String;)V"), &[jni::JValue::Object(&text)])?;
        Ok(())
    });
}

/// Opens a link in another app, through `HermesActivity.openLink`.
fn open_link(url: String) {
    with_activity(|env, activity| {
        let url = env.new_string(&url)?;
        env.call_method(activity, jni::jni_str!("openLink"), jni::jni_sig!("(Ljava/lang/String;)V"), &[jni::JValue::Object(&url)])?;
        Ok(())
    });
}

/// `HermesActivity.seal` or `unseal` on `data`: `None` when Java gave null.
fn keystore(method: &'static jni::strings::JNIStr, data: &[u8]) -> Option<Vec<u8>> {
    with_activity(|env, activity| {
        let data = env.byte_array_from_slice(data)?;
        let result = env
            .call_method(activity, method, jni::jni_sig!("([B)[B"), &[jni::JValue::Object(&data)])?
            .l()?;
        if result.is_null() {
            return Ok(None);
        }
        let result = env.cast_local::<JByteArray>(result)?;
        env.convert_byte_array(&result).map(Some)
    })
    .flatten()
}

/// The saved sign-in, encrypted with a key of the Android Keystore, in the app's own storage.
#[derive(Debug)]
struct KeystoreVault {
    path: PathBuf,
}

impl Vault for KeystoreVault {
    fn load(&self) -> Option<Vec<u8>> {
        keystore(jni::jni_str!("unseal"), &std::fs::read(&self.path).ok()?)
    }

    fn store(&self, data: &[u8]) -> Result<(), String> {
        let sealed = keystore(jni::jni_str!("seal"), data).ok_or("サインインの状態を暗号化できませんでした")?;
        let part = self.path.with_extension("part");
        std::fs::write(&part, sealed)
            .and_then(|()| std::fs::rename(&part, &self.path))
            .map_err(|e| format!("サインインの状態を保存できませんでした（{}）", e.kind()))
    }

    fn clear(&self) -> Result<(), String> {
        hermes_core::session::remove_file(&self.path)
    }
}

/// fontdb finds no system fonts on Android, so the ones the UI needs are added by path.
fn load_fonts() {
    let Ok(mut system) = iced::advanced::graphics::text::font_system().write() else { return };
    let db = system.raw().db_mut();
    for name in FONTS {
        if let Err(error) = db.load_font_file(Path::new(SYSTEM_FONTS).join(name)) {
            log::warn!("font {name}: {error}");
        }
    }
    db.set_sans_serif_family("Noto Sans CJK JP");
    db.set_monospace_family("Droid Sans Mono");
}

/// Sends what the client prints (stdout and stderr) to logcat, a line at a time, on a thread that
/// ends when the pipe's write ends are all closed (see [`finish_output`]).
fn forward_output() -> Option<JoinHandle<()>> {
    let mut fds = [0; 2];
    // SAFETY: `pipe` fills `fds` with two new descriptors or fails without touching anything.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: the read end was just made and nothing else owns it.
    let reader = unsafe { std::fs::File::from_raw_fd(fds[0]) };
    let thread = std::thread::Builder::new().name("stdout".into()).spawn(move || {
        for line in BufReader::new(reader).lines().map_while(Result::ok) {
            log::info!("{line}");
        }
    });
    // Only with a reader are stdout and stderr pointed at the pipe; without one (the read end
    // went with the thread that was not made) they stay as they were.
    // SAFETY: the write end is this process's own; 1 and 2 are open descriptors of it.
    unsafe {
        if thread.is_ok() {
            libc::dup2(fds[1], libc::STDOUT_FILENO);
            libc::dup2(fds[1], libc::STDERR_FILENO);
        }
        libc::close(fds[1]);
    }
    thread.ok()
}

/// Lets the forwarding thread read the pipe to its end: points stdout and stderr elsewhere, which
/// closes the pipe's last write ends, and waits for the thread.
fn finish_output(output: JoinHandle<()>) {
    let _ = std::io::stdout().flush();
    // SAFETY: opens a descriptor of this process's own and points 1 and 2 at it.
    unsafe {
        let null = libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY);
        if null < 0 {
            return;
        }
        libc::dup2(null, libc::STDOUT_FILENO);
        libc::dup2(null, libc::STDERR_FILENO);
        libc::close(null);
    }
    let _ = output.join();
}
