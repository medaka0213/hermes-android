//! The window: conversations on the left, the open conversation on the right.
//!
//! Only the rows in view and about one screen either side are built; rows outside become two spacers
//! sized from measured (or, until measured, estimated) heights. The list is anchored to the bottom,
//! so older pages are prepended without moving what is on screen.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use iced::widget::{
    Column, button, column, container, markdown, operation, row, scrollable, sensor, space, text, text_input,
};
use iced::{Element, Fill, Font, Size, Subscription, Task, Theme, window};
use serde_json::json;

use crate::cache::{HistoryCache, MarkdownCache, Thread};
use crate::gateway::{self, Decode, Event, Handle, Reply};
use crate::metrics::{Open, Record, Recorder};
use crate::net::{Auth, Endpoint};
use crate::transcript::{self, Entry, Page, Role, SessionRow, Work};

const HISTORY_BUDGET: usize = 8 << 20;
const HISTORY_THREADS: usize = 12;
const MARKDOWN_BUDGET: usize = 2 << 20;
const MARKDOWN_ITEMS: usize = 400;
const LIST_LIMIT: u64 = 80;
const OPEN_TIMEOUT: Duration = Duration::from_secs(15);
const TOOL_PREVIEW_LINES: usize = 40;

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
}

#[derive(Debug, Clone, PartialEq)]
enum Phase {
    SignIn,
    Connecting,
    Online,
    Offline(String),
}

/// Why a call was made, so its reply lands in the right place.
enum Call {
    Sessions,
    /// The newest page of `session`; `carry` is work from newer tool-only pages already read.
    Latest { session: String, skips: u32, carry: Work, refresh: bool },
    Older { session: String, skips: u32, carry: Work },
}

struct BenchRun {
    done: u32,
    next: usize,
    seq: u64,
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
    open_seq: u64,
    awaiting_draw: bool,
    last_record: Option<Record>,
    recorder: Recorder,
    bench: Option<BenchRun>,
    started: Instant,
    list_pending_draw: bool,
    startup_reported: bool,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Gateway(Event),
    UrlChanged(String),
    UserChanged(String),
    PasswordChanged(String),
    SignIn,
    Reconnect,
    Select(String),
    LoadOlder,
    Scrolled(scrollable::Viewport),
    Measured(i64, Size),
    ToggleWork(i64),
    Frame,
    Link,
    BenchNext,
    BenchTimeout(u64),
}

fn scroller_id() -> iced::widget::Id {
    iced::widget::Id::new("thread")
}

impl App {
    pub fn new(opts: Options, started: Instant) -> (Self, Task<Msg>) {
        let mut app = Self {
            url_input: opts.url.clone().unwrap_or_default(),
            user_input: opts.user.clone().unwrap_or_default(),
            password_input: String::new(),
            phase: Phase::SignIn,
            connection: None,
            generation: 0,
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
            awaiting_draw: false,
            last_record: None,
            recorder: Recorder::new(opts.metrics.clone()),
            bench: None,
            started,
            list_pending_draw: false,
            startup_reported: false,
            opts,
        };
        if app.opts.token_file.is_some() && app.opts.url.is_some() {
            app.connect_with_token();
        }
        (app, Task::none())
    }

    pub fn title(&self) -> String {
        match &self.thread {
            Some(t) if !t.title.is_empty() => format!("{} — Hermes Desktop Lite", t.title),
            _ => "Hermes Desktop Lite".into(),
        }
    }

    pub fn theme(&self) -> Theme {
        if self.opts.dark { Theme::Dark } else { Theme::Light }
    }

    fn connect(&mut self, endpoint: Endpoint, auth: Auth) {
        self.generation += 1;
        self.gateway = None;
        self.calls.clear();
        self.phase = Phase::Connecting;
        self.connection = Some(gateway::Connection {
            generation: self.generation,
            endpoint,
            auth: Arc::new(Mutex::new(Some(auth))),
        });
    }

    fn connect_with_token(&mut self) {
        let endpoint = match Endpoint::parse(&self.url_input) {
            Ok(e) => e,
            Err(reason) => {
                self.phase = Phase::Offline(reason);
                return;
            }
        };
        let Some(path) = self.opts.token_file.clone() else { return };
        // Read at each connect: a rotated token is picked up, and it is not held between connections.
        match std::fs::read_to_string(&path) {
            Ok(token) if !token.trim().is_empty() => self.connect(endpoint, Auth::Token(token.trim().to_string())),
            _ => self.phase = Phase::Offline("トークンファイルを読めませんでした".into()),
        }
    }

