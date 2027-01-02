//! The window: conversations on the left, the open conversation on the right. Narrower than
//! [`NARROW_WIDTH`] (a phone held upright, a small window), one of the two fills it at a time and
//! Back (Esc, or Android's back) returns from the conversation to the list.
//!
//! Only the rows in view and about one screen either side are built; rows outside become two spacers
//! sized from measured (or, until measured, estimated) heights. The list is anchored to the bottom,
//! so older pages are prepended without moving what is on screen.
//!
//! With `touch` (the Android build), a drag that starts on a row still scrolls, a tap is a touch
//! that moved less than [`TOUCH_SLOP`], and a flick carries on and slows down. A touch held for
//! [`LONG_PRESS`] without moving that far is a long press: it copies the message under it, and its
//! release taps nothing.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use iced::futures::stream::BoxStream;
use iced::widget::{
    Column, button, column, container, markdown, mouse_area, operation, row, scrollable, sensor, space, text,
    text_input,
};
use iced::{Element, Fill, Font, Length, Padding, Point, Size, Subscription, Task, Theme, keyboard, touch, window};
use serde_json::json;

use hermes_core::cache::{HistoryCache, Thread};
use hermes_core::live::Change;
use hermes_core::net::{self, Auth, Cookies, Endpoint};
use hermes_core::reason::say;
use hermes_core::session::{SavedLogin, Vault};
use hermes_core::transcript::{self, Entry, Role, SessionRow, Work};

pub use frame::{Place, Shortcut};
pub use settings::{kept_place, kept_scale};

use crate::link::{self as gateway, Decode, Event, Handle, Markdown, Page, Reply};
use crate::access;
use crate::clock;
use crate::metrics::{Open, Record, Recorder};

mod announce;
mod aside;
mod chat;
mod clipboard;
mod command;
mod controls;
mod frame;
mod images;
mod list;
mod marks;
mod message;
mod notices;
mod profile;
mod reply;
mod settings;
mod share;
mod tasks;
mod update;
mod voice;

pub use notices::{Notices, Reception};
pub use settings::ThemeChoice;
pub use update::{Available, UpdateFuture, Updater};
pub use voice::{Voice, VoiceEvent};

type MarkdownCache = hermes_core::cache::MarkdownCache<Markdown>;

const HISTORY_BUDGET: usize = 8 << 20;
const HISTORY_THREADS: usize = 12;
const MARKDOWN_BUDGET: usize = 2 << 20;
const MARKDOWN_ITEMS: usize = 400;
const LIST_LIMIT: u64 = 80;
const OPEN_TIMEOUT: Duration = Duration::from_secs(15);
const TOOL_PREVIEW_LINES: usize = 40;
/// With less height than this in view, only what is written and what is offered for it is shown.
const SHORT: f32 = 200.0;
/// Narrower than this (logical pixels), the list and the conversation take turns.
const NARROW_WIDTH: f32 = 640.0;
const SIDEBAR_WIDTH: f32 = 300.0;
/// How narrow and how wide the list can be dragged.
const SIDEBAR_MIN: f32 = 220.0;
const SIDEBAR_MAX: f32 = 560.0;
/// The widest a conversation is set: longer lines are hard to follow.
const COLUMN_WIDTH: f32 = 820.0;
/// A touch that moves less than this is a tap (Android's touch slop is 8 dp).
const TOUCH_SLOP: f32 = crate::touch::SLOP;
/// Finger positions this recent set a flick's speed.
const FLING_SAMPLES: Duration = Duration::from_millis(100);
/// Slower flicks stop with the finger.
const FLING_MIN_SPEED: f32 = 300.0;
/// A flick's speed falls to 1/e in this many seconds, and it stops below `FLING_STOP_SPEED`.
const FLING_DECAY: f32 = 0.35;
const FLING_STOP_SPEED: f32 = 40.0;
/// A touch held this long without moving [`TOUCH_SLOP`] is a long press (Android's is 400 to
/// 500 ms).
const LONG_PRESS: Duration = Duration::from_millis(500);
/// Room kept between a field being typed in and the edge of what is in view.
const REVEAL_MARGIN: f32 = 8.0;
/// Scrolled this far up from the newest row, the reader is reading, not following.
const HOLD: f32 = 40.0;
/// Unread conversations looked into for a failure after one list read.
const CHECKS: usize = 8;
/// How long after a change the screen is read for a screen reader.
const READ_AFTER: Duration = Duration::from_millis(150);

#[derive(Debug, Clone)]
pub struct Bench {
    pub opens: u32,
    pub sessions: Vec<String>,
    pub cache: bool,
    pub interval: Duration,
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    pub url: Option<String>,
    pub token_file: Option<PathBuf>,
    pub user: Option<String>,
    pub metrics: Option<PathBuf>,
    pub bench: Option<Bench>,
    pub dark: bool,
    /// Driven by touch (the Android build): larger targets, tap and flick handling, and Back at
    /// the list leaves the app.
    pub touch: bool,
    /// Where the system's bars and the on-screen keyboard cover the window now. Android draws
    /// them over the app and says nothing when they move, so it is asked again after a resize
    /// and while the screen is being touched.
    pub insets: Option<fn() -> Insets>,
    /// Puts text on the clipboard, where iced's own clipboard has no support (Android).
    pub copy: Option<fn(String)>,
    /// What is on the clipboard, for the composer's paste offered by a long press (Android).
    pub paste: Option<fn() -> Option<String>>,
    /// Shows a text with the platform's own selection, where it has one (Android).
    pub select: Option<fn(String)>,
    /// Shows an image a reply names, given its bytes and file name.
    pub show_image: Option<fn(Vec<u8>, String)>,
    /// Tells a screen reader what is on screen, and whether one is on (Android's TalkBack).
    pub reader: Option<fn(&[access::Node])>,
    pub reading: Option<fn() -> BoxStream<'static, bool>>,
    /// Keeps the sign-in between starts; without it, every start asks for the password.
    pub vault: Option<Arc<dyn Vault>>,
    /// Opens a web address in the browser, where a link is tapped.
    pub open: Option<fn(String)>,
    /// Notifications of what happens while the app is not open.
    pub notices: Option<Arc<dyn Notices>>,
    /// Text other apps share with this one, where the platform has that (Android).
    pub shares: Option<fn() -> BoxStream<'static, String>>,
    /// Where the reader's settings are kept.
    pub settings: Option<PathBuf>,
    /// Where to open a window of this size to be where it was left ([`Place::at`]), if that is on a
    /// screen there is now.
    pub on_screen: Option<fn((Point, f32), Size) -> Option<Point>>,
    /// Shows a desktop notification: a title, what it says, and what a click on it gives back.
    pub announce: Option<fn(String, String, String)>,
    /// The conversations of the notifications that were clicked.
    pub announced: Option<fn() -> BoxStream<'static, String>>,
    /// Whether the system is in dark mode, where iced cannot say (Android).
    pub night: Option<fn() -> bool>,
    /// Has the system's bars drawn for a dark or a light background (Android).
    pub bars: Option<fn(bool)>,
    /// Opens the platform's picture picker for this launch. What was chosen arrives on
    /// [`Options::picked`], carrying the same id. Cancelling sends nothing.
    pub pick_images: Option<fn(u64)>,
    /// The same for files of any kind.
    pub pick_files: Option<fn(u64)>,
    /// Records what is said and plays a reply read aloud, where the platform can.
    pub voice: Option<Arc<dyn Voice>>,
    /// Attaches the pictures and files on the clipboard, or those dropped, as a pick with this id.
    pub paste_images: Option<fn(u64)>,
    pub drop_images: Option<fn(u64, Vec<PathBuf>)>,
    /// Pictures the picker produced, once.
    pub picked: Option<fn() -> BoxStream<'static, Picked>>,
    /// Checks for and installs newer releases (desktop only).
    pub updater: Option<Arc<dyn Updater>>,
}

/// A picture the platform's picker returned. The bytes are not logged.
#[derive(Clone)]
pub enum Picked {
    /// How many [`Picked::File`] or [`Picked::Failed`] results will follow. Zero is a cancel.
    Expect { id: u64, count: u32 },
    File { id: u64, name: String, bytes: Vec<u8> },
    Failed { id: u64 },
}

impl std::fmt::Debug for Picked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Picked::Expect { id, count } => f.debug_struct("Expect").field("id", id).field("count", count).finish(),
            Picked::Failed { id } => f.debug_struct("Failed").field("id", id).finish(),
            Picked::File { id, name, bytes } => f.debug_struct("File").field("id", id).field("name", name).field("len", &bytes.len()).finish(),
        }
    }
}

/// The edges of the window something else covers, in logical pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Insets {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

/// How long after a resize or a touch the insets are asked for again: the keyboard and the bars
/// slide in after the touch that brings them.
const INSETS_SETTLE: Duration = Duration::from_millis(1200);
const INSETS_POLL: Duration = Duration::from_millis(150);
/// How often a desktop that does not announce its theme changes is asked for it again.
const NIGHT_POLL: Duration = Duration::from_secs(5);

/// Which of the two fills a narrow window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Pane {
    #[default]
    List,
    Thread,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scroller {
    List,
    Thread,
    /// The question or approval above the composer.
    Prompt,
    /// The models, efforts or folders to choose from.
    Picker,
    /// What can complete the word being typed.
    Offers,
}

/// The finger on the screen, followed to tell taps from drags and to measure flicks.
struct Gesture {
    finger: touch::Finger,
    /// Counts touches: a long press timer for an earlier one does nothing.
    seq: u64,
    start: Point,
    scroller: Scroller,
    /// Farthest from `start` so far.
    moved: f32,
    /// Recent (time, y) positions, oldest first.
    samples: VecDeque<(Instant, f32)>,
    /// What a long press here does (see `Msg::Hold`).
    hold: Option<Box<Msg>>,
    /// It became a long press: its release is not a tap.
    held: bool,
}

/// What a touch event leaves to do.
enum Touched {
    Nothing,
    /// A finger came down and is followed: it is a long press if it stays put.
    Started(u64),
    /// A finger lifted without dragging, with what a control under it asked for if the touch was a
    /// tap.
    Released(Option<Box<Msg>>),
}

/// A flick carrying on after the finger left: `velocity` is in scroll offset pixels a second.
struct Fling {
    scroller: Scroller,
    velocity: f32,
    last: Instant,
}

/// The flick a drag that lifted at `position` leaves, if it was going up or down fast enough.
fn flick(g: &Gesture, position: Point, now: Instant) -> Option<Fling> {
    // Sideways (a code block or a table scrolled across) does not flick up or down.
    let travel = position - g.start;
    if travel.x.abs() > travel.y.abs() {
        return None;
    }
    // Positions from the last moments: a finger that stopped before lifting does not flick.
    let &(t0, y0) = g.samples.iter().find(|(t, _)| now.duration_since(*t) <= FLING_SAMPLES)?;
    let seconds = now.duration_since(t0).as_secs_f32().max(1.0 / 120.0);
    let finger = (position.y - y0) / seconds;
    if finger.abs() < FLING_MIN_SPEED {
        return None;
    }
    // The conversation is anchored to its bottom, so its offset grows as the finger moves down
    // (towards older rows); the others' offsets grow as it moves up.
    let velocity = match g.scroller {
        Scroller::Thread => finger,
        Scroller::List | Scroller::Prompt | Scroller::Picker | Scroller::Offers => -finger,
    };
    Some(Fling { scroller: g.scroller, velocity, last: now })
}

#[derive(Debug, Clone, PartialEq)]
enum Phase {
    /// The sign-in form, with why it is there again.
    SignIn(Option<String>),
    Connecting,
    Online,
    /// The connection was lost or could not be made; the sign-in still stands.
    Offline(String),
}

/// Why the newest page is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fetch {
    /// Nothing is shown yet: the page replaces the placeholder, and the switch is timed.
    Open,
    /// Rows are shown (from memory, or from before a reconnect): newer rows are merged in.
    Refresh,
    /// The server dropped the older-page cursor: everything is read again from this page.
    Reset,
}

/// Why a call was made, so its reply lands in the right place.
enum Call {
    /// The running conversations; the saved ones are asked for next.
    LiveSessions,
    /// The saved conversations, to go after these running ones.
    Sessions(Vec<SessionRow>),
    /// The saved conversations after the last ones read.
    OlderSessions,
    /// A page below the first, read again for the list read numbered `read`: `seen` is what was
    /// read by now, down to `above`.
    Recheck { read: u64, cursor: String, above: f64, seen: HashSet<String> },
    /// The saved conversations a search finds, from the first: `read` by now, up to `cursor`, and
    /// read on until there are `until`.
    Find { query: String, cursor: Option<String>, read: Vec<SessionRow>, until: usize },
    /// Those found after the last ones read.
    FindOlder { query: String },
    /// The newest page of `session` for the selection numbered `visit`; `carry` is work from newer
    /// tool-only pages already read.
    /// `settles`: the turn that had ended when the page was asked for, so it can hold its reply.
    Latest { session: String, visit: u64, skips: u32, carry: Work, fetch: Fetch, settles: Option<u64>, read: u64 },
    /// An older page for the rows shown as of `epoch`.
    Older { session: String, epoch: u64, skips: u32, carry: Work },
    /// `session.resume` for the selection numbered `visit`.
    Attach { session: String, visit: u64 },
    Create { visit: u64 },
    /// `composed`: it came from the composer, which empties once it is accepted. `locks`: nothing
    /// else is sent until it is answered.
    /// `files`: the references of the files attached to it, sent after `text`.
    Submit { session: String, text: String, files: String, queued: bool, composed: bool, locks: bool },
    Steer { session: String, text: String },
    /// `turn`: the one it was asked to stop.
    Interrupt { session: String, turn: u64 },
    /// A command, or what can complete the word being typed.
    Command(command::Asked),
    /// An answer, with the composer's text it came from.
    Respond { session: String, prompt: String, typed: Option<String> },
    /// What the listed conversations are doing.
    Activities,
    /// The scheduled jobs, for the cron tab.
    Jobs,
    Profiles,
    /// A subscription still on its way for the profile left: it ends where it began.
    Leaving { profile: Option<String> },
    /// What happened in an unread conversation that brought it to `count` messages; `again`
    /// once it is asked from the start of the server's replay.
    Check { session: String, count: u64, again: bool },
    /// The projects a conversation can be moved to.
    Projects { session: String },
    /// `model.options` for the open conversation.
    ModelOptions { session: String },
    /// `config.set` of the reasoning effort.
    SetEffort { session: String, level: String },
    /// `projects.list`, to choose a working directory.
    ListFolders { session: String },
    /// `session.cwd.set`.
    SetCwd { session: String, path: String, name: String },
    /// `image.attach_bytes`. `thumb` is shown once the Gateway keeps the picture.
    /// `id` is the operation; a later one is not cleared by this reply. `profile` and `account`
    /// are where it was sent, so a success after a switch can still be detached there.
    AttachImage { id: u64, session: String, name: String, thumb: hermes_core::images::Raster, profile: Option<String>, account: Option<String> },
    /// `file.attach`, with the same fields.
    AttachFile { id: u64, session: String, name: String, profile: Option<String>, account: Option<String> },
    /// `prompt.btw`.
    /// `id` is `Aside::id`: another may have been asked since. `typed` is what the composer held,
    /// for when it is refused.
    Aside { session: String, id: String, typed: String },
    /// The background processes and subagents.
    Tasks(tasks::Asked),
    /// `image.detach`.
    DetachImage { session: String, path: String },
    /// A change to a conversation; `again` once it has been sent with the current fences.
    Mutate { session: String, change: list::Mutation, again: bool, profile: Option<String> },
    /// Nothing to do with the reply.
    Ignore,
}

struct BenchRun {
    done: u32,
    next: usize,
    seq: u64,
    /// An open is being timed and has not ended yet, by a drawn frame or by a failure.
    pending: bool,
}

#[derive(Debug, Default, Clone, Copy)]
struct ViewWindow {
    from_bottom: f32,
    from_top: f32,
    height: f32,
    width: f32,
}

pub struct App {
    opts: Options,
    phase: Phase,
    url_input: String,
    user_input: String,
    password_input: String,
    connection: Option<gateway::Connection>,
    generation: u64,
    /// The server and user of a password sign-in or a saved one (none for a token).
    account: Option<(Endpoint, String)>,
    /// The connection being made sends a typed password: if it fails, the form stays.
    typed_password: bool,
    /// The saved sign-in, as the vault holds it.
    login: Option<SavedLogin>,
    /// Why the sign-in could not be saved.
    save_error: Option<String>,
    /// The server and account the conversations in memory came from.
    context: Option<String>,
    gateway: Option<Handle>,
    calls: HashMap<u64, Call>,
    sessions: Vec<SessionRow>,
    list_error: Option<String>,
    selected: Option<String>,
    thread: Option<Thread>,
    opening: bool,
    open_error: Option<String>,
    older_pending: bool,
    history: HistoryCache,
    md: MarkdownCache,
    window: ViewWindow,
    expanded: HashSet<i64>,
    timing: Option<Open>,
    /// Counts selections; a newest-page reply for an earlier one is dropped.
    open_seq: u64,
    /// Counts replacements of the shown rows; an older-page reply for earlier rows is dropped.
    thread_epoch: u64,
    awaiting_draw: bool,
    last_record: Option<Record>,
    recorder: Recorder,
    bench: Option<BenchRun>,
    started: Instant,
    list_pending_draw: bool,
    startup_reported: bool,
    /// The window's width and height in logical pixels.
    width: f32,
    height: f32,
    /// Where the window was moved to, in the system\'s units.
    /// The first and the last row a selection may reach into: they stay built.
    held_rows: Option<(i64, i64)>,
    pane: Pane,
    gesture: Option<Gesture>,
    /// What a touch control asked for on its release, waiting for the finger's own release to say
    /// whether the touch was a tap (see `Msg::Tap`).
    pending_tap: Option<Box<Msg>>,
    /// What a long press would do, waiting for the finger's own press (see `Msg::Hold`).
    pending_hold: Option<Box<Msg>>,
    /// Whose scroller the finger coming down is on, where its place alone does not say.
    pending_scroller: Option<Scroller>,
    /// Touches so far (`Gesture::seq`).
    touches: u64,
    fling: Option<Fling>,
    insets: Insets,
    /// Until when the insets are asked for again (`INSETS_SETTLE`).
    insets_until: Option<Instant>,
    /// How far the list is scrolled, to put it back after a narrow window showed a conversation.
    list_offset: f32,
    /// The list's viewport and content sizes when it last reported, to tell a move by the reader
    /// from one that only follows a new size.
    list_sizes: Option<(Size, Size)>,
    /// The attached conversation and the composer.
    chat: chat::Chat,
    /// The search, the filter and the actions of the list.
    list: list::List,
    /// The window has the focus: on Android, that the app is in front.
    focused: bool,
    /// The theme, and whether the settings are shown.
    settings: settings::Settings,
    /// What the notification settings show, where the platform has notifications.
    notices: notices::Panel,
    /// The conversation the platform was last told is on screen.
    viewing: Option<String>,
    /// Text another app shared, waiting for a conversation to be chosen.
    shared: Option<String>,
    /// The conversation of a tapped notification, to open once connected.
    pending_open: Option<String>,
    /// Reconnects tried since the last connection, which sets how long the next one waits.
    retries: u32,
    /// A try to reconnect is waiting its turn.
    retry_pending: Option<u64>,
    /// Completions, and the panel a command opened.
    commands: command::Commands,
    clip: clipboard::Clip,
    /// The panel of background processes and subagents.
    tasks: tasks::Tasks,
    voice: voice::State,
    profiles: profile::Profiles,
    marks: marks::Marks,
    /// A screen reader is on: the screen is read for it after what changes it.
    reading: bool,
    /// Images being read from the Gateway, by path, to open full screen.
    fetching: std::collections::HashSet<String>,
    /// Small previews of those pictures, kept while this account is open.
    previews: images::Previews,
    /// Counts what images are asked for: the conversations of one account and profile.
    image_epoch: u64,
    /// Counts image encodes, attaches and picker launches for the life of the window, so a
    /// recreated conversation cannot reuse an id an older result still carries.
    image_seq: u64,
    /// A reading is on its way.
    reading_due: bool,
    /// What the reader was last told.
    read: Vec<access::Node>,
    /// Newest pages asked for, and the newest of those whose rows are shown.
    reads: u64,
    applied_read: u64,
    /// In-app update status and banner state.
    updater: update::Panel,
}