    pub fn subscription(&self) -> Subscription<Msg> {
        let mut subs = Vec::new();
        if let Some(connection) = &self.connection {
            subs.push(gateway::subscription(connection.clone()).map(Msg::Gateway));
        }
        // Frame events only while a first draw is being timed: an idle window wakes for nothing.
        if self.awaiting_draw || self.list_pending_draw {
            subs.push(window::frames().map(|_| Msg::Frame));
        }
        Subscription::batch(subs)
    }

    fn call(&mut self, method: &'static str, params: serde_json::Value, decode: Decode, purpose: Call) -> bool {
        let Some(handle) = &self.gateway else { return false };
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

    pub fn update(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::UrlChanged(v) => self.url_input = v,
            Msg::UserChanged(v) => self.user_input = v,
            Msg::PasswordChanged(v) => self.password_input = v,
            Msg::SignIn => {
                let endpoint = match Endpoint::parse(&self.url_input) {
                    Ok(e) => e,
                    Err(reason) => {
                        self.phase = Phase::Offline(reason);
                        return Task::none();
                    }
                };
                let password = std::mem::take(&mut self.password_input);
                if self.user_input.trim().is_empty() || password.is_empty() {
                    self.phase = Phase::Offline("ユーザー名とパスワードを入力してください".into());
                    return Task::none();
                }
                self.connect(endpoint, Auth::Password { user: self.user_input.trim().to_string(), password });
            }
            Msg::Reconnect => {
                if self.opts.token_file.is_some() {
                    self.connect_with_token();
                } else {
                    self.phase = Phase::SignIn;
                    self.connection = None;
                }
            }
            Msg::Gateway(event) => return self.on_gateway(event),
            Msg::Select(id) => return self.select(id),
            Msg::LoadOlder => self.load_older(),
            Msg::Scrolled(viewport) => {
                // Anchored to the bottom, the scrollable's own offset counts from the bottom edge.
                self.window = ViewWindow {
                    from_bottom: viewport.absolute_offset().y,
                    from_top: viewport.absolute_offset_reversed().y,
                    height: viewport.bounds().height,
                    width: viewport.bounds().width,
                };
                if self.window.from_top < self.window.height * 0.5 {
                    self.load_older();
                }
                self.prepare_markdown();
            }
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
            Msg::Link => {}
            Msg::BenchNext => return self.bench_next(),
            Msg::BenchTimeout(seq) => {
                if self.bench.as_ref().is_some_and(|b| b.seq == seq) && self.awaiting_or_opening() {
                    if let Some(open) = self.timing.take() {
                        self.recorder.push(Record::finish(&open, None));
                    }
                    self.awaiting_draw = false;
                    return self.bench_advance();
                }
            }
        }
        Task::none()
    }

    fn awaiting_or_opening(&self) -> bool {
        self.awaiting_draw || self.opening
    }

    fn on_gateway(&mut self, event: Event) -> Task<Msg> {
        match event {
            Event::Connected(handle) => {
                self.recorder.note(&format!(
                    "connected socket_ms={:.1}",
                    self.started.elapsed().as_secs_f64() * 1000.0
                ));
                self.gateway = Some(handle);
                self.phase = Phase::Online;
                self.list_error = None;
                // `scope` defaults to the conversations running now; the saved ones are what a reader opens.
                self.call("session.list", json!({"scope": "stored", "limit": LIST_LIMIT, "picker": true}), Decode::Sessions, Call::Sessions);
                if let Some(id) = self.selected.clone() {
                    // Back after a drop: read the newest page again.
                    self.opening = self.thread.is_none();
                    self.read_page(&id, None, Call::Latest { session: id.clone(), skips: transcript::TOOL_ONLY_SKIPS, carry: Work::default(), refresh: self.thread.is_some() });
                }
            }
            Event::Disconnected(reason) => {
                self.recorder.note(&format!("disconnected reason={reason}"));
                self.gateway = None;
                self.calls.clear();
                self.opening = false;
                self.older_pending = false;
                self.phase = Phase::Offline(reason);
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
            (Call::Sessions, Reply::Sessions(rows)) => {
                let first = self.sessions.is_empty();
                self.sessions = rows;
                if first && !self.startup_reported {
                    self.list_pending_draw = true;
                }
                if self.opts.bench.is_some() && self.bench.is_none() {
                    self.bench = Some(BenchRun { done: 0, next: 0, seq: 0 });
                    return Task::perform(tokio::time::sleep(Duration::from_millis(500)), |_| Msg::BenchNext);
                }
            }
            (Call::Sessions, Reply::Failed(reason)) => self.list_error = Some(reason),
            (Call::Latest { session, .. } | Call::Older { session, .. }, _) if self.selected.as_deref() != Some(&session) => {}
            (Call::Latest { session, refresh, .. }, Reply::Transcript(page)) if page.session_id != session => {
                self.opening = false;
                if !refresh {
                    self.open_error = Some("別の会話の履歴が届きました".into());
                }
            }
            (Call::Older { session, .. }, Reply::Transcript(page)) if page.session_id != session => self.older_pending = false,
            (Call::Latest { session, skips, mut carry, refresh }, Reply::Transcript(page)) => {
                if let Some(open) = self.timing.as_mut().filter(|_| !refresh) {
                    open.pages += 1;
                    open.rows += page.rows;
                    open.frame_bytes += page.frame_bytes;
                }
                // A page of tool traces is not an empty conversation: read on, a bounded number of times.
                if page.entries.is_empty() && skips > 0 && page.next_cursor.is_some() {
                    let mut earlier = page.trailing.clone();
                    earlier.calls.append(&mut carry.calls);
                    let cursor = page.next_cursor.clone();
                    self.read_page(&session, cursor.as_deref(), Call::Latest { session: session.clone(), skips: skips - 1, carry: earlier, refresh });
                    return Task::none();
                }
                if refresh {
                    let unchanged = self.thread.as_ref().is_some_and(|t| t.newest_key() == page.entries.last().map(|e| e.key));
                    if unchanged {
                        return Task::none();
                    }
                }
                if let Some(open) = &mut self.timing {
                    open.received = Some(received);
                    open.decoded = Some(decoded);
                }
                return self.show_latest(*page, carry);
            }
            (Call::Latest { refresh, .. }, Reply::Failed(reason)) => {
                self.opening = false;
                if !refresh {
                    self.open_error = Some(reason);
                }
            }
            (Call::Older { session, skips, mut carry }, Reply::Transcript(page)) => {
                if page.reset {
                    // The rows under the cursor changed shape; start again from the newest page.
                    self.older_pending = false;
                    if let Some(t) = &mut self.thread {
                        t.cursor = None;
                    }
                    self.read_page(&session, None, Call::Latest { session: session.clone(), skips: transcript::TOOL_ONLY_SKIPS, carry: Work::default(), refresh: true });
                    return Task::none();
                }
                let mut earlier = page.trailing.clone();
                earlier.calls.append(&mut carry.calls);
                if page.entries.is_empty() && skips > 0 && page.next_cursor.is_some() {
                    let cursor = page.next_cursor.clone();
                    self.read_page(&session, cursor.as_deref(), Call::Older { session: session.clone(), skips: skips - 1, carry: earlier });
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

    fn select(&mut self, id: String) -> Task<Msg> {
        if self.selected.as_deref() == Some(&id) && self.thread.is_some() {
            return Task::none();
        }
        if let Some(previous) = self.thread.take() {
            self.history.put(previous);
        }
        self.expanded.clear();
        self.open_error = None;
        self.older_pending = false;
        self.selected = Some(id.clone());
        self.open_seq += 1;
        let title = self.sessions.iter().find(|s| s.id == id).map(|s| s.title.clone()).unwrap_or_default();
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
            self.read_page(&id, None, Call::Latest { session: id.clone(), skips: transcript::TOOL_ONLY_SKIPS, carry: Work::default(), refresh: true });
        } else {
            self.timing = Some(Open::new(&id, false));
            self.thread = Some(Thread { session_id: id.clone(), title, ..Thread::default() });
            self.thread.as_mut().unwrap().entries.clear();
            self.opening = true;
            if !self.read_page(&id, None, Call::Latest { session: id.clone(), skips: transcript::TOOL_ONLY_SKIPS, carry: Work::default(), refresh: false }) {
                self.opening = false;
                self.open_error = Some("Gateway に接続していません".into());
            }
        }
        let watchdog = if self.bench.is_some() {
            let seq = self.bump_bench_seq();
            Task::perform(tokio::time::sleep(OPEN_TIMEOUT), move |_| Msg::BenchTimeout(seq))
        } else {
            Task::none()
        };
        Task::batch([snap, watchdog])
    }

    fn bump_bench_seq(&mut self) -> u64 {
        let bench = self.bench.as_mut().expect("bench");
        bench.seq += 1;
        bench.seq
    }

    fn add_markdown(&mut self, session: &str, page_markdown: Vec<(i64, Vec<markdown::Item>)>, entries: &[Entry]) {
        for (key, items) in page_markdown {
            let size = entries.iter().find(|e| e.key == key).map_or(0, |e| e.text.len());
            self.md.insert(session, key, items, size);
        }
    }

    fn show_latest(&mut self, page: Page, carry: Work) -> Task<Msg> {
        let Some(session) = self.selected.clone() else { return Task::none() };
        let mut entries = page.entries;
        let mut trailing = page.trailing;
        trailing.calls.extend(carry.calls);
        if !trailing.is_empty() {
            // Tools ran after the last reply (a turn with no answer yet): show them as their own row.
            entries.push(Entry { key: i64::MIN + entries.len() as i64, role: Role::Assistant, text: String::new(), work: Some(trailing) });
        }
        self.add_markdown(&session, page.markdown, &entries);
        let title = self.thread.as_ref().map(|t| t.title.clone()).unwrap_or_default();
        let heights = self.thread.take().map(|t| t.heights).unwrap_or_default();
        self.thread = Some(Thread { session_id: session, title, entries, cursor: page.next_cursor, heights });
        self.opening = false;
        self.prepare_markdown();
        if let Some(open) = &mut self.timing {
            if open.applied.is_none() {
                open.applied = Some(Instant::now());
                self.awaiting_draw = true;
            }
        }
        self.fill_screen();
        operation::snap_to(scroller_id(), scrollable::RelativeOffset::START)
    }

    /// A newest page that is mostly tool output can leave the screen half empty, and an unscrolled list
    /// never reports reaching its top: read older pages until the rows are taller than the screen.
    fn fill_screen(&mut self) {
        let Some(thread) = &self.thread else { return };
        let width = self.window.width;
        let total: f32 = thread
            .entries
            .iter()
            .map(|e| thread.heights.get(&e.key).copied().unwrap_or_else(|| estimate(e, width)))
            .sum();
        if total < self.window.height * 1.5 {
            self.load_older();
        }
    }

    fn prepend(&mut self, page: Page, earlier: Work) {
        let Some(session) = self.selected.clone() else { return };
        let mut entries = page.entries;
        self.add_markdown(&session, page.markdown, &entries);
        let Some(thread) = &mut self.thread else { return };
        if !earlier.is_empty() {
            match thread.entries.first_mut() {
                // The first reply shown continues a turn whose earlier calls came with this page.
                Some(first) if first.role == Role::Assistant => first.work.get_or_insert_with(Work::default).prepend(earlier),
                _ => entries.push(Entry { key: i64::MIN / 2 - thread.entries.len() as i64, role: Role::Assistant, text: String::new(), work: Some(earlier) }),
            }
        }
        entries.append(&mut thread.entries);
        thread.entries = entries;
        thread.cursor = page.next_cursor;
        self.prepare_markdown();
        self.fill_screen();
    }

    fn load_older(&mut self) {
        if self.older_pending || self.opening {
            return;
        }
        let Some(thread) = &self.thread else { return };
        let Some(cursor) = thread.cursor.clone() else { return };
        let session = thread.session_id.clone();
        if self.read_page(&session, Some(&cursor), Call::Older { session: session.clone(), skips: transcript::MANUAL_TOOL_SKIPS, carry: Work::default() }) {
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
        if self.bench.is_some() {
            return self.bench_advance();
        }
        Task::none()
    }

    fn bench_advance(&mut self) -> Task<Msg> {
        let Some(bench) = &mut self.bench else { return Task::none() };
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
        }
        self.select(id)
    }

    /// Parses Markdown for the rows about to be built, so `view` only reads the cache.
    fn prepare_markdown(&mut self) {
        let Some(thread) = &self.thread else { return };
        let (first, end, _, _) = visible_range(thread, &self.window);
        let wanted: Vec<(i64, String)> = thread.entries[first..end]
            .iter()
            .filter(|e| e.is_markdown())
            .map(|e| (e.key, e.text.clone()))
            .collect();
        let session = thread.session_id.clone();
        for (key, source) in wanted {
            if !self.md.touch(&session, key) {
                let items = markdown::parse(&source).collect();
                self.md.insert(&session, key, items, source.len());
            }
        }
    }

    pub fn view(&self) -> Element<'_, Msg> {
        let main: Element<'_, Msg> = match &self.phase {
            Phase::SignIn => self.sign_in(None),
            Phase::Offline(reason) if self.opts.token_file.is_none() && self.gateway.is_none() && self.sessions.is_empty() => {
                self.sign_in(Some(reason))
            }
            _ => row![self.sidebar(), self.thread_view()].height(Fill).into(),
        };
        main
    }

    fn sign_in<'a>(&'a self, error: Option<&'a str>) -> Element<'a, Msg> {
        let mut form = column![
            text("Hermes Desktop Lite").size(24),
            text("Webapp のサーバー URL とアカウントでサインインします。パスワードは保存しません。").size(13).style(text::secondary),
            text_input("https://hermes.example.com", &self.url_input).on_input(Msg::UrlChanged).padding(8),
            text_input("ユーザー名", &self.user_input).on_input(Msg::UserChanged).padding(8),
            text_input("パスワード", &self.password_input).on_input(Msg::PasswordChanged).on_submit(Msg::SignIn).secure(true).padding(8),
            button(text("サインイン")).on_press(Msg::SignIn).padding([8, 16]),
        ]
        .spacing(12)
        .max_width(420);
        if let Some(error) = error {
            form = form.push(text(error).style(text::danger));
        }
        container(form).center(Fill).into()
    }

    fn sidebar(&self) -> Element<'_, Msg> {
        let status: Element<'_, Msg> = match &self.phase {
            Phase::Online => text(format!("接続中 · {} 件", self.sessions.len())).size(12).style(text::secondary).into(),
            Phase::Connecting => text("接続しています…").size(12).style(text::secondary).into(),
            Phase::Offline(reason) => column![
                text(reason.as_str()).size(12).style(text::danger),
                button(text("再接続").size(12)).on_press(Msg::Reconnect).padding([4, 10]),
            ]
            .spacing(6)
            .into(),
            Phase::SignIn => space::horizontal().into(),
        };
        let mut list = Column::new().spacing(2);
        for session in &self.sessions {
            let selected = self.selected.as_deref() == Some(session.id.as_str());
            let title = if session.title.is_empty() { session.preview.as_str() } else { session.title.as_str() };
            let label = column![
                text(transcript::truncate(title, 120)).size(14),
                text(format!("{} 件", session.messages)).size(11).style(text::secondary),
            ]
            .spacing(2);
            list = list.push(
                button(label)
                    .width(Fill)
                    .padding([6, 10])
                    .style(if selected { button::secondary } else { button::text })
                    .on_press(Msg::Select(session.id.clone())),
            );
        }
        if let Some(error) = &self.list_error {
            list = list.push(text(error.as_str()).size(12).style(text::danger));
        }
        let footer: Element<'_, Msg> = match &self.last_record {
            Some(r) => text(format!(
                "前回の表示: {:.0} ms（{}・取得 {:.0} ms）",
                r.draw_ms,
                if r.cached { "キャッシュ" } else { "取得" },
                r.fetch_ms
            ))
            .size(11)
            .style(text::secondary)
            .into(),
            None => space::horizontal().into(),
        };
        container(column![status, scrollable(list).height(Fill), footer].spacing(8).padding(10))
            .width(300)
            .height(Fill)
            .style(container::rounded_box)
            .into()
    }

    fn thread_view(&self) -> Element<'_, Msg> {
        let Some(thread) = &self.thread else {
            return container(text("左の一覧から会話を選んでください").style(text::secondary)).center(Fill).into();
        };
        if let Some(error) = &self.open_error {
            return container(text(error.as_str()).style(text::danger)).center(Fill).into();
        }
        if thread.entries.is_empty() {
            let note = if self.opening { "読み込み中…" } else { "表示できるメッセージがありません" };
            return container(text(note).style(text::secondary)).center(Fill).into();
        }
        let (first, end, above, below) = visible_range(thread, &self.window);
        let mut items = Column::new().width(Fill);
        if thread.cursor.is_some() {
            let label = if self.older_pending { "読み込み中…" } else { "以前のメッセージを表示" };
            items = items.push(
                container(button(text(label).size(13)).style(button::text).on_press_maybe((!self.older_pending).then_some(Msg::LoadOlder)))
                    .center_x(Fill)
                    .padding(6),
            );
        }
        items = items.push(space::vertical().height(above));
        for entry in &thread.entries[first..end] {
            let key = entry.key;
            items = items.push(
                sensor(self.entry_view(&thread.session_id, entry))
                    .key(key)
                    .on_show(move |size| Msg::Measured(key, size))
                    .on_resize(move |size| Msg::Measured(key, size)),
            );
        }
        items = items.push(space::vertical().height(below));
        let header = container(text(if thread.title.is_empty() { thread.session_id.as_str() } else { thread.title.as_str() }).size(16))
            .padding([10, 16]);
        column![
            header,
            scrollable(items).id(scroller_id()).anchor_bottom().on_scroll(Msg::Scrolled).height(Fill).width(Fill),
        ]
        .width(Fill)
        .into()
    }

    fn entry_view<'a>(&'a self, session: &str, entry: &'a Entry) -> Element<'a, Msg> {
        let body: Element<'a, Msg> = match entry.role {
            Role::User => container(
                container(text(entry.text.as_str()).size(15)).padding([8, 12]).style(container::rounded_box).max_width(620),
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
                        Some(items) => markdown::view(items, markdown::Settings::with_text_size(15, &self.theme())).map(|_| Msg::Link),
                        None => text(entry.text.as_str()).size(15).into(),
                    };
                    parts = parts.push(content);
                }
                parts.into()
            }
            Role::Notice => text(entry.text.as_str()).size(13).style(text::secondary).into(),
            Role::Error => text(entry.text.as_str()).size(14).style(text::danger).into(),
        };
        container(body).padding([8, 16]).width(Fill).into()
    }

    fn work_view<'a>(&'a self, key: i64, work: &'a Work) -> Element<'a, Msg> {
        let open = self.expanded.contains(&key);
        let toggle = button(text(format!("{} ツール {} 件", if open { "▾" } else { "▸" }, work.calls.len())).size(12))
            .style(button::text)
            .padding([2, 4])
            .on_press(Msg::ToggleWork(key));
        if !open {
            return toggle.into();
        }
        // Built only when opened: a long chain of large outputs costs nothing until then.
        let mut calls = Column::new().spacing(8);
        for call in &work.calls {
            let preview: String = call.output.lines().take(TOOL_PREVIEW_LINES).collect::<Vec<_>>().join("\n");
            let more = if call.output_bytes > call.output.len() || call.output.lines().count() > TOOL_PREVIEW_LINES {
                format!("\n…（全 {} バイト）", call.output_bytes)
            } else {
                String::new()
            };
            calls = calls.push(
                column![
                    text(call.name.as_str()).size(12),
                    text(call.args.as_str()).size(11).font(Font::MONOSPACE).style(text::secondary),
                    container(text(preview + &more).size(11).font(Font::MONOSPACE)).padding(6).width(Fill).style(container::bordered_box),
                ]
                .spacing(2),
            );
        }
        column![toggle, calls].spacing(6).into()
    }
}

/// Rough height before a row is measured: wrapped lines at the current width.
fn estimate(entry: &Entry, width: f32) -> f32 {
    let columns = ((width - 64.0) / 8.0).max(16.0);
    let lines: f32 = entry
        .text
        .lines()
        .map(|line| {
            let cells: usize = line.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum();
            (cells as f32 / columns).ceil().max(1.0)
        })
        .sum();
    let work = if entry.work.is_some() { 30.0 } else { 0.0 };
    16.0 + work + lines.max(1.0) * 22.0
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
            t.entries.push(Entry { key: k as i64, role: Role::User, text: "x".into(), work: None });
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

    #[test]
    fn unmeasured_rows_get_an_estimate_that_grows_with_text() {
        let short = Entry { key: 1, role: Role::Assistant, text: "a".into(), work: None };
        let long = Entry { key: 2, role: Role::Assistant, text: "あ".repeat(400), work: None };
        assert!(estimate(&long, 800.0) > estimate(&short, 800.0) * 3.0);
    }
}