/// Where the list's scroller is, and the sizes that bound it.
#[derive(Debug, Clone, Copy)]
pub struct ListView {
    offset: f32,
    bounds: Size,
    content: Size,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Resized(Size),
    /// The window was moved to this place.
    Moved(Point),
    /// Whether the window that was moved or resized is maximized.
    Placed(Place),
    CloseRequested(window::Id),
    Shortcut(Shortcut),
    /// Text of the conversation is selected, or no longer.
    Selecting(bool),
    /// The composer is pasted to.
    Paste,
    /// A desktop notification of this conversation was clicked.
    Announced(String),
    /// Escape, where a field took it.
    Escape,
    /// Tab, and whether it goes back.
    Tab(bool),
    /// An up or down arrow no field took.
    Step(i32),
    /// The window's scale changed; its logical size is asked for again.
    Rescaled(window::Id),
    Back,
    Touch(touch::Event),
    FlingFrame(Instant),
    Insets(Instant),
    ListScrolled(ListView),
    /// A release on a touch row: acted on only if the touch did not drag.
    Tap(Box<Msg>),
    /// A press on something a long press acts on: what it does.
    Hold(Box<Msg>),
    /// A finger came down on the question or approval card.
    PromptTouched,
    /// On a list of models, efforts or folders.
    PickerTouched,
    /// On what can complete a command.
    OffersTouched,
    /// The touch with this number has been down for [`LONG_PRESS`].
    LongPress(u64),
    /// Puts the text of the row with this key on the clipboard.
    CopyEntry(i64),
    /// From the connection with this generation.
    Gateway(u64, Event),
    UrlChanged(String),
    UserChanged(String),
    PasswordChanged(String),
    SignIn,
    Reconnect,
    SignOut,
    SignedOut(Result<(), String>),
    /// Removes the saved server, user and session.
    ForgetLogin,
    Select(String),
    ReloadList,
    LoadOlder,
    Scrolled(scrollable::Viewport),
    Measured(i64, Size),
    ToggleWork(i64),
    Frame,
    OpenLink(String),
    /// Puts this text on the clipboard.
    CopyText(String),
    /// Back to the newest message.
    JumpToLatest,
    /// Something done with the message of this row.
    Message(message::MessageOp, i64),
    /// Completions, and the panel a command opened.
    Command(command::CommandMsg),
    /// Pasting, and selecting from what was said.
    Clip(clipboard::ClipMsg),
    /// A screen reader was turned on or off.
    Reading(bool),
    /// An image a reply names is wanted, and has been read from the Gateway.
    OpenImage(String),
    Image { path: String, result: Result<Vec<u8>, String>, epoch: u64 },
    /// Time to read the screen again, and what was read.
    Describe,
    Described(Vec<access::Node>),
    Compose(iced::widget::text_editor::Action),
    /// The composer's main button: send, or steer the running turn.
    Submit,
    /// Sends what is in the composer as the next turn.
    Queue,
    Stop,
    NewChat,
    StreamMeasured(Size),
    AutoReconnect(u64),
    /// Whether the keyboard is composing text.
    Composing(String),
    /// The list's search, filters and actions.
    List(list::ListMsg),
    /// One cron job's runs, as read over HTTP for that job and account.
    CronRuns { job: String, result: Result<serde_json::Value, String>, epoch: u64, sent: u64 },
    /// Non-cron conversations read over HTTP from `/api/sessions?exclude_sources=cron`.
    StoredChats { offset: usize, result: Result<serde_json::Value, String>, epoch: u64, generation: u64, sent: u64 },
    /// The settings.
    Settings(settings::SettingsMsg),
    /// Update checking and installation.
    Update(update::UpdateMsg),
    /// The system went dark or light.
    SystemTheme(iced::theme::Mode),
    /// Time to ask the desktop whether it is dark, and the answer.
    Night,
    NightRead(bool),
    /// The notification settings.
    Notify(notices::NoticeMsg),
    /// A notification of this conversation was tapped.
    OpenConversation(String),
    /// Another app shared this text.
    Shared(String),
    DropShared,
    Focused(bool),
    /// An answer to the question with this id: an approval's choice, or a clarify's answer.
    Respond { prompt: String, value: String },
    /// Picks or drops one of the choices of a question that takes several.
    /// A choice of a question, and the question it was made for.
    Pick(String, String),
    /// The answer button of a question, pressed for it.
    Answer(String),
    SendPicked,
    BenchNext,
    BenchTimeout(u64),
    /// A picture from the platform's picker.
    Picked(Picked),
    /// Attaching a picture, or a preview of one a reply names.
    ImageOp(images::ImageMsg),
    /// The background processes and subagents.
    Tasks(tasks::TaskMsg),
    /// A side question.
    Aside(aside::AsideMsg),
    /// Recording, and reading a reply aloud.
    Voice(voice::VoiceMsg),
    /// The model, the effort, the working directory, or the todo list.
    Control(controls::ControlMsg),
    /// Shows or hides the composer's model, effort, folder and image controls.
    ToggleControls,
    /// The list's edge is dragged to here, let go, or put back.
    Sidebar(f32),
    SidebarDone,
    SidebarReset,
}

fn scroller_id() -> iced::widget::Id {
    iced::widget::Id::new("thread")
}

fn list_id() -> iced::widget::Id {
    iced::widget::Id::new("list")
}

fn prompt_scroller_id() -> iced::widget::Id {
    iced::widget::Id::new("prompt")
}

/// No wider than a line is easy to follow, in the middle of what there is.
fn centered(content: Element<'_, Msg>) -> Element<'_, Msg> {
    container(container(content).max_width(COLUMN_WIDTH).width(Fill)).center_x(Fill).into()
}

/// The models, efforts or folders to choose from.
fn picker_scroller_id() -> iced::widget::Id {
    iced::widget::Id::new("picker")
}

/// What can complete the word being typed.
fn offers_id() -> iced::widget::Id {
    iced::widget::Id::new("offers")
}

fn signin_id() -> iced::widget::Id {
    iced::widget::Id::new("signin")
}

/// Window sizes, Back, and touches, whoever else handled them.
fn platform_event(event: iced::Event, status: iced::event::Status, window: window::Id) -> Option<Msg> {
    use keyboard::key::Named;
    match event {
        iced::Event::Window(window::Event::Opened { size, .. } | window::Event::Resized(size)) => Some(Msg::Resized(size)),
        // A new scale with the same pixels is a new logical size, and no `Resized` may follow.
        iced::Event::Window(window::Event::Rescaled(_)) => Some(Msg::Rescaled(window)),
        iced::Event::Window(window::Event::Focused) => Some(Msg::Focused(true)),
        iced::Event::Window(window::Event::Unfocused) => Some(Msg::Focused(false)),
        iced::Event::Window(window::Event::FileHovered(_)) => Some(Msg::ImageOp(images::ImageMsg::Hovered(true))),
        iced::Event::Window(window::Event::FilesHoveredLeft) => Some(Msg::ImageOp(images::ImageMsg::Hovered(false))),
        iced::Event::Window(window::Event::FileDropped(path)) => Some(Msg::ImageOp(images::ImageMsg::Dropped(path))),
        iced::Event::Window(window::Event::Moved(at)) => Some(Msg::Moved(at)),
        iced::Event::Window(window::Event::CloseRequested) => Some(Msg::CloseRequested(window)),
        iced::Event::Keyboard(keyboard::Event::KeyPressed { ref key, ref modified_key, physical_key, modifiers, .. })
            if frame::shortcut(key, modified_key, physical_key, modifiers).is_some() =>
        {
            frame::shortcut(key, modified_key, physical_key, modifiers).map(Msg::Shortcut)
        }
        iced::Event::Keyboard(keyboard::Event::KeyPressed { key: keyboard::Key::Named(Named::Escape), .. })
            if status == iced::event::Status::Captured =>
        {
            Some(Msg::Escape)
        }
        iced::Event::Keyboard(keyboard::Event::KeyPressed { key: keyboard::Key::Named(named), modifiers, .. })
            if status == iced::event::Status::Ignored && matches!(named, Named::Tab | Named::ArrowUp | Named::ArrowDown) =>
        {
            Some(match named {
                Named::Tab => Msg::Tab(modifiers.shift()),
                Named::ArrowUp => Msg::Step(-1),
                _ => Msg::Step(1),
            })
        }
        iced::Event::Keyboard(keyboard::Event::KeyPressed { key: keyboard::Key::Named(named), .. })
            if status == iced::event::Status::Ignored && matches!(named, Named::Escape | Named::BrowserBack | Named::GoBack) =>
        {
            Some(Msg::Back)
        }
        iced::Event::Touch(event) => Some(Msg::Touch(event)),
        iced::Event::InputMethod(event) => Some(Msg::Composing(match event {
            iced::advanced::input_method::Event::Preedit(text, _) => text,
            _ => String::new(),
        })),
        _ => None,
    }
}

impl App {
    pub fn new(opts: Options, started: Instant) -> (Self, Task<Msg>) {
        let mut app = Self {
            url_input: opts.url.clone().unwrap_or_default(),
            user_input: opts.user.clone().unwrap_or_default(),
            password_input: String::new(),
            phase: Phase::SignIn(None),
            connection: None,
            generation: 0,
            account: None,
            typed_password: false,
            login: None,
            save_error: None,
            context: None,
            gateway: None,
            calls: HashMap::new(),
            sessions: Vec::new(),
            list_error: None,
            selected: None,
            thread: None,
            opening: false,
            open_error: None,
            older_pending: false,
            history: HistoryCache::new(HISTORY_BUDGET, HISTORY_THREADS),
            md: MarkdownCache::new(MARKDOWN_BUDGET, MARKDOWN_ITEMS),
            window: ViewWindow { from_bottom: 0.0, from_top: f32::MAX, height: 700.0, width: 760.0 },
            expanded: HashSet::new(),
            timing: None,
            open_seq: 0,
            thread_epoch: 0,
            awaiting_draw: false,
            last_record: None,
            recorder: Recorder::new(opts.metrics.clone()),
            bench: None,
            started,
            list_pending_draw: false,
            startup_reported: false,
            width: 1120.0,
            height: 760.0,
            held_rows: None,
            pane: Pane::List,
            gesture: None,
            pending_tap: None,
            pending_hold: None,
            pending_scroller: None,
            touches: 0,
            fling: None,
            insets: Insets::default(),
            insets_until: None,
            list_offset: 0.0,
            list_sizes: None,
            chat: chat::Chat::default(),
            list: list::List::default(),
            focused: true,
            settings: settings::Settings::load(opts.settings.clone(), opts.dark),
            notices: notices::Panel::default(),
            viewing: None,
            shared: None,
            pending_open: None,
            retries: 0,
            retry_pending: None,
            commands: command::Commands::default(),
            clip: clipboard::Clip::default(),
            tasks: tasks::Tasks::default(),
            voice: voice::State::default(),
            profiles: profile::Profiles::new(opts.settings.as_ref().map(|p| p.with_file_name("profile.json"))),
            marks: marks::Marks::load(opts.settings.as_ref().map(|p| p.with_file_name("seen.json"))),
            reading: false,
            fetching: Default::default(),
            previews: images::Previews::default(),
            image_epoch: 0,
            image_seq: 0,
            reading_due: false,
            read: Vec::new(),
            reads: 0,
            applied_read: 0,
            updater: update::Panel::default(),
            opts,
        };
        app.watch_insets();
        if let Some(place) = app.settings.place.filter(|_| !app.opts.touch) {
            let scale = app.settings.scale;
            (app.width, app.height) = (place.size.width / scale, place.size.height / scale);
        }
        app.read_night();
        app.report_bars();
        app.login = app.opts.vault.as_ref().and_then(|v| v.load()).and_then(|data| SavedLogin::from_bytes(&data));
        let mut task = Task::none();
        if app.opts.token_file.is_some() {
            if app.opts.url.is_some() && app.connect_with_token() {
                task = app.retry_later();
            }
        } else {
            app.resume_saved_login();
        }
        // A desktop says when its theme changes, not what it is at the start: it is asked.
        // (Android's night mode is read directly.)
        if app.opts.night.is_none() {
            task = Task::batch([task, iced::system::theme().map(Msg::SystemTheme)]);
        }
        let check_update = app.check_update_at_start();
        let focus = app.focus_sign_in();
        (app, Task::batch([task, check_update, focus]))
    }

    /// At start: connects with the saved session, unless the command line names another server or
    /// user, which leaves the form to the reader.
    fn resume_saved_login(&mut self) {
        let Some(login) = &self.login else { return };
        let same_url = self.opts.url.as_deref().is_none_or(|u| Endpoint::parse(u).is_ok_and(|e| e.origin() == login.origin));
        let same_user = self.opts.user.as_deref().is_none_or(|u| u == login.user);
        if same_url && same_user {
            self.url_input = login.origin.clone();
            self.user_input = login.user.clone();
            self.resume_login();
        }
    }

    /// Connects with the saved session cookies. `false` when there are none.
    fn resume_login(&mut self) -> bool {
        // What receives notifications may have renewed the cookies meanwhile.
        let saved = self.opts.vault.as_ref().and_then(|v| v.load()).and_then(|data| SavedLogin::from_bytes(&data));
        if let (Some(saved), Some(login)) = (saved, &self.login) {
            if saved.origin == login.origin && saved.user == login.user && !saved.cookies.is_empty() {
                self.login = Some(saved);
            }
        }
        let Some(login) = self.login.as_ref().filter(|l| !l.cookies.is_empty()) else { return false };
        let Ok(endpoint) = Endpoint::parse(&login.origin) else { return false };
        let (user, cookies) = (login.user.clone(), login.cookies.clone());
        self.connect_account(endpoint, user, Auth::Session(cookies));
        // Also when this connection fails: reception tries for itself.
        if let Some(notices) = &self.opts.notices {
            notices.signed_in();
        }
        true
    }

    /// Connects as `user` on `endpoint`, with a password or with a sign-in's cookies.
    fn connect_account(&mut self, endpoint: Endpoint, user: String, auth: Auth) {
        let context = format!("{}#user:{user}", endpoint.origin());
        self.account = Some((endpoint.clone(), user));
        self.typed_password = matches!(auth, Auth::Password { .. });
        self.connect(endpoint, auth, context);
    }

    /// Saves the sign-in for the next start.
    fn keep_login(&mut self, login: SavedLogin) {
        if let Some(vault) = &self.opts.vault {
            self.save_error = vault.store(&login.to_bytes()).err();
            if let Some(error) = &self.save_error {
                self.recorder.note(&format!("save_login failed: {error}"));
            }
        }
        self.login = Some(login);
    }

    /// The session is over (signed out, or refused): its cookies go, the server and user stay.
    fn end_session(&mut self) {
        let Some(mut login) = self.login.take() else { return };
        login.cookies = Cookies::default();
        // The old cookies are removed first, so a write that fails cannot leave them for the next
        // start.
        let removed = self.opts.vault.as_ref().map_or(Ok(()), |v| v.clear());
        self.keep_login(login);
        if let (Err(error), true) = (removed, self.save_error.is_some()) {
            self.save_error = Some(format!("{error}。「保存した接続先を削除」でもう一度消してください"));
        }
    }

    /// Signs out of the account shown: ends its session here and on the server, and shows the
    /// form.
    fn sign_out(&mut self) -> Task<Msg> {
        // First: what receives must not read, or write back, a session that is ending.
        if let Some(notices) = &self.opts.notices {
            notices.signed_out();
        }
        self.pending_open = None;
        self.settings.shown = false;
        let account = self.account.take();
        // The saved session is the shown account's, or, while a sign-in elsewhere is still on its
        // way, another one's, which is left alone. Cookies only go back where they came from.
        let session = self.login.as_ref().filter(|l| !l.cookies.is_empty()).and_then(|login| {
            let (endpoint, user) = account.as_ref()?;
            (endpoint.origin() == login.origin && *user == login.user).then(|| (endpoint.clone(), login.cookies.clone()))
        });
        if session.is_some() {
            self.end_session();
        }
        self.connection = None;
        self.gateway = None;
        self.calls.clear();
        self.forget_conversations();
        self.context = None;
        self.phase = Phase::SignIn(None);
        match session {
            Some((endpoint, cookies)) => Task::perform(async move { net::sign_out(&endpoint, cookies).await }, Msg::SignedOut),
            None => Task::none(),
        }
    }

    pub fn title(&self) -> String {
        match &self.thread {
            Some(t) if !t.title.is_empty() => format!("{} — Hermes Desktop Lite", t.title),
            _ => "Hermes Desktop Lite".into(),
        }
    }

    /// `context` names the server and account. Conversations from another one are dropped first, so
    /// none of them shows while the new list loads or gets asked for on the new server.
    fn connect(&mut self, endpoint: Endpoint, auth: Auth, context: String) {
        if self.context.as_deref() != Some(context.as_str()) {
            self.forget_conversations();
            self.profiles.enter(&context);
            self.marks.scope(self.profiles.scope());
            self.context = Some(context);
        }
        self.generation += 1;
        self.list.cancel_chats();
        self.gateway = None;
        self.calls.clear();
        self.phase = Phase::Connecting;
        self.connection = Some(gateway::Connection {
            generation: self.generation,
            endpoint,
            auth: Arc::new(Mutex::new(Some(auth))),
        });
    }

    fn forget_conversations(&mut self) {
        self.image_epoch += 1;
        self.fetching.clear();
        self.clear_previews();
        self.leave_voice();
        self.tasks.close();
        self.chat = chat::Chat::default();
        self.commands = command::Commands::default();
        self.clip = clipboard::Clip::default();
        self.list.forget_server();
        self.pane = Pane::List;
        self.sessions.clear();
        self.list_error = None;
        self.selected = None;
        self.thread = None;
        self.open_seq += 1;
        self.thread_epoch += 1;
        self.opening = false;
        self.open_error = None;
        self.older_pending = false;
        self.history.clear();
        self.md.clear();
        self.expanded.clear();
        self.timing = None;
        self.awaiting_draw = false;
        self.last_record = None;
    }

    /// `true` when it did not connect for a reason that may pass.
    fn connect_with_token(&mut self) -> bool {
        let endpoint = match Endpoint::parse(&self.url_input) {
            Ok(e) => e,
            Err(reason) => {
                self.phase = Phase::Offline(reason);
                return false;
            }
        };
        if !endpoint.is_loopback() {
            self.phase = Phase::Offline(net::TOKEN_LOOPBACK_ONLY.into());
            return false;
        }
        let Some(path) = self.opts.token_file.clone() else { return false };
        // Read at each connect: a rotated token is picked up, and it is not held between connections.
        match std::fs::read_to_string(&path) {
            Ok(token) if !token.trim().is_empty() => {
                let context = format!("{}#token:{}", endpoint.origin(), path.display());
                self.account = None;
                self.typed_password = false;
                self.connect(endpoint, Auth::Token(token.trim().to_string()), context);
            }
            _ => {
                self.phase = Phase::Offline("トークンファイルを読めませんでした".into());
                return true;
            }
        }
        false
    }

    pub fn subscription(&self) -> Subscription<Msg> {
        let mut subs = Vec::new();
        if let Some(connection) = &self.connection {
            let tagged = gateway::subscription(connection.clone()).with(connection.generation);
            subs.push(tagged.map(|(generation, event)| Msg::Gateway(generation, event)));
        }
        // Frame events only while a first draw is being timed, or a flick runs: an idle window
        // wakes for nothing.
        if self.awaiting_draw || self.list_pending_draw {
            subs.push(window::frames().map(|_| Msg::Frame));
        }
        if self.fling.is_some() {
            subs.push(window::frames().map(Msg::FlingFrame));
        }
        if self.insets_until.is_some() {
            subs.push(iced::time::every(INSETS_POLL).map(Msg::Insets));
        }
        if self.polling() {
            subs.push(iced::time::every(list::POLL).map(|_| Msg::List(list::ListMsg::Poll)));
        }
        subs.push(iced::event::listen_with(platform_event));
        subs.extend(self.notice_opens());
        subs.extend(self.voice_events());
        if self.tasks.shown() && self.gateway.is_some() && self.focused {
            subs.push(iced::time::every(tasks::POLL).map(|_| Msg::Tasks(tasks::TaskMsg::Read)));
        }
        if let Some(reading) = self.opts.reading {
            subs.push(Subscription::run(reading).map(Msg::Reading));
        }
        if let Some(shares) = self.opts.shares {
            subs.push(Subscription::run(shares).map(Msg::Shared));
        }
        if let Some(announced) = self.opts.announced {
            subs.push(Subscription::run(announced).map(Msg::Announced));
        }
        if let Some(picked) = self.opts.picked {
            subs.push(Subscription::run(picked).map(Msg::Picked));
        }
        if self.opts.night.is_none() {
            subs.push(iced::system::theme_changes().map(Msg::SystemTheme));
        }
        // A desktop whose changes the window does not hear (Linux, see main.rs) is asked again.
        if self.opts.night.is_some() && !self.opts.touch {
            subs.push(iced::time::every(NIGHT_POLL).map(|_| Msg::Night));
        }
        Subscription::batch(subs)
    }

    /// One of the list and the conversation at a time.
    fn narrow(&self) -> bool {
        self.width - self.insets.left - self.insets.right < NARROW_WIDTH
    }

    /// What bars and the keyboard leave of the window's height.
    fn visible_height(&self) -> f32 {
        self.height - self.insets.top - self.insets.bottom
    }

    /// A phone on its side with the keyboard up. A narrow one keeps the way back to the list.
    fn short(&self) -> bool {
        self.opts.touch && !self.narrow() && self.visible_height() < SHORT
    }

    /// In a narrow window, the conversation is in front: it is chosen and its pane is up.
    fn thread_in_front(&self) -> bool {
        self.pane == Pane::Thread && self.thread.is_some()
    }

    /// Reads the insets now and keeps reading them for a while, if the platform has them.
    fn watch_insets(&mut self) {
        if self.opts.insets.is_some() {
            self.read_insets();
            self.insets_until = Some(Instant::now() + INSETS_SETTLE);
        }
    }

    fn read_insets(&mut self) {
        if let Some(insets) = self.opts.insets {
            // The platform measures them without the text's size.
            let Insets { top, right, bottom, left } = insets();
            let scale = self.settings.scale;
            self.insets = Insets { top: top / scale, right: right / scale, bottom: bottom / scale, left: left / scale };
        }
        self.read_night();
    }

    /// The pane a narrow layout hid and the current, wider one shows again. Hidden, its scroller
    /// was dropped, so the one shown now starts at its default position.
    fn reappearing(&self, was_narrow: bool) -> Option<Scroller> {
        if !was_narrow || self.narrow() {
            None
        } else if self.thread_in_front() {
            Some(Scroller::List)
        } else {
            self.thread.as_ref().map(|_| Scroller::Thread)
        }
    }

    /// Puts a scroller made anew where the reader left that pane.
    fn restore(&self, scroller: Option<Scroller>) -> Task<Msg> {
        match scroller {
            Some(Scroller::List) => operation::scroll_to(list_id(), scrollable::AbsoluteOffset { x: 0.0, y: self.list_offset }),
            Some(Scroller::Thread) => {
                operation::scroll_to(scroller_id(), scrollable::AbsoluteOffset { x: 0.0, y: self.window.from_bottom })
            }
            // Its scroller is not one that comes and goes with a pane.
            Some(Scroller::Prompt | Scroller::Picker | Scroller::Offers) | None => Task::none(),
        }
    }

    fn back(&mut self) -> Task<Msg> {
        if self.close_menu() {
            return Task::none();
        }
        if self.thread_in_front() && (self.close_offers() || self.close_picker()) {
            return self.focus_composer();
        }
        if self.thread_in_front() && (self.close_selection() || self.close_panel() || self.tasks.close()) {
            return Task::none();
        }
        if crate::select::clear() {
            self.held_rows = None;
            return Task::none();
        }
        if self.list_visible() && (self.close_actions() || std::mem::take(&mut self.settings.shown)) {
            return self.restore(Some(Scroller::List));
        }
        if self.narrow() && self.thread_in_front() {
            self.pane = Pane::List;
            self.fling = None;
            self.catch_up_list();
            return self.restore(Some(Scroller::List));
        }
        // Back from the top of a phone app leaves it; a desktop window stays open.
        if self.opts.touch { iced::exit() } else { Task::none() }
    }

    fn scroller_at(&self, at: Point) -> Scroller {
        let thread = if self.narrow() { self.thread_in_front() } else { at.x - self.insets.left >= self.sidebar_width() };
        if thread { Scroller::Thread } else { Scroller::List }
    }

    /// The list was scrolled near its end.
    fn list_near_end(&mut self) -> Task<Msg> {
        if !self.list.shows_all() {
            return Task::none();
        }
        if self.has_loaded_chats() {
            return self.read_older_chats();
        }
        self.read_older_list();
        Task::none()
    }

    /// Follows one finger: how far it moved (for taps and long presses) and how fast it left (for
    /// flicks). On its release, gives what a control asked for, if the touch was a tap.
    fn on_touch(&mut self, event: touch::Event) -> Touched {
        let now = Instant::now();
        match event {
            touch::Event::FingerPressed { id, position } => {
                // Asked for by what is under this finger, so not for a finger already followed.
                let hold = self.pending_hold.take();
                let under = self.pending_scroller.take();
                if self.gesture.is_some() {
                    return Touched::Nothing;
                }
                self.fling = None;
                self.touches += 1;
                let scroller = under.unwrap_or_else(|| self.scroller_at(position));
                self.gesture = Some(Gesture {
                    finger: id,
                    seq: self.touches,
                    start: position,
                    scroller,
                    moved: 0.0,
                    samples: VecDeque::from([(now, position.y)]),
                    hold,
                    held: false,
                });
                Touched::Started(self.touches)
            }
            touch::Event::FingerMoved { id, position } => {
                let Some(g) = self.gesture.as_mut().filter(|g| g.finger == id) else { return Touched::Nothing };
                g.moved = g.moved.max(position.distance(g.start));
                g.samples.push_back((now, position.y));
                while g.samples.len() > 2 && now.duration_since(g.samples[0].0) > FLING_SAMPLES {
                    g.samples.pop_front();
                }
                Touched::Nothing
            }
            touch::Event::FingerLifted { id, position } => {
                let Some(g) = self.gesture.take_if(|g| g.finger == id) else {
                    // Another finger (a second one, not followed): what its control asked for
                    // goes with it, so a later release of the followed finger does not act on it.
                    self.pending_tap = None;
                    return Touched::Nothing;
                };
                // Where it lifted counts too: the moves in between may come in one batch with it.
                let dragged = g.moved.max(position.distance(g.start)) >= TOUCH_SLOP;
                let tap = self.pending_tap.take();
                if dragged {
                    self.fling = flick(&g, position, now);
                    Touched::Nothing
                } else {
                    Touched::Released(tap.filter(|_| !g.held))
                }
            }
            touch::Event::FingerLost { id, .. } => {
                if self.gesture.take_if(|g| g.finger == id).is_some() {
                    self.pending_tap = None;
                }
                Touched::Nothing
            }
        }
    }

    /// The touch numbered `seq` has been down for [`LONG_PRESS`]: if it is still down and has not
    /// dragged, it is a long press.
    fn long_press(&mut self, seq: u64) -> Task<Msg> {
        let Some(g) = self.gesture.as_mut().filter(|g| g.seq == seq && !g.held && g.moved < TOUCH_SLOP) else {
            return Task::none();
        };
        g.held = true;
        let hold = g.hold.take();
        self.pending_tap = None;
        hold.map_or_else(Task::none, |msg| self.update(*msg))
    }

    /// Whether the sign-in form is what the window shows.
    fn signing_in(&self) -> bool {
        matches!(self.phase, Phase::SignIn(_))
    }

    /// Scrolls the sign-in form so that the field being typed in is not under the keyboard.
    fn reveal_field(&self) -> Task<Msg> {
        if !self.opts.touch || !self.signing_in() {
            return Task::none();
        }
        iced::advanced::widget::operate(FocusedField::default())
            .then(|dy| operation::scroll_by(signin_id(), scrollable::AbsoluteOffset { x: 0.0, y: dy }))
    }

    fn fling_frame(&mut self, now: Instant) -> Task<Msg> {
        let Some(fling) = self.fling.as_mut() else { return Task::none() };
        let seconds = now.saturating_duration_since(fling.last).as_secs_f32().min(0.05);
        fling.last = now;
        let delta = fling.velocity * seconds;
        fling.velocity *= (-seconds / FLING_DECAY).exp();
        let id = match fling.scroller {
            Scroller::Thread => scroller_id(),
            Scroller::List => list_id(),
            Scroller::Prompt => prompt_scroller_id(),
            Scroller::Picker => picker_scroller_id(),
            Scroller::Offers => offers_id(),
        };
        if fling.velocity.abs() < FLING_STOP_SPEED {
            self.fling = None;
        }
        operation::scroll_by(id, scrollable::AbsoluteOffset { x: 0.0, y: delta })
    }

    fn call(&mut self, method: &'static str, params: serde_json::Value, decode: Decode, purpose: Call) -> bool {
        self.send_call(method, params, decode, purpose, self.profiles.chosen.clone())
    }

    /// Like [`Self::call`], but `profile` is the one the call is about. `None` is the server's
    /// default, and is not replaced with whichever profile is on screen now.
    fn send_call(&mut self, method: &'static str, mut params: serde_json::Value, decode: Decode, purpose: Call, profile: Option<String>) -> bool {
        let Some(handle) = &self.gateway else { return false };
        if method != "profiles.list" {
            if let Some(profile) = profile {
                params["profile"] = json!(profile);
            }
        }
        match handle.call(method, params, decode) {
            Some(id) => {
                self.calls.insert(id, purpose);
                true
            }
            None => false,
        }
    }

    fn read_page(&mut self, session: &str, cursor: Option<&str>, purpose: Call) -> bool {
        let mut params = json!({"session_id": session, "order": "latest", "limit": transcript::PAGE_ROWS});
        if let Some(cursor) = cursor {
            params["cursor"] = json!(cursor);
        }
        self.call("session.transcript", params, Decode::Transcript, purpose)
    }

    fn read_list(&mut self) {
        // One list read at a time: asked for again while one is on its way, it is read once more.
        if self.calls.values().any(|c| matches!(c, Call::LiveSessions | Call::Sessions(_))) {
            self.list.stale = true;
            return;
        }
        self.list.stale = false;
        self.list.requested += 1;
        // What the conversations are doing is asked for only where the list is watched (see polling).
        if self.polling() {
            self.read_activities();
            self.refresh_cron();
        }
        self.list_error = None;
        // What a search found is as old as the list.
        self.find();
        // Running conversations are not among the saved ones until they end: both are read.
        self.call("session.list", json!({"scope": "live", "limit": LIST_LIMIT, "picker": true}), Decode::Sessions, Call::LiveSessions);
    }

    /// The running and the saved conversations as one list, the most recently active first.
    fn show_list(&mut self, running: Vec<SessionRow>, saved: Vec<SessionRow>, next: Option<String>) {
        let last = list::oldest(&saved).unwrap_or(f64::INFINITY);
        let mut rows = running;
        for mut row in saved {
            match rows.iter_mut().find(|r| r.id == row.id) {
                None => rows.push(row),
                // It ended between the two reads: the later news wins; level, the running
                // list's.
                Some(known) => {
                    if row.last_active > known.last_active {
                        std::mem::swap(known, &mut row);
                    }
                    // Either list may be the only one carrying the cron metadata.
                    if known.cron_job_id.trim().is_empty() {
                        known.cron_job_id = row.cron_job_id;
                    }
                    if row.source.trim().eq_ignore_ascii_case("cron") {
                        known.source = row.source;
                    }
                }
            }
        }
        // What was read further down stays until its page is read again.
        let below = self.sessions.iter().filter(|s| s.last_active <= last && !rows.iter().any(|r| r.id == s.id));
        let below: Vec<_> = below.filter(|s| !self.unsaved(s)).cloned().collect();
        match next {
            Some(next) if self.list.deep && !below.is_empty() => {
                let seen = rows.iter().map(|r| r.id.clone()).collect();
                rows.extend(below);
                self.recheck_list(next, last, seen);
            }
            next => (self.list.older, self.list.deep) = (next, false),
        }
        rows.sort_by(|a, b| b.last_active.total_cmp(&a.last_active));
        // A conversation just made is not listed until its first prompt: it stays on top while it
        // is open, or while what was typed in it is not sent.
        if self.list.fresh.as_ref().is_some_and(|fresh| rows.iter().any(|r| &r.id == fresh)) {
            self.list.fresh = None;
        }
        let unlisted: Vec<SessionRow> = self
            .sessions
            .iter()
            .filter(|s| !rows.iter().any(|r| r.id == s.id))
            .filter(|s| self.unsaved(s))
            .cloned()
            .collect();
        rows.splice(0..0, unlisted);
        self.sessions = rows;
        self.settle_reveal();
        self.check_unread();
        self.drop_actions_of_the_gone();
        if let Some(thread) = &mut self.thread {
            if let Some(row) = self.sessions.iter().find(|s| s.id == thread.session_id && !s.title.is_empty()) {
                thread.title = row.title.clone();
            }
        }
    }

    /// One the Gateway does not list yet, but that is open or has something typed in it.
    fn unsaved(&self, row: &SessionRow) -> bool {
        let open = self.list.fresh.as_deref() == Some(&row.id) && self.selected.as_deref() == Some(&row.id);
        open || (row.messages == 0 && self.chat.has_draft(&row.id))
    }

    /// The conversation the reader has in front of them.
    fn on_screen(&self) -> Option<&str> {
        let shown = self.focused && self.phase == Phase::Online && (!self.narrow() || self.thread_in_front());
        self.selected.as_deref().filter(|_| shown)
    }

    /// Keeps the read marks in step with what is on screen.
    fn note_viewed(&mut self) {
        // Read once its newest rows are in: a conversation shown from the cache, or not yet loaded,
        // has not been seen as it is now.
        let settled = self.applied_read >= self.reads;
        let now = self
            .on_screen()
            .filter(|id| settled && self.thread.as_ref().is_some_and(|t| t.loaded && t.session_id == *id))
            .map(str::to_string);
        let (live, chat) = (self.chat.live.as_ref(), &self.chat);
        let rows = self.tracked_rows();
        let sessions = &rows;
        let next = self.list.requested + 1;
        // One left while its turn runs still has its reply to come.
        let running = |id: &str| {
            live.filter(|l| l.session_id == id).or_else(|| chat.parked(id)).is_some_and(|l| l.running)
                || sessions.iter().any(|s| s.id == id && s.running)
        };
        let left = self.marks.viewing(now.as_deref(), sessions, running, next);
        self.marks.keep();
        if left {
            // What the one left held was on screen, and no more than this read says.
            self.read_list();
        }
    }

    /// A button for an image a reply names; dead while it is being read.
    fn image_button(&self, path: &str) -> Element<'_, Msg> {
        let name = transcript::file_name(path);
        if self.fetching.contains(path) {
            return self.command(format!("画像を読み込み中… {name}"), None, false);
        }
        self.command(format!("画像を開く: {name}"), Some(Msg::OpenImage(path.to_string())), false)
    }

    /// Reads an image from the Gateway, as the account shown.
    fn open_image(&mut self, path: String) -> Task<Msg> {
        let Some((endpoint, auth)) = self.media_source() else {
            self.chat.notice = Some("Gateway に接続していません".into());
            return Task::none();
        };
        if !self.fetching.insert(path.clone()) {
            return Task::none();
        }
        let (asked, epoch) = (path.clone(), self.image_epoch);
        let fetch = async move { net::media(&endpoint, &auth, &asked).await };
        Task::perform(fetch, move |result| Msg::Image { path: path.clone(), result, epoch })
    }

    /// Where and as whom to read from the Gateway over HTTP.
    fn media_source(&self) -> Option<(Endpoint, Auth)> {
        let Some((endpoint, user)) = &self.account else {
            let endpoint = self.connection.as_ref()?.endpoint.clone();
            let token = std::fs::read_to_string(self.opts.token_file.as_ref()?).ok()?;
            return Some((endpoint, Auth::Token(token.trim().to_string())));
        };
        // What receives notifications may have renewed the cookies meanwhile.
        let kept = self.opts.vault.as_ref().and_then(|v| v.load()).and_then(|data| SavedLogin::from_bytes(&data));
        let mine = |l: &SavedLogin| l.origin == endpoint.origin() && l.user == *user && !l.cookies.is_empty();
        let login = kept.filter(mine).or_else(|| self.login.clone().filter(mine))?;
        Some((endpoint.clone(), Auth::Session(login.cookies)))
    }

    /// Records what the list says is new, and asks whether the unread ones ended in failure.
    fn check_unread(&mut self) {
        let mut apart = self.history_only_rows();
        apart.extend(self.chats_only_rows());
        self.marks.listed_with(&self.sessions, &apart, self.list.requested, self.list.older.is_some());
        self.check_more();
    }

    /// Looks into as many more of the unread conversations as may be asked about at once.
    fn check_more(&mut self) {
        let asked = self.calls.values().filter(|c| matches!(c, Call::Check { .. })).count();
        let rows = self.tracked_rows();
        for (session, count) in self.marks.to_check(&rows, CHECKS.saturating_sub(asked)) {
            let call = Call::Check { session: session.clone(), count, again: false };
            self.call("session.events.since", json!({"session_id": session}), Decode::Value, call);
        }
    }

    fn on_checked(&mut self, session: String, count: u64, again: bool, reply: Reply) {
        // Superseded by a check of a newer count: what it found is not about what is listed now.
        if !self.marks.latest_check(&session, count) {
            return;
        }
        let Reply::Value(result) = reply else {
            self.marks.uncheck(&session);
            return;
        };
        let epoch = result.get("replay_epoch").and_then(serde_json::Value::as_str).filter(|e| !e.is_empty());
        let missing = result.get("snapshot_required").and_then(serde_json::Value::as_bool).unwrap_or(false);
        match epoch {
            // Nothing of the server's replay was seen yet: all of it is asked for.
            Some(epoch) if missing && !again => {
                let params = json!({"session_id": session, "replay_epoch": epoch, "last_sequence": 0});
                let call = Call::Check { session, count, again: true };
                self.call("session.events.since", params, Decode::Value, call);
            }
            _ => {
                if hermes_core::watch::ended_in_failure(&result) {
                    self.marks.failed(&session, count);
                    self.marks.keep();
                }
                self.check_more();
            }
        }
    }

    /// Reads the newest page of `session` for the current selection.
    fn read_latest(&mut self, session: &str, fetch: Fetch) -> bool {
        self.reads += 1;
        let call = Call::Latest {
            session: session.to_string(),
            visit: self.open_seq,
            skips: transcript::TOOL_ONLY_SKIPS,
            carry: Work::default(),
            fetch,
            settles: self.chat.ended_turn(),
            read: self.reads,
        };
        self.read_page(session, None, call)
    }

    pub fn update(&mut self, msg: Msg) -> Task<Msg> {
        let signing_in = self.signing_in();
        let selected = self.selected.clone();
        let reads = matches!(msg, Msg::Describe | Msg::Described(_));
        let mut task = self.apply(msg);
        // The form came up, or came back: typing goes to it.
        if !signing_in && self.signing_in() {
            task = Task::batch([task, self.focus_sign_in()]);
        }
        // Another conversation came up: typing goes to it.
        if self.selected != selected {
            task = Task::batch([task, self.focus_composer()]);
        }
        self.note_viewed();
        self.report_viewing();
        self.report_bars();
        let previews = self.preload_previews();
        if !self.reading || self.reading_due || reads {
            return Task::batch([task, previews]);
        }
        self.reading_due = true;
        // Read a moment later, once the screen shows the change, and once for what comes together.
        let later = Task::perform(async { tokio::time::sleep(READ_AFTER).await }, |()| Msg::Describe);
        Task::batch([task, previews, later])
    }

    fn apply(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::Resized(size) => {
                let was_narrow = self.narrow();
                self.width = size.width;
                self.height = size.height;
                self.watch_insets();
                return Task::batch([self.restore(self.reappearing(was_narrow)), self.reveal_field(), self.ask_place(None)]);
            }
            Msg::Sidebar(x) => self.settings.sidebar = (x - self.insets.left).clamp(SIDEBAR_MIN, SIDEBAR_MAX),
            Msg::SidebarDone => self.settings.keep(),
            Msg::SidebarReset => {
                self.settings.sidebar = SIDEBAR_WIDTH;
                self.settings.keep();
            }
            Msg::Moved(at) => return self.ask_place(Some(at)),
            Msg::Placed(place) => self.placed(place),
            Msg::CloseRequested(id) => {
                self.settings.keep();
                return window::close(id);
            }
            Msg::Shortcut(shortcut) => return self.on_shortcut(shortcut),
            Msg::Escape => return self.escape(),
            Msg::Paste => {
                let scope = self.image_scope();
                return iced::clipboard::read().map(move |text| Msg::ImageOp(images::ImageMsg::Pasted(scope.clone(), text)));
            }
            Msg::Announced(session) => return self.open_announced(session),
            Msg::Tab(back) => return if back { operation::focus_previous() } else { operation::focus_next() },
            Msg::Step(by) => return self.on_control(controls::ControlMsg::Step(by)),
            Msg::Rescaled(id) => return window::size(id).map(Msg::Resized),
            Msg::Back => return self.back(),
            Msg::Touch(event) => {
                if matches!(event, touch::Event::FingerPressed { .. }) {
                    self.watch_insets();
                }
                match self.on_touch(event) {
                    Touched::Nothing => {}
                    // Desktop touch screens keep what they did: no long press.
                    Touched::Started(seq) if self.opts.touch => {
                        // Made when polled: the timer needs the runtime, which tests do not have.
                        let timer = async { tokio::time::sleep(LONG_PRESS).await };
                        return Task::perform(timer, move |()| Msg::LongPress(seq));
                    }
                    Touched::Started(_) => {}
                    Touched::Released(tap) => {
                        // A field tapped while the keyboard is up already brings no new insets.
                        let reveal = self.reveal_field();
                        let tap = tap.map_or_else(Task::none, |msg| self.update(*msg));
                        return Task::batch([tap, reveal]);
                    }
                }
            }
            Msg::FlingFrame(now) => return self.fling_frame(now),
            Msg::ListScrolled(view) => {
                // A new size (the window turning, before the narrow layout hides the list, or a
                // new list) can only clamp the offset: where the reader left it stays the place
                // to return to.
                let sizes = (view.bounds, view.content);
                if self.list_sizes.is_none_or(|known| known == sizes) {
                    self.list_offset = view.offset;
                }
                self.list.scroll_y = view.offset;
                self.list_sizes = Some(sizes);
                // Near the end, what comes after is read before it is reached.
                let left = view.content.height - view.bounds.height - view.offset;
                if view.offset > 0.0 && left < 200.0 {
                    return self.list_near_end();
                }
            }
            Msg::Insets(now) => {
                let was_narrow = self.narrow();
                let before = self.insets;
                self.read_insets();
                if self.insets_until.is_some_and(|until| now >= until) {
                    self.insets_until = None;
                }
                let reveal = if self.insets == before { Task::none() } else { self.reveal_field() };
                return Task::batch([self.restore(self.reappearing(was_narrow)), reveal]);
            }
            // A control's release comes before the finger's own last moves and release: the
            // control's message is handled with the widgets' events, the finger's come later from
            // the subscription. So whether it was a tap is known only at that release. Touch
            // controls are used on Android only, where winit 0.30 reports a mouse button as a
            // touch pointer going down and up, so a mouse click ends in that release too.
            Msg::Tap(msg) => self.pending_tap = Some(msg),
            // Likewise, a control's press comes before the finger's own: kept for the touch that
            // press starts.
            Msg::Hold(msg) => self.pending_hold = Some(msg),
            Msg::PromptTouched => self.pending_scroller = Some(Scroller::Prompt),
            Msg::PickerTouched => self.pending_scroller = Some(Scroller::Picker),
            Msg::OffersTouched => self.pending_scroller = Some(Scroller::Offers),
            Msg::LongPress(seq) => return self.long_press(seq),
            Msg::CopyEntry(key) => {
                let entry = self.thread.as_ref().and_then(|t| t.entries.iter().find(|e| e.key == key));
                if let Some(text) = entry.filter(|e| !e.text.is_empty()).map(|e| e.text.clone()) {
                    return self.update(Msg::CopyText(text));
                }
            }
            Msg::Message(op, key) => return self.on_message(op, key),
            Msg::UrlChanged(v) => self.url_input = v,
            Msg::UserChanged(v) => self.user_input = v,
            Msg::PasswordChanged(v) => self.password_input = v,
            Msg::SignIn => {
                let endpoint = match Endpoint::parse(&self.url_input) {
                    Ok(e) => e,
                    Err(reason) => {
                        self.phase = Phase::SignIn(Some(reason));
                        return Task::none();
                    }
                };
                let password = std::mem::take(&mut self.password_input);
                let user = self.user_input.trim().to_string();
                if user.is_empty() || password.is_empty() {
                    self.phase = Phase::SignIn(Some("ユーザー名とパスワードを入力してください".into()));
                    return Task::none();
                }
                self.connect_account(endpoint, user.clone(), Auth::Password { user, password });
            }
            Msg::Reconnect => return self.reconnect(),
            Msg::AutoReconnect(generation) => {
                // A timer of an earlier connection says nothing about the one waiting now.
                if self.retry_pending == Some(generation) {
                    self.retry_pending = None;
                }
                if generation == self.generation && matches!(self.phase, Phase::Offline(_)) {
                    return self.reconnect();
                }
            }
            Msg::Clip(msg) => self.clip_update(msg),
            Msg::OpenImage(path) => return self.open_image(path),
            Msg::Picked(picked) => return self.on_picked(picked),
            Msg::ImageOp(msg) => return self.on_image(msg),
            Msg::Control(msg) => return self.on_control(msg),
            Msg::Tasks(msg) => self.on_tasks(msg),
            Msg::Aside(msg) => self.on_aside(msg),
            Msg::Voice(msg) => return self.on_voice(msg),
            Msg::ToggleControls => {
                self.chat.controls_open = !self.chat.controls_open;
                if !self.chat.controls_open {
                    // A picker left open would float over the now-empty controls row.
                    self.close_picker();
                }
            }
            // One asked for by an account or profile since left is for nobody.
            Msg::Image { epoch, .. } if epoch != self.image_epoch => {}
            Msg::Image { path, result, .. } => {
                self.fetching.remove(&path);
                match result {
                    Ok(bytes) => {
                        if let Some(show) = self.opts.show_image {
                            show(bytes, transcript::file_name(&path).to_string());
                        }
                    }
                    Err(reason) => self.chat.notice = Some(reason),
                }
            }
            Msg::Reading(on) => {
                self.reading = on;
                self.reading_due = false;
                self.read.clear();
            }
            Msg::Describe => {
                self.reading_due = false;
                return access::read().map(Msg::Described);
            }
            Msg::Described(mut nodes) => {
                // Told in the window's own pixels, which larger text is not measured in.
                let scale = self.scale();
                for side in nodes.iter_mut().flat_map(|node| &mut node.bounds) {
                    *side *= scale;
                }
                if let Some(tell) = self.opts.reader.filter(|_| self.reading && nodes != self.read) {
                    tell(&nodes);
                    self.read = nodes;
                }
            }
            Msg::Compose(action) => {
                self.composer_edited(&action);
                self.chat.composer.perform(action);
                self.complete();
            }
            Msg::Composing(preedit) => {
                self.chat.composing = !preedit.is_empty();
                self.commands.composing(preedit);
                self.complete();
            }
            Msg::Command(msg) => return self.command_update(msg),
            Msg::List(msg) => return self.list_update(msg),
            Msg::CronRuns { epoch, .. } if epoch != self.image_epoch => {}
            Msg::CronRuns { job, result, sent, .. } => self.on_cron_runs_sent(job, result, sent),
            Msg::StoredChats { epoch, generation, .. } if epoch != self.image_epoch || generation != self.generation => {}
            Msg::StoredChats { offset, result, sent, .. } => return self.on_stored_chats(offset, result, sent),
            Msg::Notify(msg) => self.notice_update(msg),
            Msg::Settings(msg) => return self.settings_update(msg),
            Msg::Update(msg) => return self.update_msg(msg),
            Msg::SystemTheme(mode) => self.system_theme(mode),
            // Read off the interface's thread: asking the desktop may take a moment.
            Msg::Night => return self.ask_night(),
            Msg::NightRead(dark) => self.system_theme(if dark { iced::theme::Mode::Dark } else { iced::theme::Mode::Light }),
            Msg::OpenConversation(session) => return self.open_conversation(session),
            Msg::Shared(said) => return self.receive_shared(said),
            Msg::DropShared => self.shared = None,
            Msg::Focused(focused) => {
                // Back in front: catch up on what happened meanwhile.
                let back = focused && !self.focused;
                self.focused = focused;
                if !focused {
                    self.settings.keep();
                }
                if back && self.phase == Phase::Online {
                    self.list_changed();
                }
                // Back from the system's permission question or settings.
                let mut asked = Task::none();
                if focused {
                    asked = self.ask_night();
                    self.refresh_notices();
                    let signed_in = self.phase == Phase::Online && self.account.is_some();
                    if let Some(notices) = self.opts.notices.as_ref().filter(|_| signed_in && back) {
                        notices.signed_in();
                    }
                }
                return asked;
            }
            Msg::Submit => self.submit_primary(),
            Msg::Queue => {
                if !self.run_typed_command() {
                    self.submit(true);
                }
            }
            Msg::Stop => self.stop_turn(),
            Msg::Respond { prompt, value } => self.respond(&prompt, value, None),
            Msg::Pick(prompt, choice) => self.toggle_pick(&prompt, choice),
            Msg::Answer(prompt) => self.answer(&prompt),
            Msg::SendPicked => self.send_picked(),
            Msg::NewChat => return self.new_chat(),
            Msg::StreamMeasured(size) => return self.stream_measured(size.height),
            Msg::SignOut => return self.sign_out(),
            Msg::SignedOut(result) => {
                if let (Err(reason), Phase::SignIn(None)) = (result, &self.phase) {
                    self.phase = Phase::SignIn(Some(reason));
                }
            }
            Msg::ForgetLogin => {
                let removed = self.opts.vault.as_ref().map_or(Ok(()), |v| v.clear());
                self.save_error = removed.err();
                if self.save_error.is_some() {
                    return Task::none();
                }
                self.login = None;
                self.account = None;
                self.url_input.clear();
                self.user_input.clear();
                self.password_input.clear();
                self.phase = Phase::SignIn(None);
            }
            // An event still on its way from a connection replaced since is not this one's.
            Msg::Gateway(generation, event) => {
                if generation == self.generation && self.connection.is_some() {
                    return self.on_gateway(event);
                }
            }
            Msg::Select(id) => {
                self.close_menu();
                return self.select(id);
            }
            Msg::ReloadList => self.read_list(),
            Msg::LoadOlder => self.load_older(transcript::MANUAL_TOOL_SKIPS),
            Msg::Scrolled(viewport) => {
                // Anchored to the bottom, the scrollable's own offset counts from the bottom edge.
                self.scrolled(ViewWindow {
                    from_bottom: viewport.absolute_offset().y,
                    from_top: viewport.absolute_offset_reversed().y,
                    height: viewport.bounds().height,
                    width: viewport.bounds().width,
                });
            }
            Msg::Selecting(true) => self.hold_rows(),
            Msg::Selecting(false) => self.held_rows = None,
            Msg::Measured(key, size) => {
                if let Some(thread) = &mut self.thread {
                    let old = thread.heights.insert(key, size.height);
                    if old.is_some_and(|h| (h - size.height).abs() < 0.5) {
                        return Task::none();
                    }
                }
            }
            Msg::ToggleWork(key) => {
                if !self.expanded.remove(&key) {
                    self.expanded.insert(key);
                }
            }
            Msg::Frame => return self.on_frame(),
            Msg::CopyText(text) => match self.opts.copy {
                Some(copy) => copy(text),
                None => return iced::clipboard::write(text),
            },
            Msg::JumpToLatest => {
                self.fling = None;
                self.window.from_bottom = 0.0;
                return operation::snap_to(scroller_id(), scrollable::RelativeOffset::START);
            }
            Msg::OpenLink(url) => {
                if let Some(open) = self.opts.open.filter(|_| is_web_link(&url)) {
                    open(url);
                }
            }
            Msg::BenchNext => return self.bench_next(),
            Msg::BenchTimeout(seq) => {
                if self.bench.as_ref().is_some_and(|b| b.seq == seq && b.pending) {
                    return self.bench_fail();
                }
            }
        }
        Task::none()
    }

    fn on_gateway(&mut self, event: Event) -> Task<Msg> {
        match event {
            Event::Connected { handle, cookies } => {
                self.recorder.note(&format!(
                    "connected socket_ms={:.1}",
                    self.started.elapsed().as_secs_f64() * 1000.0
                ));
                if let (Some(cookies), Some((endpoint, user))) = (cookies, &self.account) {
                    let login = SavedLogin { origin: endpoint.origin(), user: user.clone(), cookies };
                    self.keep_login(login);
                }
                self.typed_password = false;
                self.retries = 0;
                self.gateway = Some(handle);
                self.phase = Phase::Online;
                self.read_profiles();
                self.read_list();
                if let Some(notices) = self.opts.notices.as_ref().filter(|_| self.account.is_some()) {
                    notices.signed_in();
                }
                // The conversation a tapped notification asked for. One that was chosen already is
                // only brought to the front, and refreshed below like any after a drop.
                let mut shown = Task::none();
                if let Some(id) = self.pending_open.take() {
                    let chosen = self.selected.as_deref() == Some(&id);
                    shown = self.open_conversation(id);
                    if !chosen {
                        return shown;
                    }
                }
                if let Some(id) = self.selected.clone() {
                    // Back after a drop: read the newest page again. A conversation whose first read
                    // never arrived is opened afresh, so the error left from the drop goes.
                    let loaded = self.thread.as_ref().is_some_and(|t| t.loaded);
                    if !loaded {
                        self.opening = true;
                        self.open_error = None;
                    }
                    self.read_latest(&id, if loaded { Fetch::Refresh } else { Fetch::Open });
                    self.attach(&id);
                }
                return shown;
            }
            // Some conversation was made, changed or removed, here or elsewhere.
            Event::Notify(event) if event.kind == "sessions.changed" => self.list_changed(),
            Event::Notify(event) => return self.on_notify(&event),
            Event::Disconnected { reason, sign_in } => {
                self.recorder.note(&format!("disconnected reason={reason}"));
                self.gateway = None;
                self.commands_disconnected();
                for call in self.calls.values() {
                    if let Call::Check { session, .. } = call {
                        self.marks.uncheck(session);
                    }
                }
                self.marks.disconnected();
                self.calls.clear();
                self.opening = false;
                self.older_pending = false;
                self.chat_disconnected();
                self.list.disconnected();
                if sign_in && self.account.is_some() {
                    // A refused password leaves the saved session of another sign-in alone.
                    if !self.typed_password {
                        self.end_session();
                    }
                    self.connection = None;
                    self.phase = Phase::SignIn(Some(reason));
                } else if self.typed_password {
                    self.connection = None;
                    self.phase = Phase::SignIn(Some(reason));
                } else {
                    self.phase = Phase::Offline(reason);
                    return Task::batch([self.bench_fail(), self.retry_later()]);
                }
                return self.bench_fail();
            }
            Event::Reply { id, reply, received, decoded } => {
                let Some(purpose) = self.calls.remove(&id) else { return Task::none() };
                return self.on_reply(purpose, reply, received, decoded);
            }
        }
        Task::none()
    }

    fn on_reply(&mut self, purpose: Call, reply: Reply, received: Instant, decoded: Instant) -> Task<Msg> {
        match (purpose, reply) {
            (Call::LiveSessions, Reply::Sessions(rows)) => {
                let params = json!({"scope": "stored", "limit": LIST_LIMIT, "picker": true});
                self.call("session.list", params, Decode::SessionPage, Call::Sessions(rows));
            }
            (Call::OlderSessions, reply) => self.on_older_list(reply),
            (Call::Recheck { read, cursor, above, seen }, reply) => self.on_rechecked(read, cursor, above, seen, reply),
            (Call::Find { query, cursor, read, until }, reply) => self.on_found(query, cursor, read, until, reply),
            (Call::FindOlder { query }, reply) => self.on_found_older(query, reply),
            (Call::Sessions(running), Reply::Sessions(rows)) => {
                return self.on_reply(Call::Sessions(running), Reply::SessionPage(rows, None), received, decoded);
            }
            (Call::Sessions(running), Reply::SessionPage(rows, next)) => {
                let first = self.sessions.is_empty();
                self.show_list(running, rows, next);
                if self.list.stale {
                    self.read_list();
                }
                if first && !self.startup_reported {
                    self.list_pending_draw = true;
                }
                let chats = if self.list.chats.requested != self.list.requested {
                    self.read_chats(0)
                } else {
                    Task::none()
                };
                if self.opts.bench.is_some() && self.bench.is_none() {
                    self.bench = Some(BenchRun { done: 0, next: 0, seq: 0, pending: false });
                    return Task::batch([chats, Task::perform(tokio::time::sleep(Duration::from_millis(500)), |_| Msg::BenchNext)]);
                }
                return chats;
            }
            (Call::LiveSessions | Call::Sessions(_), Reply::Failed(reason)) => {
                // Not asked again by itself: it would fail as fast as it was answered.
                self.list.stale = false;
                self.list_error = Some(say(&reason));
            }
            (Call::Activities, reply) => self.on_activities(reply),
            (Call::Jobs, reply) => return self.on_jobs(reply),
            (Call::Profiles, reply) => return self.on_profiles(reply),
            (Call::Leaving { profile }, reply) => self.on_left(profile, reply),
            (Call::Check { session, count, again }, reply) => self.on_checked(session, count, again, reply),
            (Call::Projects { session }, reply) => self.on_projects(&session, reply),
            (Call::ModelOptions { session }, reply) => return self.on_model_options(&session, reply),
            (Call::SetEffort { session, level }, reply) => self.on_effort_set(&session, &level, reply),
            (Call::ListFolders { session }, reply) => self.on_folders(&session, reply),
            (Call::SetCwd { session, path, name }, reply) => self.on_cwd_set(&session, path, name, reply),
            (Call::AttachImage { id, session, name, thumb, profile, account }, reply) => {
                let done = images::ImageAttach { id, session, name, thumb: Some(thumb), profile, account };
                return self.on_image_attached(done, reply);
            }
            (Call::AttachFile { id, session, name, profile, account }, reply) => {
                let done = images::ImageAttach { id, session, name, thumb: None, profile, account };
                return self.on_image_attached(done, reply);
            }
            (Call::Aside { session, id, typed }, reply) => self.on_aside_asked(&session, &id, &typed, reply),
            (Call::Tasks(asked), reply) => self.on_tasks_reply(asked, reply),
            (Call::DetachImage { session, path }, reply) => self.on_image_detached(&session, &path, reply),
            (Call::Mutate { session, change, again, profile }, reply) => return self.on_mutated(session, change, again, profile, reply),
            (Call::Command(asked), reply) => return self.on_command(asked, reply),
            (Call::Attach { session, visit }, reply) => return self.on_attached(session, visit, reply),
            (Call::Create { visit }, reply) => return self.on_created(visit, reply),
            (Call::Submit { session, text, files, queued, composed, locks }, reply) => {
                if locks && self.chat.sending.as_deref() == Some(session.as_str()) {
                    self.chat.sending = None;
                }
                return self.on_submitted(session, text, files, queued, composed, reply);
            }
            (Call::Steer { session, text }, reply) => self.on_steered(&session, &text, reply),
            (Call::Interrupt { session, turn }, reply) => self.on_interrupted(&session, turn, reply),
            (Call::Respond { session, prompt, typed }, reply) => self.on_responded(&session, &prompt, typed, reply),
            // Replies for a conversation left since, or for rows replaced since, change nothing: not
            // what is shown, not the loading state, not the timing.
            (Call::Latest { visit, .. }, _) if visit != self.open_seq => {}
            // Asked for before rows already shown: it holds less than they do. A read after a
            // reset dropped here is asked for again by the earlier-messages control.
            (Call::Latest { read, fetch, .. }, _) if read < self.applied_read => {
                if fetch == Fetch::Reset {
                    self.older_pending = false;
                }
            }
            (Call::Older { epoch, .. }, _) if epoch != self.thread_epoch => {}
            (Call::Latest { session, fetch, .. }, Reply::Transcript(page)) if page.session_id != session => {
                return self.open_failed(fetch, "別の会話の履歴が届きました".into());
            }
            (Call::Older { session, .. }, Reply::Transcript(page)) if page.session_id != session => self.older_pending = false,
            (Call::Latest { session, visit, skips, mut carry, fetch, settles, read }, Reply::Transcript(page)) => {
                if let Some(open) = self.timing.as_mut().filter(|_| fetch == Fetch::Open) {
                    open.pages += 1;
                    open.rows += page.rows;
                    open.frame_bytes += page.frame_bytes;
                }
                // A page of tool traces is not an empty conversation: read on, a bounded number of times.
                if page.entries.is_empty() && skips > 0 && page.next_cursor.is_some() {
                    carry.prepend(page.trailing.clone());
                    let cursor = page.next_cursor.clone();
                    let call = Call::Latest { session: session.clone(), visit, skips: skips - 1, carry, fetch, settles, read };
                    self.read_page(&session, cursor.as_deref(), call);
                    return Task::none();
                }
                self.applied_read = read;
                let Page { entries, trailing, next_cursor, markdown, .. } = *page;
                let mut entries = with_trailing(entries, trailing, carry);
                self.chat.restore_into(&mut entries);
                self.chat.forget_stored_work(&entries);
                // A reader scrolled up stays on the row being read while what is below changes.
                let held = (fetch == Fetch::Refresh && self.window.from_bottom > HOLD).then(|| self.below_height());
                // The stored rows carry the finished reply now.
                // Only for that turn: a later one may have ended since, with a reply not in this page.
                if settles.is_some() && settles == self.chat.ended_turn() && self.chat.holds_reply(&entries) {
                    self.chat.drop_finished_stream();
                }
                if fetch == Fetch::Refresh && self.thread.as_ref().is_some_and(|t| t.entries.last() == entries.last()) {
                    return self.hold_position(held);
                }
                if let Some(open) = self.timing.as_mut().filter(|_| fetch == Fetch::Open) {
                    open.received = Some(received);
                    open.decoded = Some(decoded);
                }
                let shown = self.show_latest(session, entries, markdown, next_cursor, fetch);
                return Task::batch([shown, self.hold_position(held)]);
            }
            (Call::Latest { fetch, .. }, Reply::Failed(reason)) => return self.open_failed(fetch, reason),
            (Call::Older { session, skips, mut carry, .. }, Reply::Transcript(page)) => {
                if page.reset {
                    // The rows under the cursor changed shape; start again from the newest page. Until
                    // that read lands, asking for earlier messages tries it again.
                    if let Some(t) = &mut self.thread {
                        t.cursor = None;
                        t.cursor_lost = true;
                    }
                    self.older_pending = self.read_latest(&session, Fetch::Reset);
                    return Task::none();
                }
                carry.prepend(page.trailing.clone());
                let earlier = carry;
                if page.entries.is_empty() && skips > 0 && page.next_cursor.is_some() {
                    let cursor = page.next_cursor.clone();
                    let call = Call::Older { session: session.clone(), epoch: self.thread_epoch, skips: skips - 1, carry: earlier };
                    self.read_page(&session, cursor.as_deref(), call);
                    return Task::none();
                }
                self.older_pending = false;
                self.prepend(*page, earlier);
            }
            (Call::Older { .. }, Reply::Failed(_)) => self.older_pending = false,
            _ => {}
        }
        Task::none()
    }

    /// A newest-page read failed. Only a first read shows it: rows already shown stay as they are.
    /// A failed reset leaves the cursor lost, so the earlier-messages control tries it again.
    fn open_failed(&mut self, fetch: Fetch, reason: String) -> Task<Msg> {
        if fetch == Fetch::Reset {
            self.older_pending = false;
        }
        if fetch != Fetch::Open {
            return Task::none();
        }
        self.opening = false;
        self.open_error = Some(say(&reason));
        self.bench_fail()
    }

    fn select(&mut self, id: String) -> Task<Msg> {
        self.reveal_in_list(&id);
        let returning = self.narrow() && self.pane == Pane::List;
        self.pane = Pane::Thread;
        // Shown, or on its way: nothing to do. A first read that failed is tried again.
        let settled = self.thread.as_ref().is_some_and(|t| t.loaded) || self.opening;
        if self.selected.as_deref() == Some(&id) && self.thread.is_some() && settled {
            // The rows are there but the subscription failed or timed out: it is asked for
            // again, with the rows and the draft as they are.
            let attaching = self.calls.values().any(|c| matches!(c, Call::Attach { visit, .. } if *visit == self.open_seq));
            if self.chat.live.is_none() && !attaching && self.gateway.is_some() {
                self.chat.notice = None;
                self.attach(&id);
            }
            self.place_shared();
            // Back in front of a narrow window, its scroller is a new one: put it where it was.
            return self.restore(returning.then_some(Scroller::Thread));
        }
        self.leave_conversation();
        if let Some(previous) = self.thread.take() {
            self.history.put(previous);
        }
        self.expanded.clear();
        self.open_error = None;
        self.older_pending = false;
        // A draw being timed belongs to the conversation being left.
        self.awaiting_draw = false;
        self.selected = Some(id.clone());
        self.open_seq += 1;
        self.thread_epoch += 1;
        let title = self.listed_row(&id).map(|s| s.title.clone()).unwrap_or_default();
        let snap = operation::snap_to(scroller_id(), scrollable::RelativeOffset::START);
        self.window.from_bottom = 0.0;
        self.window.from_top = f32::MAX;
        if let Some(mut cached) = self.history.take(&id) {
            cached.title = title;
            let mut open = Open::new(&id, true);
            open.applied = Some(Instant::now());
            self.timing = Some(open);
            self.thread = Some(cached);
            self.opening = false;
            self.prepare_markdown();
            self.awaiting_draw = true;
            // Shown from memory; check the newest page in the background.
            self.read_latest(&id, Fetch::Refresh);
        } else {
            self.timing = Some(Open::new(&id, false));
            self.thread = Some(Thread { session_id: id.clone(), title, ..Thread::default() });
            self.opening = true;
            if !self.read_latest(&id, Fetch::Open) {
                self.opening = false;
                self.open_error = Some("Gateway に接続していません".into());
            }
        }
        self.enter_conversation(&id);
        self.place_shared();
        let mut tasks = vec![snap];
        if let Some(bench) = &mut self.bench {
            bench.seq += 1;
            bench.pending = true;
            let seq = bench.seq;
            tasks.push(Task::perform(tokio::time::sleep(OPEN_TIMEOUT), move |_| Msg::BenchTimeout(seq)));
            if self.open_error.is_some() {
                tasks.push(self.bench_fail());
            }
        }
        Task::batch(tasks)
    }

    fn add_markdown(&mut self, session: &str, page_markdown: Vec<(i64, Vec<markdown::Item>)>, entries: &[Entry]) {
        for (key, items) in page_markdown {
            let size = entries.iter().find(|e| e.key == key).map_or(0, |e| e.text.len());
            self.md.insert(session, key, items, size);
        }
    }

    /// Applies a newest page. A refresh that continues the rows shown keeps the older pages already
    /// read and their cursor; anything else replaces the rows.
    fn show_latest(
        &mut self,
        session: String,
        mut entries: Vec<Entry>,
        page_markdown: Vec<(i64, Vec<markdown::Item>)>,
        cursor: Option<String>,
        fetch: Fetch,
    ) -> Task<Msg> {
        self.add_markdown(&session, page_markdown, &entries);
        let mut merged = false;
        if fetch == Fetch::Refresh {
            if let Some(thread) = &mut self.thread {
                if let Some((i, j)) = overlap(&thread.entries, &entries) {
                    thread.entries.truncate(i);
                    thread.entries.extend(entries.drain(j..));
                    merged = true;
                }
            }
        }
        if !merged {
            let (title, heights) = self.thread.take().map(|t| (t.title, t.heights)).unwrap_or_default();
            self.thread = Some(Thread { session_id: session, title, entries, cursor, heights, loaded: true, cursor_lost: false });
            self.thread_epoch += 1;
            self.older_pending = false;
        }
        self.opening = false;
        self.open_error = None;
        self.prepare_markdown();
        if let Some(open) = self.timing.as_mut().filter(|_| fetch == Fetch::Open) {
            if open.applied.is_none() {
                open.applied = Some(Instant::now());
                self.awaiting_draw = true;
            }
        }
        self.fill_screen();
        let reading_above = fetch == Fetch::Refresh && self.window.from_bottom > HOLD;
        if merged || reading_above { Task::none() } else { operation::snap_to(scroller_id(), scrollable::RelativeOffset::START) }
    }

    /// The height of the rows and of what is below them, measured or estimated.
    fn below_height(&self) -> f32 {
        let width = self.window.width;
        let rows = self.thread.as_ref().map_or(0.0, |t| {
            t.entries.iter().map(|e| t.heights.get(&e.key).copied().unwrap_or_else(|| estimate(e, width))).sum()
        });
        rows + self.tail_height()
    }

    /// The list is anchored to its bottom: moved by as much as what is below `held` grew or shrank,
    /// the row being read stays where it is.
    fn hold_position(&mut self, held: Option<f32>) -> Task<Msg> {
        let Some(before) = held else { return Task::none() };
        let moved = self.below_height() - before;
        if moved.abs() < 0.5 {
            return Task::none();
        }
        operation::scroll_by(scroller_id(), scrollable::AbsoluteOffset { x: 0.0, y: moved })
    }

    /// A newest page that is mostly tool output can leave the screen half empty, and an unscrolled list
    /// never reports reaching its top: read older pages until the rows are taller than the screen.
    /// Unasked reads skip few tool-only pages, and stop at a batch with nothing to read (see
    /// [`Self::prepend`]), so a long chain of tool calls is read only when the reader asks.
    fn fill_screen(&mut self) {
        let Some(thread) = &self.thread else { return };
        let width = self.window.width;
        let total: f32 = thread
            .entries
            .iter()
            .map(|e| thread.heights.get(&e.key).copied().unwrap_or_else(|| estimate(e, width)))
            .sum();
        if total < self.window.height * 1.5 {
            self.load_older(transcript::TOOL_ONLY_SKIPS);
        }
    }

    fn prepend(&mut self, page: Page, earlier: Work) {
        let Some(session) = self.selected.clone() else { return };
        // Only tool calls (folded into one row whose height does not grow): more of the same would
        // not fill the screen either.
        let readable = !page.entries.is_empty();
        let mut entries = page.entries;
        self.add_markdown(&session, page.markdown, &entries);
        let Some(thread) = &mut self.thread else { return };
        if !earlier.is_empty() {
            // The calls that ended this page belong to the first reply shown, as within a page: past
            // notices and errors, but never past a user turn.
            let reply = thread
                .entries
                .iter_mut()
                .take_while(|e| e.role != Role::User)
                .find(|e| e.role == Role::Assistant);
            match reply {
                Some(reply) => reply.work.get_or_insert_with(Work::default).prepend(earlier),
                None => entries.push(Entry { key: i64::MIN / 2 - thread.entries.len() as i64, role: Role::Assistant, text: String::new(), work: Some(earlier), at: 0.0 }),
            }
        }
        entries.append(&mut thread.entries);
        thread.entries = entries;
        thread.cursor = page.next_cursor;
        self.chat.restore_into(&mut thread.entries);
        self.prepare_markdown();
        if readable {
            self.fill_screen();
        }
    }

    /// Reads the page before the rows shown, passing over up to `skips` pages of tool calls alone.
    fn load_older(&mut self, skips: u32) {
        if self.older_pending || self.opening {
            return;
        }
        let Some(thread) = &self.thread else { return };
        if thread.cursor_lost {
            let session = thread.session_id.clone();
            self.older_pending = self.read_latest(&session, Fetch::Reset);
            return;
        }
        let Some(cursor) = thread.cursor.clone() else { return };
        let session = thread.session_id.clone();
        let call = Call::Older { session: session.clone(), epoch: self.thread_epoch, skips, carry: Work::default() };
        if self.read_page(&session, Some(&cursor), call) {
            self.older_pending = true;
        }
    }

    fn on_frame(&mut self) -> Task<Msg> {
        let now = Instant::now();
        if self.list_pending_draw {
            self.list_pending_draw = false;
            self.startup_reported = true;
            self.recorder.note(&format!(
                "startup list_drawn_ms={:.1} sessions={}",
                now.duration_since(self.started).as_secs_f64() * 1000.0,
                self.sessions.len()
            ));
        }
        if !self.awaiting_draw {
            return Task::none();
        }
        self.awaiting_draw = false;
        let Some(open) = self.timing.take() else { return Task::none() };
        let record = Record::finish(&open, Some(now));
        self.last_record = Some(record.clone());
        self.recorder.push(record);
        if self.bench.as_ref().is_some_and(|b| b.pending) {
            return self.bench_advance();
        }
        Task::none()
    }

    /// Ends the benchmark open in progress as a failure, once, on whichever comes first: an error,
    /// a dropped connection or the watchdog.
    fn bench_fail(&mut self) -> Task<Msg> {
        if !self.bench.as_ref().is_some_and(|b| b.pending) {
            return Task::none();
        }
        if let Some(open) = self.timing.take() {
            self.recorder.push(Record::finish(&open, None));
        }
        self.awaiting_draw = false;
        self.bench_advance()
    }

    fn bench_advance(&mut self) -> Task<Msg> {
        let Some(bench) = &mut self.bench else { return Task::none() };
        bench.pending = false;
        bench.done += 1;
        bench.seq += 1;
        let interval = self.opts.bench.as_ref().map_or(Duration::from_millis(300), |b| b.interval);
        Task::perform(tokio::time::sleep(interval), |_| Msg::BenchNext)
    }

    fn bench_next(&mut self) -> Task<Msg> {
        let (Some(spec), Some(run)) = (self.opts.bench.clone(), self.bench.as_mut()) else { return Task::none() };
        if run.done >= spec.opens {
            let summary = self.recorder.summary();
            print!("{summary}");
            self.recorder.note(&format!(
                "cache history_threads={} history_bytes={} markdown_items={} markdown_bytes={}",
                self.history.len(),
                self.history.bytes(),
                self.md.len(),
                self.md.bytes()
            ));
            return iced::exit();
        }
        let pool: Vec<String> = if spec.sessions.is_empty() {
            self.sessions.iter().take(2).map(|s| s.id.clone()).collect()
        } else {
            spec.sessions.clone()
        };
        if pool.is_empty() {
            eprintln!("bench: no conversations to open");
            return iced::exit();
        }
        let id = pool[run.next % pool.len()].clone();
        run.next += 1;
        if !spec.cache {
            self.thread = None;
            self.history.clear();
            self.md.clear();
            self.selected = None;
        } else if self.selected.as_deref() == Some(id.as_str()) {
            // Opening the conversation already shown (one in the pool): leave it first, as switching
            // away and back would, so it is opened from memory and timed rather than skipped.
            if let Some(thread) = self.thread.take() {
                self.history.put(thread);
            }
            self.selected = None;
        }
        self.select(id)
    }

    /// What of the rows is in view: the streamed reply and the queued prompts are below them.
    fn rows_window(&self) -> ViewWindow {
        ViewWindow { from_bottom: (self.window.from_bottom - self.tail_height()).max(0.0), ..self.window }
    }

    /// Parses Markdown for the rows about to be built, so `view` only reads the cache.
    fn prepare_markdown(&mut self) {
        let Some(thread) = &self.thread else { return };
        let (first, end, _, _) = self.rows_shown(thread);
        let wanted: Vec<(i64, String)> = thread.entries[first..end]
            .iter()
            .filter(|e| e.is_markdown())
            .map(|e| (e.key, e.text.clone()))
            .collect();
        let session = thread.session_id.clone();
        for (key, source) in wanted {
            if !self.md.touch(&session, key) {
                let items = markdown::parse(&transcript::without_media(&source)).collect();
                self.md.insert(&session, key, items, source.len());
            }
        }
    }

    pub fn view(&self) -> Element<'_, Msg> {
        let main = match &self.phase {
            Phase::SignIn(error) => self.sign_in(error.as_deref()),
            // Three places in every layout, each pane always in its own. Containers are transparent
            // in iced's widget tree, so with one place the list's scroller would take over the
            // conversation's scroll position, and the other way round.
            _ if self.narrow() => {
                let hidden = || space::horizontal().width(0).into();
                let (list, thread) =
                    if self.thread_in_front() { (hidden(), self.thread_view()) } else { (self.sidebar(), hidden()) };
                row![list, hidden(), thread].height(Fill).into()
            }
            _ => {
                let edge = crate::pane::divider(Msg::Sidebar, Msg::SidebarDone, Msg::SidebarReset);
                row![self.sidebar(), edge, self.thread_view()].height(Fill).into()
            }
        };
        // Always wrapped, so that insets arriving later do not rebuild (and reset) what is inside.
        let Insets { top, right, bottom, left } = self.insets;
        let main = container(main).padding(Padding { top, right, bottom, left });
        iced::widget::stack![main, self.menu_view()].width(Fill).height(Fill).into()
    }

    /// Padding for something tapped: larger by touch, where a target is a finger wide.
    fn target(&self, desktop: [u16; 2], touch: [u16; 2]) -> Padding {
        let [v, h] = if self.opts.touch { touch } else { desktop };
        Padding::from([v, h])
    }

    /// A command button. By touch it is finger sized and, like [`Self::tappable`], acts only on a
    /// tap: a finger that lands beside it and slides onto it does not press it.
    fn action<'a>(&self, label: impl Into<Element<'a, Msg>>, msg: Msg, desktop: [u16; 2]) -> Element<'a, Msg> {
        if self.opts.touch {
            let filled = |theme: &iced::Theme| {
                let pair = theme.extended_palette().primary.base;
                container::Style {
                    background: Some(pair.color.into()),
                    text_color: Some(pair.text),
                    border: iced::border::rounded(2),
                    ..container::Style::default()
                }
            };
            let area = mouse_area(container(label).padding(self.target(desktop, [12, 20])).style(filled))
                .on_release(Msg::Tap(Box::new(msg)));
            access::pressable(area)
        } else {
            button(label).on_press(msg).padding(self.target(desktop, desktop)).into()
        }
    }

    /// A row or toggle the reader taps. On desktop a button; by touch an area that lets a drag
    /// that starts on it scroll the list it is in, and acts only on a tap.
    fn tappable<'a>(&self, content: impl Into<Element<'a, Msg>>, msg: Msg, selected: bool, width: Length, padding: Padding) -> Element<'a, Msg> {
        if self.opts.touch {
            let style = if selected { container::bordered_box } else { container::transparent };
            let area = mouse_area(container(content).padding(padding).width(width).style(style)).on_release(Msg::Tap(Box::new(msg)));
            access::pressable(area)
        } else {
            // The one chosen is set on the page's own colour, on which the fainter lines stay
            // readable.
            let chosen = |theme: &Theme, _| {
                let page = theme.extended_palette().background.base;
                button::Style {
                    background: Some(page.color.into()),
                    text_color: page.text,
                    border: iced::border::rounded(4),
                    ..button::Style::default()
                }
            };
            let button = button(content).width(width).padding(padding).on_press(msg);
            if selected { button.style(chosen).into() } else { button.style(button::text).into() }
        }
    }

    fn sign_in<'a>(&'a self, error: Option<&'a str>) -> Element<'a, Msg> {
        let mut form = column![
            text(if self.opts.touch { "Hermes Lite" } else { "Hermes Desktop Lite" }).size(24),
            text("Webapp のサーバー URL とアカウントでサインインします。パスワードは保存しません。").size(13).style(text::secondary),
            text_input("https://hermes.example.com", &self.url_input)
                .id(frame::field_id("url"))
                .on_input(Msg::UrlChanged)
                .on_submit(Msg::Tab(false))
                .padding(8),
            text_input("ユーザー名", &self.user_input).id(frame::field_id("user")).on_input(Msg::UserChanged).on_submit(Msg::Tab(false)).padding(8),
            text_input("パスワード", &self.password_input).id(frame::field_id("password")).on_input(Msg::PasswordChanged).on_submit(Msg::SignIn).secure(true).padding(8),
            self.action(text("サインイン"), Msg::SignIn, [8, 16]),
        ]
        .spacing(12)
        .max_width(420);
        if let Some(error) = error {
            form = form.push(text(error).style(text::danger));
        }
        if let Some(error) = &self.save_error {
            form = form.push(text(error.as_str()).size(13).style(text::danger));
        }
        if self.login.is_some() {
            let label = text("保存した接続先を削除").size(13);
            form = form.push(self.tappable(label, Msg::ForgetLogin, false, Length::Shrink, self.target([4, 8], [12, 8])));
        }
        if self.opts.touch {
            // Near the top: the on-screen keyboard covers the lower half. Where it leaves too
            // little room (a phone on its side), the form scrolls, to the field being typed in.
            let form = container(form).center_x(Fill).padding(Padding { top: 32.0, ..Padding::new(16.0) });
            scrollable(form).id(signin_id()).width(Fill).height(Fill).into()
        } else {
            container(form).center(Fill).into()
        }
    }

    fn thread_view(&self) -> Element<'_, Msg> {
        let Some(thread) = &self.thread else {
            return container(text("左の一覧から会話を選んでください").style(text::secondary)).center(Fill).into();
        };
        let name = if thread.title.is_empty() { chat::UNTITLED } else { thread.title.as_str() };
        let title = text(transcript::truncate(name, 160)).size(16);
        // A narrow window shows one pane: the way back to the list is on screen too.
        let header: Element<'_, Msg> = if self.narrow() {
            row![
                access::pressable(button(text("‹ 一覧").size(15)).style(button::text).padding(self.target([4, 8], [12, 12])).on_press(Msg::Back)),
                title,
            ]
            .spacing(4)
            .align_y(iced::Alignment::Center)
            .into()
        } else {
            title.into()
        };
        // Little is in view: the room goes to what is written, and to what is offered for it.
        let header = if self.short() {
            container(Column::new())
        } else {
            container(header).padding(if self.narrow() { [2, 4] } else { [10, 16] }).width(Fill)
        };
        column![
            centered(header.into()),
            self.thread_body(thread),
            centered(self.todo_card()),
            centered(self.prompt_view()),
            centered(self.composer_view()),
        ]
        .width(Fill)
        .into()
    }

    fn thread_body<'a>(&'a self, thread: &'a Thread) -> Element<'a, Msg> {
        if let Some(error) = &self.open_error {
            return container(text(error.as_str()).style(text::danger)).center(Fill).into();
        }
        if thread.entries.is_empty() && !self.has_tail() {
            // Only tool traces so far: what was said is further back, behind the cursor.
            let body: Element<'_, Msg> = if self.opening || self.older_pending {
                text("読み込み中…").style(text::secondary).into()
            } else if thread.has_older() {
                column![
                    text("最近の記録はツールの実行だけです").style(text::secondary),
                    access::pressable(
                        button(text("以前のメッセージを表示").size(13))
                            .style(button::text)
                            .padding(self.target([5, 10], [12, 16]))
                            .on_press(Msg::LoadOlder),
                    ),
                ]
                .spacing(8)
                .align_x(iced::Alignment::Center)
                .into()
            } else {
                let fresh = self.chat.live.is_some() && thread.entries.is_empty();
                let note = if fresh { "最初のメッセージを送ってください" } else { "表示できるメッセージがありません" };
                text(note).style(text::secondary).into()
            };
            return container(body).center(Fill).into();
        }
        let (first, end, above, below) = self.rows_shown(thread);
        // Every part in its own place, and the rows by their keys: what is selected in them stays
        // as rows come and go around them.
        let mut items = Column::new().width(Fill);
        if thread.has_older() {
            let label = text(if self.older_pending { "読み込み中…" } else { "以前のメッセージを表示" }).size(13);
            let control: Element<'_, Msg> = if self.older_pending {
                container(label).padding(self.target([5, 10], [12, 16])).into()
            } else {
                self.tappable(label, Msg::LoadOlder, false, Length::Shrink, self.target([5, 10], [12, 16]))
            };
            items = items.push(container(control).center_x(Fill).padding(6));
        } else {
            items = items.push(container(Column::new()));
        }
        let gap = |height: f32| container(space::vertical().height(height));
        items = items.push(gap(above));
        let mut rows = iced::widget::keyed::Column::new().width(Fill);
        for entry in &thread.entries[first..end] {
            let key = entry.key;
            rows = rows.push(
                key,
                sensor(self.entry_view(&thread.session_id, entry))
                    .key(key)
                    .on_show(move |size| Msg::Measured(key, size))
                    .on_resize(move |size| Msg::Measured(key, size)),
            );
        }
        items = items.push(rows).push(gap(below));
        if let Some(tail) = self.tail_view() {
            items = items.push(tail);
        }
        let rows = scrollable(self.selectable(centered(items.into()))).id(scroller_id()).anchor_bottom().on_scroll(Msg::Scrolled).height(Fill).width(Fill);
        self.with_latest_button(rows.into())
    }

    /// Where the mouse selects text; a finger scrolls.
    fn selectable<'a>(&self, content: Element<'a, Msg>) -> Element<'a, Msg> {
        if self.opts.touch { content } else { crate::select::area(content, Msg::Selecting) }
    }

    /// The rows to build: those in view, and those a selection was dragged over, which would lose
    /// what is selected in them.
    fn rows_shown(&self, thread: &Thread) -> (usize, usize, f32, f32) {
        let (first, end, above, below) = visible_range(thread, &self.rows_window());
        let Some((from, to)) = self.held_rows else { return (first, end, above, below) };
        let at = |key: i64| thread.entries.iter().position(|e| e.key == key);
        let (Some(from), Some(to)) = (at(from), at(to)) else { return (first, end, above, below) };
        let height = |of: std::ops::Range<usize>| -> f32 {
            thread.entries[of].iter().map(|e| thread.heights.get(&e.key).copied().unwrap_or_else(|| estimate(e, self.window.width))).sum()
        };
        let (from, to) = (from.min(first), (to + 1).max(end));
        (from, to, above - height(from..first), below - height(end..to))
    }

    fn scrolled(&mut self, window: ViewWindow) {
        self.window = window;
        if self.window.from_top < self.window.height * 0.5 {
            // Scrolled to the top: the reader asked for more.
            self.load_older(transcript::MANUAL_TOOL_SKIPS);
        }
        // Once the button is let go of, no more rows come to be in the selection.
        if self.held_rows.is_some() && crate::select::dragging() {
            self.hold_rows();
        }
        self.prepare_markdown();
    }

    /// The rows shown now are kept while something is selected.
    fn hold_rows(&mut self) {
        let Some(thread) = &self.thread else { return };
        let (first, end, _, _) = self.rows_shown(thread);
        self.held_rows = thread.entries.get(first).zip(thread.entries.get(end.saturating_sub(1))).map(|(a, b)| (a.key, b.key));
    }

    fn entry_view<'a>(&'a self, session: &str, entry: &'a Entry) -> Element<'a, Msg> {
        let body: Element<'a, Msg> = match entry.role {
            Role::User => container(
                container(self.plain_view(&entry.text, 15, text::default)).padding([8, 12]).style(container::rounded_box).max_width(620),
            )
            .align_right(Fill)
            .into(),
            Role::Assistant => {
                let mut parts = Column::new().spacing(6);
                if let Some(work) = &entry.work {
                    parts = parts.push(self.work_view(entry.key, work));
                }
                if !entry.text.is_empty() {
                    let content: Element<'a, Msg> = match self.md.get(session, entry.key) {
                        Some(items) => self.markdown_view(items),
                        None => self.plain_view(&entry.text, 15, text::default),
                    };
                    parts = parts.push(content);
                }
                for path in transcript::media(&entry.text) {
                    parts = parts.push(self.preview_view(path));
                }
                parts.into()
            }
            Role::Notice => self.plain_view(&entry.text, 13, text::secondary),
            Role::Error => self.plain_view(&entry.text, 14, text::danger),
        };
        let body: Element<'a, Msg> = match self.message_actions(entry) {
            Some(actions) => column![body, actions].spacing(2).into(),
            None => body,
        };
        let row = container(body).padding([8, 16]).width(Fill);
        if self.opts.touch && !entry.text.is_empty() {
            // A long press copies what was said: a finger does not select.
            crate::touch::on_hold(row, Msg::Hold(Box::new(Msg::CopyEntry(entry.key))))
        } else {
            row.into()
        }
    }
}

/// Finds how far the sign-in form scrolls for the focused field to be in view: see [`reveal`].
#[derive(Default)]
struct FocusedField {
    /// Where the form's scroller is on screen, and how far it is scrolled.
    viewport: Option<(iced::Rectangle, f32)>,
    field: Option<iced::Rectangle>,
}

impl iced::advanced::widget::Operation<f32> for FocusedField {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn iced::advanced::widget::Operation<f32>)) {
        operate(self);
    }

    fn scrollable(
        &mut self,
        id: Option<&iced::widget::Id>,
        bounds: iced::Rectangle,
        _content: iced::Rectangle,
        translation: iced::Vector,
        _state: &mut dyn iced::advanced::widget::operation::Scrollable,
    ) {
        if id == Some(&signin_id()) {
            self.viewport = Some((bounds, translation.y));
        }
    }

    fn focusable(
        &mut self,
        _id: Option<&iced::widget::Id>,
        bounds: iced::Rectangle,
        state: &mut dyn iced::advanced::widget::operation::Focusable,
    ) {
        if state.is_focused() {
            self.field = Some(bounds);
        }
    }

    fn finish(&self) -> iced::advanced::widget::operation::Outcome<f32> {
        use iced::advanced::widget::operation::Outcome;
        match (self.viewport, self.field) {
            (Some((viewport, offset)), Some(field)) => {
                let dy = reveal(viewport, offset, field);
                if dy == 0.0 { Outcome::None } else { Outcome::Some(dy) }
            }
            _ => Outcome::None,
        }
    }
}

/// Whether a link may be opened outside the app: a web or mail address with nothing odd in it.
fn is_web_link(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    ["https://", "http://", "mailto:"].iter().any(|scheme| lower.starts_with(scheme))
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// How far to scroll a view that is at `viewport` on screen and scrolled by `offset` for `field`
/// (laid out as if not scrolled) to be in it, [`REVEAL_MARGIN`] from its edges. Where the field
/// cannot fit, its top is kept in view.
fn reveal(viewport: iced::Rectangle, offset: f32, field: iced::Rectangle) -> f32 {
    let above = field.y - offset - (viewport.y + REVEAL_MARGIN);
    let below = field.y + field.height - offset - (viewport.y + viewport.height - REVEAL_MARGIN);
    if above < 0.0 {
        above
    } else if below > 0.0 {
        below.min(above)
    } else {
        0.0
    }
}

/// The newest page's rows, with tools that ran after the last reply (a turn with no answer yet) as a
/// row of their own at the end. `carry` is work from newer tool-only pages read past.
fn with_trailing(mut entries: Vec<Entry>, trailing: Work, mut carry: Work) -> Vec<Entry> {
    carry.prepend(trailing);
    let trailing = carry;
    if !trailing.is_empty() {
        // Always last, so one key serves; it is never a stored row's (see `transcript::synthetic`).
        entries.push(Entry { key: i64::MIN, role: Role::Assistant, text: String::new(), work: Some(trailing), at: 0.0 });
    }
    entries
}

/// Where a newest page continues the rows shown: `Some((i, j))` keeps `shown[..i]` and appends
/// `page[j..]`. The first stored row of the page found among the rows shown is the join; it is kept
/// as shown, since its earlier tool calls may have come with an older page that this one cut off.
/// What follows it comes from the page, which drops rows deleted since and the old trailing row.
/// `None` when the page shares no row with what is shown: too much is new to join.
fn overlap(shown: &[Entry], page: &[Entry]) -> Option<(usize, usize)> {
    let (j, join) = page.iter().enumerate().find(|(_, e)| !transcript::synthetic(e.key))?;
    let i = shown.iter().rposition(|e| e.key == join.key)?;
    Some((i + 1, j + 1))
}

/// Rough height before a row is measured: wrapped lines at the current width.
fn estimate(entry: &Entry, width: f32) -> f32 {
    let columns = ((width.min(COLUMN_WIDTH) - 64.0) / 8.0).max(16.0);
    let lines: f32 = entry
        .text
        .lines()
        .map(|line| {
            let cells: usize = line.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum();
            (cells as f32 / columns).ceil().max(1.0)
        })
        .sum();
    let work = if entry.work.is_some() { 30.0 } else { 0.0 };
    let actions = if message::has_actions(entry) { 30.0 } else { 0.0 };
    16.0 + work + actions + lines.max(1.0) * 22.0
}

/// Rows to build: `[first, end)`, plus the space above and below them.
fn visible_range(thread: &Thread, window: &ViewWindow) -> (usize, usize, f32, f32) {
    let n = thread.entries.len();
    let height = |i: usize| -> f32 {
        let e = &thread.entries[i];
        thread.heights.get(&e.key).copied().unwrap_or_else(|| estimate(e, window.width))
    };
    let screen = window.height.max(400.0);
    let low = (window.from_bottom - screen).max(0.0);
    let high = window.from_bottom + screen * 2.0;
    let mut i = n;
    let mut below = 0.0;
    while i > 0 && below + height(i - 1) <= low {
        below += height(i - 1);
        i -= 1;
    }
    let end = i;
    let mut covered = below;
    while i > 0 && covered < high {
        covered += height(i - 1);
        i -= 1;
    }
    let first = i;
    let above: f32 = (0..first).map(height).sum();
    (first, end, above, below)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(n: usize) -> Thread {
        let mut t = Thread::default();
        for k in 0..n {
            t.entries.push(Entry { key: k as i64, role: Role::User, text: "x".into(), work: None, at: 0.0 });
            t.heights.insert(k as i64, 100.0);
        }
        t
    }

    #[test]
    fn only_rows_near_the_screen_are_built() {
        let t = thread(300);
        let w = ViewWindow { from_bottom: 0.0, from_top: 29_000.0, height: 500.0, width: 800.0 };
        let (first, end, above, below) = visible_range(&t, &w);
        assert_eq!(end, 300);
        assert_eq!(below, 0.0);
        assert!(end - first <= 11, "{first}..{end}");
        assert_eq!(above, first as f32 * 100.0);
    }

    #[test]
    fn scrolled_up_rows_are_replaced_by_spacers_on_both_sides() {
        let t = thread(300);
        let w = ViewWindow { from_bottom: 10_000.0, from_top: 19_500.0, height: 500.0, width: 800.0 };
        let (first, end, above, below) = visible_range(&t, &w);
        assert!(end < 300 && first > 0);
        assert!((above + below + (end - first) as f32 * 100.0 - 30_000.0).abs() < 0.1);
        // The screen (100 rows from the bottom, 5 rows tall) is inside what is built.
        assert!(first <= 195 && end >= 200, "{first}..{end}");
    }

    fn row(key: i64, role: Role) -> Entry {
        Entry { key, role, text: format!("row {key}"), work: None, at: 0.0 }
    }

    fn rows(keys: std::ops::RangeInclusive<i64>) -> Vec<Entry> {
        keys.map(|k| row(k, if k % 2 == 0 { Role::User } else { Role::Assistant })).collect()
    }

    fn page(session: &str, entries: Vec<Entry>, cursor: Option<&str>) -> Box<Page> {
        Box::new(Page {
            session_id: session.into(),
            rows: entries.len(),
            entries,
            trailing: Work::default(),
            next_cursor: cursor.map(str::to_string),
            reset: false,
            frame_bytes: 0,
            markdown: Vec::new(),
        })
    }

    fn reply(app: &mut App, id: u64, reply: Reply) {
        let at = Instant::now();
        let _ = app.on_gateway(Event::Reply { id, reply, received: at, decoded: at });
    }

    /// An app showing conversation `s` as rows `keys`, read back to `cursor`.
    fn showing(keys: std::ops::RangeInclusive<i64>, cursor: Option<&str>) -> App {
        let (mut app, _) = App::new(Options::default(), Instant::now());
        app.window = ViewWindow { from_bottom: 0.0, from_top: 0.0, height: 100.0, width: 800.0 };
        app.selected = Some("s".into());
        app.open_seq = 1;
        app.thread = Some(Thread { session_id: "s".into(), entries: rows(keys), cursor: cursor.map(str::to_string), loaded: true, ..Thread::default() });
        app
    }

    fn keys(app: &App) -> Vec<i64> {
        app.thread.as_ref().unwrap().entries.iter().map(|e| e.key).collect()
    }

    fn latest(app: &App, fetch: Fetch) -> Call {
        Call::Latest { session: "s".into(), visit: app.open_seq, skips: 0, carry: Work::default(), fetch, settles: app.chat.ended_turn(), read: app.reads }
    }

    #[test]
    fn a_refresh_that_continues_the_rows_keeps_the_older_pages_read() {
        let mut app = showing(1..=10, Some("older"));
        let epoch = app.thread_epoch;
        app.calls.insert(7, latest(&app, Fetch::Refresh));
        reply(&mut app, 7, Reply::Transcript(page("s", rows(8..=12), Some("newer"))));
        assert_eq!(keys(&app), (1..=12).collect::<Vec<_>>());
        assert_eq!(app.thread.as_ref().unwrap().cursor.as_deref(), Some("older"));
        assert_eq!(app.thread_epoch, epoch, "an older read in flight still fits");
    }

    #[test]
    fn a_refresh_with_nothing_in_common_replaces_the_rows() {
        let mut app = showing(1..=10, Some("older"));
        let epoch = app.thread_epoch;
        app.older_pending = true;
        app.calls.insert(7, latest(&app, Fetch::Refresh));
        reply(&mut app, 7, Reply::Transcript(page("s", rows(30..=33), Some("c30"))));
        assert_eq!(keys(&app), vec![30, 31, 32, 33]);
        assert_eq!(app.thread.as_ref().unwrap().cursor.as_deref(), Some("c30"));
        assert!(app.thread_epoch > epoch);
        assert!(!app.older_pending);
    }

    #[test]
    fn the_old_trailing_row_gives_way_to_the_reply_that_followed() {
        let mut app = showing(1..=4, None);
        let tools = Work { calls: vec![transcript::ToolCall::default()], ..Work::default() };
        app.thread.as_mut().unwrap().entries = with_trailing(rows(1..=4), tools.clone(), Work::default());
        app.calls.insert(7, latest(&app, Fetch::Refresh));
        reply(&mut app, 7, Reply::Transcript(page("s", rows(3..=5), None)));
        assert_eq!(keys(&app), vec![1, 2, 3, 4, 5]);
    }

    #[test]
    fn a_reset_reads_everything_again_even_when_the_newest_row_is_the_same() {
        let mut app = showing(1..=10, Some("older"));
        app.calls.insert(7, Call::Older { session: "s".into(), epoch: app.thread_epoch, skips: 0, carry: Work::default() });
        let mut reset = page("s", Vec::new(), None);
        reset.reset = true;
        reply(&mut app, 7, Reply::Transcript(reset));
        assert_eq!(app.thread.as_ref().unwrap().cursor, None);
        // The newest page as the reset read gets it: same newest row, new cursor.
        app.calls.insert(8, latest(&app, Fetch::Reset));
        reply(&mut app, 8, Reply::Transcript(page("s", rows(5..=10), Some("fresh"))));
        assert_eq!(keys(&app), (5..=10).collect::<Vec<_>>());
        assert_eq!(app.thread.as_ref().unwrap().cursor.as_deref(), Some("fresh"));
    }

    #[test]
    fn replies_for_a_conversation_left_or_rows_replaced_are_dropped() {
        let mut app = showing(1..=10, Some("older"));
        // Left and opened again: the first visit's newest page arrives after the second's began.
        app.calls.insert(7, latest(&app, Fetch::Open));
        app.open_seq += 1;
        app.opening = true;
        reply(&mut app, 7, Reply::Transcript(page("s", rows(50..=51), None)));
        assert_eq!(keys(&app), (1..=10).collect::<Vec<_>>());
        assert!(app.opening, "the current visit is still loading");
        // An older page asked for rows that have since been replaced.
        app.calls.insert(8, Call::Older { session: "s".into(), epoch: app.thread_epoch, skips: 0, carry: Work::default() });
        app.thread_epoch += 1;
        reply(&mut app, 8, Reply::Transcript(page("s", rows(-5..=0), None)));
        assert_eq!(keys(&app), (1..=10).collect::<Vec<_>>());
    }

    #[test]
    fn a_first_read_that_arrives_clears_the_error_left_before_it() {
        let mut app = showing(1..=1, None);
        app.thread = Some(Thread { session_id: "s".into(), ..Thread::default() });
        app.open_error = Some("Gateway との接続が切れました".into());
        app.calls.insert(7, latest(&app, Fetch::Open));
        reply(&mut app, 7, Reply::Transcript(page("s", rows(1..=3), None)));
        assert_eq!(app.open_error, None);
        assert!(app.thread.as_ref().unwrap().loaded);
        assert_eq!(keys(&app), vec![1, 2, 3]);
    }

    #[test]
    fn scrolling_holds_more_rows_only_while_a_selection_is_dragged() {
        let mut app = showing(1..=1, None);
        app.thread = Some(Thread { loaded: true, ..thread(300) });
        let at = |from_bottom: f32| ViewWindow { from_bottom, from_top: 29_000.0 - from_bottom, height: 1000.0, width: 800.0 };
        let built = |app: &App| {
            let (first, end, _, _) = app.rows_shown(app.thread.as_ref().unwrap());
            end - first
        };
        app.scrolled(at(0.0));
        let few = built(&app);
        let _ = app.update(Msg::Selecting(true));
        crate::select::drag(false);
        app.scrolled(at(10_000.0));
        app.scrolled(at(0.0));
        assert_eq!(built(&app), few, "let go of: only what was selected is held");
        crate::select::drag(true);
        app.scrolled(at(10_000.0));
        app.scrolled(at(0.0));
        assert!(built(&app) > 100, "dragged over");
        crate::select::clear();
    }

    #[test]
    fn a_failed_refresh_leaves_the_rows_shown() {
        let mut app = showing(1..=3, None);
        app.calls.insert(7, latest(&app, Fetch::Refresh));
        reply(&mut app, 7, Reply::Failed("timeout".into()));
        assert_eq!(app.open_error, None);
        assert_eq!(keys(&app), vec![1, 2, 3]);
    }

    #[test]
    fn earlier_tools_join_the_first_reply_past_notices_but_not_past_a_user_turn() {
        let mut app = showing(1..=1, Some("c"));
        let tools = Work { calls: vec![transcript::ToolCall::default()], ..Work::default() };
        app.thread.as_mut().unwrap().entries = vec![row(10, Role::Notice), row(11, Role::Assistant)];
        app.prepend(*page("s", vec![row(9, Role::User)], None), tools.clone());
        let t = app.thread.as_ref().unwrap();
        assert_eq!(t.entries.iter().map(|e| e.key).collect::<Vec<_>>(), vec![9, 10, 11]);
        assert_eq!(t.entries[2].work.as_ref(), Some(&tools));

        app.thread.as_mut().unwrap().entries = vec![row(20, Role::User), row(21, Role::Assistant)];
        app.prepend(*page("s", Vec::new(), None), tools.clone());
        let t = app.thread.as_ref().unwrap();
        assert!(transcript::synthetic(t.entries[0].key), "a row of its own before the user turn");
        assert_eq!(t.entries[2].work, None);
    }

    #[test]
    fn another_server_or_account_starts_with_no_conversations() {
        let mut app = showing(1..=3, None);
        let ep = || Endpoint::parse("http://127.0.0.1:9321").unwrap();
        let token = || Auth::Token("t".into());
        app.sessions.push(SessionRow { id: "s".into(), messages: 3, ..SessionRow::default() });
        app.connect(ep(), token(), "a".into());
        assert!(app.thread.is_none() && app.sessions.is_empty());
        app.thread = Some(Thread { session_id: "s".into(), loaded: true, ..Thread::default() });
        app.selected = Some("s".into());
        app.connect(ep(), token(), "a".into());
        assert!(app.thread.is_some(), "a reconnect to the same one keeps what is shown");
        app.connect(ep(), token(), "b".into());
        assert!(app.thread.is_none() && app.selected.is_none());
    }

    #[derive(Debug, Default)]
    struct MemoryVault(Mutex<Option<Vec<u8>>>);

    impl Vault for MemoryVault {
        fn load(&self) -> Option<Vec<u8>> {
            self.0.lock().unwrap().clone()
        }
        fn store(&self, data: &[u8]) -> Result<(), String> {
            *self.0.lock().unwrap() = Some(data.to_vec());
            Ok(())
        }
        fn clear(&self) -> Result<(), String> {
            *self.0.lock().unwrap() = None;
            Ok(())
        }
    }

    /// Reads and removes, but no longer writes.
    #[derive(Debug, Default)]
    struct ReadOnlyVault(MemoryVault);

    impl Vault for ReadOnlyVault {
        fn load(&self) -> Option<Vec<u8>> {
            self.0.load()
        }
        fn store(&self, _: &[u8]) -> Result<(), String> {
            Err("full".into())
        }
        fn clear(&self) -> Result<(), String> {
            self.0.clear()
        }
    }

    #[test]
    fn signing_out_leaves_no_cookies_even_when_nothing_can_be_written() {
        let vault = Arc::new(ReadOnlyVault::default());
        vault.0.store(&saved_login().to_bytes()).unwrap();
        let (mut app, _) = App::new(Options { vault: Some(vault.clone()), ..Options::default() }, Instant::now());
        let _ = app.update(Msg::SignOut);
        assert_eq!(vault.load(), None);
        assert_eq!(app.save_error.as_deref(), Some("full"));
    }

    const ORIGIN: &str = "http://127.0.0.1:9321";

    fn saved_login() -> SavedLogin {
        let cookies = Cookies::from_pairs(vec![("at".into(), "1".into())]);
        SavedLogin { origin: ORIGIN.into(), user: "u".into(), cookies }
    }

    /// An app started with `opts` over a vault holding `login`.
    fn started_with(login: &SavedLogin, opts: Options) -> (App, Arc<MemoryVault>) {
        let vault = Arc::new(MemoryVault::default());
        vault.store(&login.to_bytes()).unwrap();
        let (app, _) = App::new(Options { vault: Some(vault.clone()), ..opts }, Instant::now());
        (app, vault)
    }

    fn kept(vault: &MemoryVault) -> Option<SavedLogin> {
        vault.load().and_then(|d| SavedLogin::from_bytes(&d))
    }

    fn disconnect(app: &mut App, sign_in: bool) {
        let _ = app.on_gateway(Event::Disconnected { reason: "r".into(), sign_in });
    }

    #[test]
    fn a_saved_session_connects_at_start_unless_another_server_is_asked_for() {
        let (app, _) = started_with(&saved_login(), Options::default());
        assert_eq!(app.phase, Phase::Connecting);
        assert_eq!((app.url_input.as_str(), app.user_input.as_str()), (ORIGIN, "u"));
        let same = Options { url: Some(format!("{ORIGIN}/")), user: Some("u".into()), ..Options::default() };
        assert_eq!(started_with(&saved_login(), same).0.phase, Phase::Connecting);
        for opts in [
            Options { url: Some("http://127.0.0.1:1".into()), ..Options::default() },
            Options { user: Some("other".into()), ..Options::default() },
        ] {
            assert_eq!(started_with(&saved_login(), opts).0.phase, Phase::SignIn(None));
        }
        let mut signed_out = saved_login();
        signed_out.cookies = Cookies::default();
        let (app, _) = started_with(&signed_out, Options::default());
        assert_eq!(app.phase, Phase::SignIn(None));
        assert_eq!(app.user_input, "u", "the form is filled in");
    }

    #[test]
    fn a_refused_session_is_forgotten_but_not_the_account() {
        let (mut app, vault) = started_with(&saved_login(), Options::default());
        disconnect(&mut app, true);
        assert!(matches!(app.phase, Phase::SignIn(Some(_))));
        let login = kept(&vault).unwrap();
        assert!(login.cookies.is_empty());
        assert_eq!(login.user, "u");
    }

    #[test]
    fn a_reconnect_by_hand_that_fails_is_still_tried_again() {
        let (mut app, _) = started_with(&saved_login(), Options::default());
        disconnect(&mut app, false);
        let first = app.generation;
        assert_eq!(app.retry_pending, Some(first));
        let _ = app.update(Msg::Reconnect);
        disconnect(&mut app, false);
        let second = app.generation;
        assert_eq!(app.retry_pending, Some(second), "the earlier timer no longer counts");
        let _ = app.update(Msg::AutoReconnect(first));
        assert_eq!((app.retry_pending, app.generation), (Some(second), second));
        let _ = app.update(Msg::AutoReconnect(second));
        assert!(app.retry_pending.is_none() && app.generation > second);
    }

    #[test]
    fn a_lost_connection_keeps_the_session_and_reconnects_with_it() {
        let (mut app, vault) = started_with(&saved_login(), Options::default());
        disconnect(&mut app, false);
        assert_eq!(app.phase, Phase::Offline("r".into()));
        let generation = app.generation;
        let _ = app.update(Msg::Reconnect);
        assert_eq!(app.phase, Phase::Connecting);
        assert!(app.generation > generation);
        assert_eq!(kept(&vault), Some(saved_login()));
    }

    #[test]
    fn a_wrong_password_leaves_the_saved_session_of_another_sign_in() {
        let (mut app, vault) = started_with(&saved_login(), Options::default());
        app.url_input = ORIGIN.into();
        app.password_input = "wrong".into();
        let _ = app.update(Msg::SignIn);
        disconnect(&mut app, true);
        assert!(matches!(app.phase, Phase::SignIn(Some(_))));
        assert_eq!(kept(&vault), Some(saved_login()));
        // A password sign-in that could not connect goes back to the form too.
        app.password_input = "p".into();
        let _ = app.update(Msg::SignIn);
        disconnect(&mut app, false);
        assert!(matches!(app.phase, Phase::SignIn(Some(_))));
    }

    #[test]
    fn signing_out_ends_the_session_and_forgetting_removes_the_account() {
        let (mut app, vault) = started_with(&saved_login(), Options::default());
        app.sessions.push(SessionRow { id: "s".into(), messages: 1, ..SessionRow::default() });
        let _ = app.update(Msg::SignOut);
        assert_eq!(app.phase, Phase::SignIn(None));
        assert!(app.sessions.is_empty() && app.connection.is_none() && app.account.is_none());
        assert!(kept(&vault).unwrap().cookies.is_empty());
        let _ = app.update(Msg::ForgetLogin);
        assert_eq!(kept(&vault), None);
        assert!(app.url_input.is_empty() && app.user_input.is_empty());
    }

    #[test]
    fn signing_out_during_a_sign_in_elsewhere_sends_the_saved_cookies_nowhere() {
        let (mut app, vault) = started_with(&saved_login(), Options::default());
        app.url_input = "http://127.0.0.1:1".into();
        app.password_input = "p".into();
        let _ = app.update(Msg::SignIn);
        let task = app.update(Msg::SignOut);
        assert_eq!(task.units(), 1, "only the form's focus: no logout request");
        assert_eq!(app.phase, Phase::SignIn(None));
        assert_eq!(kept(&vault), Some(saved_login()));
        // Signing out of the saved account does send one.
        let (mut app, _) = started_with(&saved_login(), Options::default());
        assert!(app.update(Msg::SignOut).units() > 0);
    }

    #[test]
    fn only_web_and_mail_links_are_opened() {
        for good in ["https://example.com/a?b=c#d", "HTTP://example.com", "mailto:a@example.com"] {
            assert!(is_web_link(good), "{good}");
        }
        for bad in ["file:///etc/passwd", "javascript:alert(1)", "intent://x", "https://a b", "https://a\n", "example.com", ""] {
            assert!(!is_web_link(bad), "{bad}");
        }
    }

    #[tokio::test]
    async fn a_benchmark_of_one_conversation_times_every_open() {
        let mut app = showing(1..=3, None);
        app.opts.bench = Some(Bench { opens: 3, sessions: vec!["s".into()], cache: true, interval: Duration::from_millis(1) });
        app.bench = Some(BenchRun { done: 0, next: 0, seq: 0, pending: false });
        let _ = app.bench_next();
        assert!(app.bench.as_ref().unwrap().pending, "opened from memory, not skipped");
        assert!(app.awaiting_draw);
        let _ = app.on_frame();
        assert_eq!(app.recorder.records.len(), 1);
        let _ = app.bench_next();
        let _ = app.on_frame();
        assert_eq!(app.recorder.records.len(), 2);
        assert!(app.recorder.records.iter().all(|r| r.cached && r.ok));
    }

    #[tokio::test]
    async fn a_benchmark_open_that_fails_is_counted_once() {
        let mut app = showing(1..=3, None);
        app.opts.bench = Some(Bench { opens: 3, sessions: vec!["t".into()], cache: false, interval: Duration::from_millis(1) });
        app.bench = Some(BenchRun { done: 0, next: 0, seq: 0, pending: false });
        // No Gateway: the read cannot be sent, which ends the open at once.
        let _ = app.bench_next();
        let seq = app.bench.as_ref().unwrap().seq;
        let _ = app.update(Msg::BenchTimeout(seq));
        disconnect(&mut app, false);
        assert_eq!(app.recorder.records.len(), 1);
        assert!(!app.recorder.records[0].ok);
        assert_eq!(app.bench.as_ref().unwrap().done, 1);
    }

    #[test]
    fn earlier_messages_stay_reachable_when_the_read_after_a_reset_fails() {
        let mut app = showing(1..=10, Some("older"));
        let (handle, _sent) = Handle::detached();
        app.gateway = Some(handle);
        app.calls.insert(100, Call::Older { session: "s".into(), epoch: app.thread_epoch, skips: 0, carry: Work::default() });
        let mut reset = page("s", Vec::new(), None);
        reset.reset = true;
        reply(&mut app, 100, Reply::Transcript(reset));
        assert!(app.older_pending, "the newest page is being read again");
        let id = *app.calls.keys().next().unwrap();
        reply(&mut app, id, Reply::Failed("Gateway が時間内に応答しませんでした".into()));
        assert!(!app.older_pending);
        assert!(app.thread.as_ref().unwrap().has_older(), "the earlier-messages control stays");
        // Asking for earlier messages tries the reset read again, and its page puts a cursor back.
        let _ = app.update(Msg::LoadOlder);
        let (&id, call) = app.calls.iter().next().unwrap();
        assert!(matches!(call, Call::Latest { fetch: Fetch::Reset, .. }));
        reply(&mut app, id, Reply::Transcript(page("s", rows(5..=10), Some("fresh"))));
        let t = app.thread.as_ref().unwrap();
        assert!(!t.cursor_lost);
        assert_eq!(t.cursor.as_deref(), Some("fresh"));
    }

    #[test]
    fn a_reset_read_overtaken_by_a_newer_one_can_be_asked_again() {
        let mut app = showing(1..=10, Some("older"));
        let (handle, _sent) = Handle::detached();
        app.gateway = Some(handle);
        app.calls.insert(100, Call::Older { session: "s".into(), epoch: app.thread_epoch, skips: 0, carry: Work::default() });
        let mut reset = page("s", Vec::new(), None);
        reset.reset = true;
        reply(&mut app, 100, Reply::Transcript(reset));
        let id = *app.calls.keys().next().unwrap();
        // A newer read of the newest page is applied first: the reset's page is then stale.
        app.applied_read = app.reads + 1;
        reply(&mut app, id, Reply::Transcript(page("s", rows(5..=10), Some("stale"))));
        assert!(!app.older_pending);
        let _ = app.update(Msg::LoadOlder);
        assert!(app.calls.values().any(|c| matches!(c, Call::Latest { fetch: Fetch::Reset, .. })));
    }

    #[test]
    fn an_image_asked_for_by_an_account_since_left_is_dropped() {
        let (mut app, _) = App::new(Options::default(), Instant::now());
        let asked = app.image_epoch;
        app.forget_conversations();
        let _ = app.update(Msg::Image { path: "/a.png".into(), result: Err("x".into()), epoch: asked });
        assert_eq!(app.chat.notice, None);
        let _ = app.update(Msg::Image { path: "/a.png".into(), result: Err("x".into()), epoch: app.image_epoch });
        assert_eq!(app.chat.notice.as_deref(), Some("x"));
    }

    #[test]
    fn a_list_that_failed_can_be_read_again_while_connected() {
        let (mut app, _) = App::new(Options::default(), Instant::now());
        let (handle, _sent) = Handle::detached();
        let _ = app.on_gateway(Event::Connected { handle, cookies: None });
        let reads = |app: &App| app.calls.iter().filter(|(_, c)| matches!(c, Call::LiveSessions)).map(|(id, _)| *id).collect::<Vec<_>>();
        let id = reads(&app)[0];
        reply(&mut app, id, Reply::Failed("Gateway が時間内に応答しませんでした".into()));
        assert!(app.list_error.is_some() && reads(&app).is_empty());
        let _ = app.update(Msg::ReloadList);
        let _ = app.update(Msg::ReloadList);
        assert_eq!(reads(&app).len(), 1, "one list read at a time");
        assert!(app.list_error.is_none());
        let id = reads(&app)[0];
        reply(&mut app, id, Reply::Sessions(vec![list_row("s", 1.0)]));
        // The saved ones are asked for after the running ones, and merged.
        let id = app.calls.iter().find_map(|(id, c)| matches!(c, Call::Sessions(_)).then_some(*id)).unwrap();
        reply(&mut app, id, Reply::Sessions(vec![list_row("s", 1.0), list_row("t", 2.0)]));
        assert_eq!(app.sessions.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["t", "s"], "newest first, once each");
    }

    #[test]
    fn a_conversation_listed_twice_keeps_the_later_news() {
        let (mut app, _) = App::new(Options::default(), Instant::now());
        let running = SessionRow { running: true, ..list_row("s", 100.0) };
        app.show_list(vec![running], vec![list_row("s", 300.0), list_row("t", 200.0)], None);
        assert_eq!(app.sessions.iter().map(|r| (r.id.as_str(), r.running)).collect::<Vec<_>>(), vec![("s", false), ("t", false)]);
    }

    #[test]
    fn choosing_a_conversation_again_retries_a_first_read_that_failed() {
        let mut app = showing(1..=1, None);
        let (handle, _sent) = Handle::detached();
        app.gateway = Some(handle);
        app.thread = Some(Thread { session_id: "s".into(), ..Thread::default() });
        app.calls.insert(100, latest(&app, Fetch::Open));
        app.opening = true;
        reply(&mut app, 100, Reply::Failed("Gateway が時間内に応答しませんでした".into()));
        assert!(app.open_error.is_some() && !app.opening);
        let _ = app.select("s".into());
        assert!(app.open_error.is_none() && app.opening);
        assert!(app.calls.values().any(|c| matches!(c, Call::Latest { fetch: Fetch::Open, .. })));
        assert!(app.calls.values().any(|c| matches!(c, Call::Attach { .. })), "and it is subscribed to");
        // While that read is on its way, choosing it again sends nothing more.
        let calls = app.calls.len();
        let _ = app.select("s".into());
        assert_eq!(app.calls.len(), calls);
    }

    fn list_row(id: &str, last_active: f64) -> SessionRow {
        SessionRow { id: id.into(), title: "t".into(), messages: 1, last_active, ..SessionRow::default() }
    }

    /// The one call waiting for a reply, with the tool-only pages it may still pass over.
    fn older_call(app: &App) -> (u64, u32) {
        assert_eq!(app.calls.len(), 1);
        match app.calls.iter().next() {
            Some((&id, Call::Older { skips, .. })) => (id, *skips),
            _ => panic!("not an older-page read"),
        }
    }

    #[test]
    fn unasked_reads_stop_at_a_batch_of_tool_calls_alone() {
        let mut app = showing(1..=1, Some("c1"));
        let (handle, _sent) = Handle::detached();
        app.gateway = Some(handle);
        app.calls.insert(100, Call::Older { session: "s".into(), epoch: app.thread_epoch, skips: 0, carry: Work::default() });
        app.older_pending = true;
        // Readable rows, and the screen is still not full: read on, passing over few tool pages.
        reply(&mut app, 100, Reply::Transcript(page("s", vec![row(0, Role::User)], Some("c2"))));
        assert!(app.older_pending);
        let (mut id, skips) = older_call(&app);
        assert_eq!(skips, transcript::TOOL_ONLY_SKIPS);
        // Nothing but tool calls, page after page: the batch ends, and so does the unasked reading.
        let mut tool_pages = 0;
        loop {
            let mut tools = page("s", Vec::new(), Some("c3"));
            tools.trailing = Work { calls: vec![transcript::ToolCall::default()], ..Work::default() };
            reply(&mut app, id, Reply::Transcript(tools));
            tool_pages += 1;
            if app.calls.is_empty() {
                break;
            }
            id = older_call(&app).0;
            assert!(tool_pages <= transcript::TOOL_ONLY_SKIPS, "read past the allowance");
        }
        assert_eq!(tool_pages, transcript::TOOL_ONLY_SKIPS + 1);
        assert!(!app.older_pending);
        assert_eq!(app.thread.as_ref().unwrap().cursor.as_deref(), Some("c3"));
        // Asked for, the reader gets the longer allowance.
        let _ = app.update(Msg::LoadOlder);
        assert_eq!(older_call(&app).1, transcript::MANUAL_TOOL_SKIPS);
    }

    #[test]
    fn a_page_joins_at_its_first_stored_row() {
        let shown = with_trailing(rows(1..=6), Work { calls: vec![transcript::ToolCall::default()], ..Work::default() }, Work::default());
        assert_eq!(overlap(&shown, &rows(4..=8)), Some((4, 1)));
        assert_eq!(overlap(&shown, &rows(7..=8)), None);
        assert_eq!(overlap(&rows(1..=3), &with_trailing(Vec::new(), Work { calls: vec![transcript::ToolCall::default()], ..Work::default() }, Work::default())), None);
    }

    #[test]
    fn unmeasured_rows_get_an_estimate_that_grows_with_text() {
        let short = Entry { key: 1, role: Role::Assistant, text: "a".into(), work: None, at: 0.0 };
        let long = Entry { key: 2, role: Role::Assistant, text: "あ".repeat(400), work: None, at: 0.0 };
        assert!(estimate(&long, 800.0) > estimate(&short, 800.0) * 3.0);
    }

    fn resize(app: &mut App, width: f32) {
        let _ = app.update(Msg::Resized(Size::new(width, 800.0)));
    }

    fn finger(app: &mut App, event: fn(touch::Finger, Point) -> touch::Event, x: f32, y: f32) {
        let _ = app.update(Msg::Touch(event(touch::Finger(1), Point::new(x, y))));
    }

    fn pressed(id: touch::Finger, position: Point) -> touch::Event {
        touch::Event::FingerPressed { id, position }
    }

    fn moved(id: touch::Finger, position: Point) -> touch::Event {
        touch::Event::FingerMoved { id, position }
    }

    fn lifted(id: touch::Finger, position: Point) -> touch::Event {
        touch::Event::FingerLifted { id, position }
    }

    #[test]
    fn a_narrow_window_shows_the_list_or_the_conversation_and_back_returns() {
        let mut app = showing(1..=3, None);
        resize(&mut app, 400.0);
        assert!(app.narrow());
        // Choosing a conversation brings it to the front; Back returns to the list.
        let _ = app.update(Msg::Select("s".into()));
        assert!(app.thread_in_front());
        let _ = app.update(Msg::Back);
        assert!(!app.thread_in_front());
        // Chosen again, it is in front again without being read again.
        let _ = app.update(Msg::Select("s".into()));
        assert!(app.thread_in_front());
        assert!(app.thread.as_ref().unwrap().loaded);
        // Widened, both are shown; narrowed again, the conversation is still the one in front.
        resize(&mut app, 1000.0);
        assert!(!app.narrow());
        resize(&mut app, 400.0);
        assert!(app.thread_in_front());
    }

    #[test]
    fn widening_puts_back_the_pane_a_narrow_window_hid() {
        let mut app = showing(1..=3, None);
        resize(&mut app, 400.0);
        let _ = app.update(Msg::Select("s".into()));
        // The conversation was in front: widened, the list comes back.
        resize(&mut app, 1000.0);
        assert_eq!(app.reappearing(true), Some(Scroller::List));
        // The list was in front: widened, the conversation comes back.
        resize(&mut app, 400.0);
        let _ = app.update(Msg::Back);
        resize(&mut app, 1000.0);
        assert_eq!(app.reappearing(true), Some(Scroller::Thread));
        // Nothing was hidden, or the window stays narrow.
        assert_eq!(app.reappearing(false), None);
        resize(&mut app, 400.0);
        assert_eq!(app.reappearing(true), None);
    }

    #[test]
    fn the_list_keeps_the_readers_offset_when_a_new_size_clamps_it() {
        let mut app = showing(1..=3, None);
        let view = |offset, height| ListView { offset, bounds: Size::new(300.0, height), content: Size::new(300.0, 2000.0) };
        let _ = app.update(Msg::ListScrolled(view(0.0, 400.0)));
        let _ = app.update(Msg::ListScrolled(view(1500.0, 400.0)));
        assert_eq!(app.list_offset, 1500.0);
        // Laid out taller for a moment (turned upright): the offset it reports is clamped.
        let _ = app.update(Msg::ListScrolled(view(1100.0, 900.0)));
        assert_eq!(app.list_offset, 1500.0);
        // The reader scrolling at that size counts again.
        let _ = app.update(Msg::ListScrolled(view(1000.0, 900.0)));
        assert_eq!(app.list_offset, 1000.0);
    }

    #[test]
    fn typing_and_the_models_bring_a_narrow_window_to_the_conversation() {
        for shortcut in [Shortcut::Compose, Shortcut::Models] {
            let mut app = showing(1..=3, None);
            resize(&mut app, 400.0);
            app.phase = Phase::Online;
            app.pane = Pane::List;
            let _ = app.on_shortcut(shortcut);
            assert!(app.thread_in_front());
        }
    }

    #[test]
    fn signing_out_puts_the_list_in_front() {
        let mut app = showing(1..=3, None);
        app.pane = Pane::Thread;
        app.forget_conversations();
        assert_eq!(app.pane, Pane::List);
    }

    #[test]
    fn a_touch_that_drags_is_not_a_tap() {
        let mut app = showing(1..=3, None);
        app.opts.touch = true;
        resize(&mut app, 400.0);
        app.pane = Pane::Thread;

        // The control's release comes before the finger's own last events (see `Msg::Tap`).
        // A drag across a control: its release does not act.
        finger(&mut app, pressed, 100.0, 300.0);
        finger(&mut app, moved, 100.0, 340.0);
        let _ = app.update(Msg::Tap(Box::new(Msg::Back)));
        finger(&mut app, lifted, 100.0, 340.0);
        assert_eq!(app.pane, Pane::Thread);

        // Nor when the move past the slop is among the events still to come.
        finger(&mut app, pressed, 100.0, 300.0);
        finger(&mut app, moved, 101.0, 301.0);
        let _ = app.update(Msg::Tap(Box::new(Msg::Back)));
        assert_eq!(app.pane, Pane::Thread);
        finger(&mut app, moved, 100.0, 360.0);
        finger(&mut app, lifted, 100.0, 360.0);
        assert_eq!(app.pane, Pane::Thread);

        // Nor when it lands beside a control and lifts on it with no move in between.
        finger(&mut app, pressed, 100.0, 300.0);
        let _ = app.update(Msg::Tap(Box::new(Msg::Back)));
        finger(&mut app, lifted, 100.0, 380.0);
        assert_eq!(app.pane, Pane::Thread);

        // A tap acts when the finger's release comes, even if its press comes after the control.
        finger(&mut app, pressed, 100.0, 300.0);
        finger(&mut app, moved, 103.0, 302.0);
        let _ = app.update(Msg::Tap(Box::new(Msg::Back)));
        assert_eq!(app.pane, Pane::Thread);
        finger(&mut app, lifted, 103.0, 302.0);
        assert_eq!(app.pane, Pane::List);

        app.pane = Pane::Thread;
        let _ = app.update(Msg::Tap(Box::new(Msg::Back)));
        finger(&mut app, pressed, 100.0, 300.0);
        finger(&mut app, lifted, 100.0, 300.0);
        assert_eq!(app.pane, Pane::List);

        // A second finger's tap goes with its own release, not the first finger's later one.
        app.pane = Pane::Thread;
        finger(&mut app, pressed, 100.0, 300.0);
        let _ = app.update(Msg::Touch(pressed(touch::Finger(2), Point::new(200.0, 500.0))));
        let _ = app.update(Msg::Tap(Box::new(Msg::Back)));
        let _ = app.update(Msg::Touch(lifted(touch::Finger(2), Point::new(200.0, 500.0))));
        finger(&mut app, lifted, 100.0, 300.0);
        assert_eq!(app.pane, Pane::Thread);
    }

    #[test]
    fn a_flick_carries_on_in_the_direction_the_finger_went_and_slows() {
        let mut app = showing(1..=3, None);
        app.opts.touch = true;
        resize(&mut app, 400.0);
        app.pane = Pane::Thread;

        // Upwards on the conversation (anchored to its bottom): towards newer rows, a smaller offset.
        finger(&mut app, pressed, 100.0, 500.0);
        finger(&mut app, moved, 100.0, 400.0);
        finger(&mut app, lifted, 100.0, 300.0);
        let fling = app.fling.as_ref().expect("a fast drag flicks");
        assert_eq!(fling.scroller, Scroller::Thread);
        let v0 = fling.velocity;
        assert!(v0 < 0.0, "{v0}");
        let _ = app.update(Msg::FlingFrame(fling.last + Duration::from_millis(16)));
        let v1 = app.fling.as_ref().map_or(0.0, |f| f.velocity);
        assert!(v1.abs() < v0.abs() && v1 <= 0.0, "{v0} -> {v1}");

        // On a question's card: the card's own scroller, not the conversation behind it.
        let _ = app.update(Msg::PromptTouched);
        finger(&mut app, pressed, 100.0, 500.0);
        finger(&mut app, moved, 100.0, 400.0);
        finger(&mut app, lifted, 100.0, 300.0);
        assert_eq!(app.fling.as_ref().map(|f| f.scroller), Some(Scroller::Prompt));

        // Upwards on the list (anchored to its top): further down it, a larger offset. A new touch
        // stops the flick that is running.
        let _ = app.update(Msg::Back);
        finger(&mut app, pressed, 100.0, 500.0);
        assert!(app.fling.is_none());
        finger(&mut app, moved, 100.0, 400.0);
        finger(&mut app, lifted, 100.0, 300.0);
        let fling = app.fling.as_ref().expect("a fast drag flicks");
        assert_eq!(fling.scroller, Scroller::List);
        assert!(fling.velocity > 0.0);

        // A short touch is a tap, not a flick.
        finger(&mut app, pressed, 100.0, 500.0);
        finger(&mut app, lifted, 100.0, 504.0);
        assert!(app.fling.is_none());
    }

    thread_local! {
        static COPIED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    fn copy_here(text: String) {
        COPIED.with(|c| c.borrow_mut().push(text));
    }

    fn copied() -> Vec<String> {
        COPIED.with(|c| c.borrow().clone())
    }

    /// A narrow conversation in front, driven by touch, copying to [`copied`].
    fn touching() -> App {
        let mut app = showing(1..=3, None);
        app.opts.touch = true;
        app.opts.copy = Some(copy_here);
        resize(&mut app, 400.0);
        app.pane = Pane::Thread;
        app
    }

    fn long_press(app: &mut App) {
        let seq = app.gesture.as_ref().expect("a finger is down").seq;
        let _ = app.update(Msg::LongPress(seq));
    }

    #[test]
    fn a_long_press_copies_the_row_and_its_release_taps_nothing() {
        let mut app = touching();
        // The row's press comes before the finger's own (see `Msg::Hold`).
        let _ = app.update(Msg::Hold(Box::new(Msg::CopyEntry(2))));
        finger(&mut app, pressed, 100.0, 300.0);
        finger(&mut app, moved, 103.0, 302.0);
        long_press(&mut app);
        assert_eq!(copied(), ["row 2"]);
        // What the control under the finger asked for on release is not done.
        let _ = app.update(Msg::Tap(Box::new(Msg::Back)));
        finger(&mut app, lifted, 103.0, 302.0);
        assert_eq!(app.pane, Pane::Thread);
        // Held on with nothing to copy, the touch still only stops the tap.
        finger(&mut app, pressed, 100.0, 300.0);
        long_press(&mut app);
        let _ = app.update(Msg::Tap(Box::new(Msg::Back)));
        finger(&mut app, lifted, 100.0, 300.0);
        assert_eq!(app.pane, Pane::Thread);
        assert_eq!(copied(), ["row 2"]);
    }

    #[test]
    fn a_touch_that_moves_or_lifts_first_is_not_a_long_press() {
        let mut app = touching();
        // Moved as far as the slop: a drag, which scrolls.
        let _ = app.update(Msg::Hold(Box::new(Msg::CopyEntry(1))));
        finger(&mut app, pressed, 100.0, 300.0);
        finger(&mut app, moved, 100.0, 300.0 + TOUCH_SLOP);
        long_press(&mut app);
        finger(&mut app, moved, 100.0, 300.0);
        finger(&mut app, lifted, 100.0, 300.0);
        // Lifted before the timer: a tap, and the timer that comes later does nothing to the next
        // touch, which is a tap too.
        let _ = app.update(Msg::Hold(Box::new(Msg::CopyEntry(1))));
        finger(&mut app, pressed, 100.0, 300.0);
        let first = app.gesture.as_ref().unwrap().seq;
        finger(&mut app, lifted, 100.0, 300.0);
        let _ = app.update(Msg::LongPress(first));
        finger(&mut app, pressed, 100.0, 300.0);
        let _ = app.update(Msg::LongPress(first));
        let _ = app.update(Msg::Tap(Box::new(Msg::Back)));
        finger(&mut app, lifted, 100.0, 300.0);
        assert_eq!(app.pane, Pane::List);
        assert!(copied().is_empty());
    }

    #[test]
    fn a_second_finger_does_not_give_its_row_to_the_first() {
        let mut app = touching();
        finger(&mut app, pressed, 100.0, 300.0);
        let _ = app.update(Msg::Hold(Box::new(Msg::CopyEntry(3))));
        let _ = app.update(Msg::Touch(pressed(touch::Finger(2), Point::new(200.0, 500.0))));
        long_press(&mut app);
        finger(&mut app, lifted, 100.0, 300.0);
        let _ = app.update(Msg::Touch(lifted(touch::Finger(2), Point::new(200.0, 500.0))));
        // Nor is it kept for the next touch.
        finger(&mut app, pressed, 100.0, 300.0);
        long_press(&mut app);
        assert!(copied().is_empty());
    }

    #[test]
    fn a_field_is_scrolled_into_view_by_as_little_as_needed() {
        use iced::Rectangle;
        let viewport = Rectangle { x: 0.0, y: 50.0, width: 400.0, height: 200.0 };
        let field = |y| Rectangle { x: 16.0, y, width: 300.0, height: 40.0 };
        // In view: no scroll.
        assert_eq!(reveal(viewport, 0.0, field(100.0)), 0.0);
        // Under the keyboard: up until its bottom is in view.
        assert_eq!(reveal(viewport, 0.0, field(300.0)), 300.0 + 40.0 - (50.0 + 200.0 - REVEAL_MARGIN));
        assert_eq!(reveal(viewport, 100.0, field(400.0)), 440.0 - 100.0 - 242.0);
        // Scrolled past: back until its top is in view.
        assert_eq!(reveal(viewport, 200.0, field(150.0)), 150.0 - 200.0 - (50.0 + REVEAL_MARGIN));
        // Taller than what is in view: its top.
        let tall = Rectangle { height: 400.0, ..field(300.0) };
        assert_eq!(reveal(viewport, 0.0, tall), 300.0 - (50.0 + REVEAL_MARGIN));
    }
}
