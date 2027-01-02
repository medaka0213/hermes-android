//! The list of conversations: kept in step with the Gateway, searched and filtered, and what can
//! be done with one of them (rename, pin, archive, delete).
//!
//! The Gateway says when the list changes (`sessions.changed`). What the conversations in it are
//! doing is not part of that, so it is asked for again every [`POLL`] while the list is on screen.

use std::time::{SystemTime, UNIX_EPOCH};

use iced::widget::{Column, column, container, row, scrollable, space, text, text_input};
use serde_json::Value;

use hermes_core::live::Live;
use hermes_core::transcript::{self, Activity, CronJob};
use hermes_core::watch::plain;

use super::*;

/// How often what the listed conversations are doing is asked again.
pub(super) const POLL: Duration = Duration::from_secs(10);
/// Bytes of a title and of the last reply shown in a row.
const TITLE_BYTES: usize = 120;
const REPLY_BYTES: usize = 90;
/// Runs read for one cron job at a time.
const CRON_RUN_LIMIT: usize = 30;
/// Non-cron conversations read per page from `GET /api/sessions` (server max is 100).
const CHAT_PAGE_LIMIT: usize = 100;
/// Room beside what scrolls for the scroll bar, which iced draws over it.
const BAR: f32 = 14.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    All,
    /// A turn is running, or waits for the reader.
    Active,
    Pinned,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Chats,
    /// The runs of scheduled jobs, by job.
    Cron,
}

#[derive(Debug, Clone)]
pub enum ListMsg {
    Tab(Tab),
    /// Shows one cron job's runs; none for the list of jobs.
    Job(Option<String>),
    Search(String),
    /// The search has stood still: the Gateway is asked too, about what is not listed here.
    Find(u64),
    /// Search again, after it failed.
    FindAgain,
    /// Reads the conversations after the last ones read.
    Older,
    Filter(Filter),
    /// The right button on this conversation, and where in the window.
    Menu(String),
    MenuAt(Point),
    CloseMenu,
    /// Something of the menu's, done with its conversation.
    From(String, Box<ListMsg>),
    /// Shows what can be done with this conversation.
    Open(String),
    Close,
    Rename,
    Title(String),
    SaveTitle,
    Pin(bool),
    Archive,
    Delete,
    ConfirmDelete,
    Poll,
    /// Shows another profile's conversations; none for the default.
    Profile(Option<String>),
    Projects,
    Project(Membership),
}

/// Which project a conversation is in.
#[derive(Debug, Clone, PartialEq)]
pub enum Membership {
    Assigned(String),
    /// In none, whatever folder it works in.
    Detached,
    /// The one its folder belongs to.
    Auto,
}

impl Membership {
    fn wire(&self) -> Value {
        match self {
            Self::Assigned(project) => json!({"state": "assigned", "project_id": project}),
            Self::Detached => json!({"state": "detached"}),
            Self::Auto => json!({"state": "auto"}),
        }
    }
}

/// What `session.mutate` is asked to change.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Mutation {
    Rename(String),
    Pin(bool),
    Archive,
    Delete,
    /// A conversation of this one up to the row given.
    Branch(i64),
    /// This row, which the reader said, and everything after it taken back. Only as long as the
    /// conversation is at the generation the reader saw.
    Rewind { row: i64, generation: u64 },
    /// The conversation's history summarised to free its context.
    Compress,
    /// `token`: the Gateway asked first, and this is the yes to it.
    Model { model: String, provider: String, token: Option<String> },
    Project(Membership),
}

impl Mutation {
    fn request(&self) -> (&'static str, Value) {
        match self {
            Self::Rename(title) => ("rename", json!({"title": title})),
            Self::Pin(pinned) => ("sidebar", json!({"pinned": pinned})),
            Self::Archive => ("archive", json!({"archived": true})),
            Self::Delete => ("delete", json!({})),
            Self::Branch(row) => ("branch", json!({"through_message_id": row})),
            Self::Rewind { row, .. } => ("rewind", json!({"target_message_id": row})),
            Self::Compress => ("compress", json!({})),
            Self::Model { model, provider, token } => {
                let mut payload = json!({"model": model});
                if !provider.is_empty() {
                    payload["provider"] = json!(provider);
                }
                if let Some(token) = token {
                    payload["confirm"] = json!(token);
                }
                ("model", payload)
            }
            Self::Project(membership) => ("sidebar", json!({"project_membership": membership.wire()})),
        }
    }

    fn failed(&self, reason: &str) -> String {
        if reason == "session_busy" {
            return match self {
                Self::Branch(_) => "実行中の会話は分岐できません。返信が終わってから、もう一度試してください。".into(),
                Self::Rewind { .. } => "実行中の会話は取り消せません。返信が終わってから、もう一度試してください。".into(),
                Self::Compress => "実行中の会話は圧縮できません。返信が終わってから、もう一度試してください。".into(),
                Self::Model { .. } => "実行中の会話のモデルは変更できません。返信が終わってから、もう一度試してください。".into(),
                _ => "実行中の会話は削除できません。停止してから、もう一度試してください。".into(),
            };
        }
        let what = match self {
            Self::Rename(_) => "名前を変更できませんでした",
            Self::Pin(_) => "ピン留めを変更できませんでした",
            Self::Archive => "アーカイブできませんでした",
            Self::Delete => "削除できませんでした",
            Self::Branch(_) => "分岐できませんでした",
            Self::Rewind { .. } => "取り消せませんでした",
            Self::Compress => "圧縮できませんでした",
            Self::Model { .. } => "モデルを変更できませんでした",
            Self::Project(_) => "プロジェクトを移動できませんでした",
        };
        format!("{what}（{}）", say(reason))
    }
}

/// The step of the actions shown.
#[derive(Debug, Clone, PartialEq)]
enum Step {
    Choose,
    Rename(String),
    Delete,
    /// The projects to move to, once listed: their ids and names.
    Projects(Option<Vec<(String, String)>>),
}

/// The conversation whose actions are shown instead of the list.
#[derive(Debug)]
struct Acting {
    session: String,
    step: Step,
    /// A change is on its way.
    busy: bool,
    notice: Option<String>,
    /// A change that leaves the list as it was says that it was made.
    done: Option<&'static str>,
}

/// What the Gateway found for a search.
#[derive(Debug, Default)]
struct Found {
    /// Which search it is.
    query: String,
    rows: Vec<SessionRow>,
    /// Where those after these begin; none when there are no more.
    older: Option<String>,
    /// The list changed while a search was on its way: it is made once more.
    stale: bool,
    /// The search that last failed, and why.
    failed: Option<(String, String)>,
}

/// Non-cron conversations read from `GET /api/sessions?order=recent&exclude_sources=cron`.
/// `session.list` mixes cron runs into its 80-row window, so frequent cron runs crowd out older
/// conversations; this feed keeps them independent, as the official desktop app does.
#[derive(Debug, Default)]
pub(super) struct StoredChats {
    rows: Vec<SessionRow>,
    /// Next offset to read if the server holds more non-cron conversations.
    next_offset: Option<usize>,
    /// Furthest server offset (`offset + step`) loaded so far, independent of client-side filtering.
    fetched_offset: usize,
    /// At least one page was read for the current server and profile.
    loaded: bool,
    /// A request is on its way.
    pending: bool,
    /// The list changed while a request was on its way: page 0 is read again when it lands.
    stale: bool,
    /// When refreshing from page 0 after the reader had loaded further pages, accumulate the
    /// refreshed pages here until revalidation reaches the previously loaded length (or the end),
    /// then swap atomically so the scrollable content never shrinks mid-refresh.
    recheck: Option<(Vec<SessionRow>, usize)>,
    /// Which `List::requested` generation last asked for page 0.
    pub requested: u64,
}

#[derive(Default)]
pub(super) struct List {
    query: String,
    filter: Filter,
    /// What the resident conversations are doing, as last asked.
    activities: HashMap<String, Activity>,
    /// They were read since connecting.
    activities_read: bool,
    /// The list changed while it was being read: it is read once more.
    pub stale: bool,
    /// List reads sent, counted.
    pub requested: u64,
    /// Made here and not listed yet: the Gateway lists a conversation after its first prompt.
    pub fresh: Option<String>,
    acting: Option<Acting>,
    tab: Tab,
    /// The cron job whose runs are shown.
    job: Option<String>,
    /// The jobs as last read; none before the first read.
    jobs: Option<Vec<CronJob>>,
    jobs_error: Option<String>,
    /// Each cron job's runs, as the Gateway's run history lists them (`local-<hash>` runs too).
    runs: HashMap<String, Vec<SessionRow>>,
    /// Remember cron IDs across history and search refreshes. A search can identify a run
    /// without naming its job, in which case the value stays None until a history names it.
    run_jobs: HashMap<String, Option<String>>,
    /// Jobs whose run history is on its way.
    runs_pending: HashSet<String>,
    /// Jobs whose run history could not be read.
    runs_failed: HashSet<String>,
    /// A cron run opened from elsewhere, whose job the run history has yet to name.
    reveal: Option<String>,
    /// Where the conversations after the ones listed begin; none when there are no more.
    pub older: Option<String>,
    /// More than the first page was read: what is after it stays when the list is read again.
    pub deep: bool,
    /// Counts the searches typed, for the one that stands still.
    searches: u64,
    /// What the Gateway found for a search.
    found: Found,
    /// Non-cron conversations read from the dashboard REST API (`/api/sessions?exclude_sources=cron`).
    pub chats: StoredChats,
    /// Current scroll offset of the list viewport, for skipping off-screen rows.
    pub scroll_y: f32,
    /// The conversation right-clicked, and where the menu of it is, once that is told.
    menu: Option<(String, Option<Point>)>,
}

impl List {
    /// Nothing of another server's conversations.
    pub fn forget_server(&mut self) {
        *self = Self { query: std::mem::take(&mut self.query), filter: self.filter, ..Self::default() };
    }

    /// What a conversation is doing was told by the conversation itself.
    pub fn told(&mut self, session: &str, activity: Activity) {
        self.activities.insert(session.to_string(), activity);
    }

    /// Nothing is kept out of the list of conversations, so its end is where the next ones go.
    pub fn shows_all(&self) -> bool {
        self.tab == Tab::Chats && self.filter == Filter::All && self.query.trim().is_empty()
    }

    pub fn cancel_chats(&mut self) {
        self.chats.pending = false;
        self.chats.stale = false;
        self.chats.recheck = None;
    }

    pub fn disconnected(&mut self) {
        self.menu = None;
        self.activities_read = false;
        self.activities.clear();
        self.stale = false;
        self.cancel_chats();
        if let Some(acting) = self.acting.as_mut().filter(|a| a.busy) {
            acting.busy = false;
            acting.notice = Some("接続が切れました。変更されたかどうかは、一覧で確認してください。".into());
        }
    }
}

/// How far down a page of the list reaches. A pinned one may stand out of its order.
pub(super) fn oldest(rows: &[SessionRow]) -> Option<f64> {
    rows.iter().filter(|r| !r.pinned).map(|r| r.last_active).min_by(f64::total_cmp)
}

/// Under which heading of the list a conversation is.
fn section(row: &SessionRow, now: f64) -> &'static str {
    if row.pinned {
        return "ピン留め";
    }
    match clock::days_ago(row.last_active, now) {
        Some(days) if days <= 0 => "今日",
        Some(1) => "昨日",
        Some(2..=6) => "過去 7 日",
        Some(7..=29) => "過去 30 日",
        _ => "それ以前",
    }
}

/// How large a conversation's menu is.
const MENU: Size = Size::new(200.0, 6.0 * 32.0 + 10.0);
/// How long a search stands still before the Gateway is asked.
const SEARCH_PAUSE: Duration = Duration::from_millis(300);

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// How long before `now` something happened, in words; nothing for an unknown time.
fn ago(then: f64, now: f64) -> String {
    if then <= 0.0 {
        return String::new();
    }
    let seconds = (now - then).max(0.0) as u64;
    let (unit, name) = match seconds {
        0..=59 => return "たった今".into(),
        60..=3_599 => (60, "分前"),
        3_600..=86_399 => (3_600, "時間前"),
        86_400..=604_799 => (86_400, "日前"),
        604_800..=2_591_999 => (604_800, "週間前"),
        2_592_000..=31_535_999 => (2_592_000, "か月前"),
        _ => (31_536_000, "年前"),
    };
    format!("{}{name}", seconds / unit)
}

/// The first of a text, on one line.
fn one_line(value: &str, max: usize) -> String {
    let joined = value.split_whitespace().collect::<Vec<_>>().join(" ");
    transcript::truncate(&joined, max).to_string()
}

pub(super) fn name_of(row: &SessionRow) -> String {
    let title = if row.title.is_empty() { &row.preview } else { &row.title };
    let title = one_line(title, TITLE_BYTES);
    if title.is_empty() { chat::UNTITLED.to_string() } else { title }
}

/// Adds the rows not there yet.
fn add_new(rows: &mut Vec<SessionRow>, more: Vec<SessionRow>) {
    for row in more {
        if !rows.iter().any(|r| r.id == row.id) {
            rows.push(row);
        }
    }
}

impl App {
    /// Whether the list is what the reader can see.
    pub(super) fn list_visible(&self) -> bool {
        !self.signing_in() && !(self.narrow() && self.thread_in_front())
    }

    /// Whether what the conversations are doing is worth asking for. A phone app out of sight
    /// asks nothing; a desktop window stays in view while another one has the focus.
    pub(super) fn polling(&self) -> bool {
        self.phase == Phase::Online && (self.list_visible() || self.announcing()) && (self.focused || !self.opts.touch)
    }

    /// Some conversation was made, changed or removed, here or elsewhere. Out of sight (another
    /// pane in front, or a phone app behind others), the list is read when it comes back.
    pub(super) fn list_changed(&mut self) {
        if self.list_visible() && (self.focused || !self.opts.touch) {
            self.read_list();
        } else {
            self.list.stale = true;
        }
    }

    /// The actions of a conversation that left the list go with it.
    pub(super) fn drop_actions_of_the_gone(&mut self) {
        let gone = self.list.acting.as_ref().is_some_and(|a| !a.busy && self.listed_row(&a.session).is_none());
        if gone {
            self.list.acting = None;
        }
    }

    /// The list is on screen: reads what changed while it was not, or asks what is going on.
    pub(super) fn catch_up_list(&mut self) {
        if self.list.tab == Tab::Cron {
            self.read_jobs();
        }
        if self.list.stale {
            self.read_list();
        } else {
            self.read_activities();
        }
    }

    /// Reads the jobs and their runs again while the cron tab is the one shown.
    pub(super) fn refresh_cron(&mut self) {
        if self.list.tab == Tab::Cron {
            self.read_jobs();
        }
    }

    /// The scheduled jobs, for the cron tab.
    pub(super) fn read_jobs(&mut self) {
        if self.calls.values().any(|c| matches!(c, Call::Jobs)) {
            return;
        }
        self.call("cron.manage", json!({"action": "list", "include_disabled": true}), Decode::Value, Call::Jobs);
    }

    pub(super) fn on_jobs(&mut self, reply: Reply) -> Task<Msg> {
        const UNREADABLE: &str = "cron ジョブの一覧を読めませんでした。";
        let jobs = match reply {
            Reply::Value(result) => transcript::cron_jobs(&result),
            _ => None,
        };
        let Some(jobs) = jobs else {
            self.list.jobs_error = Some(UNREADABLE.into());
            return Task::none();
        };
        let reads: Vec<Task<Msg>> = jobs.iter().map(|job| self.read_runs(&job.id)).collect();
        (self.list.jobs, self.list.jobs_error) = (Some(jobs), None);
        Task::batch(reads)
    }

    /// A job's run history, from the dashboard API. It names the job of every run, which an opaque
    /// `local-<hash>` conversation id does not.
    pub(super) fn read_runs(&mut self, job: &str) -> Task<Msg> {
        if job.is_empty() || !self.list.runs_pending.insert(job.to_string()) {
            return Task::none();
        }
        let Some((endpoint, auth)) = self.media_source() else {
            self.list.runs_pending.remove(job);
            return Task::none();
        };
        let mut target = format!("/api/cron/jobs/{}/runs?limit={CRON_RUN_LIMIT}", net::encode_query(job));
        if let Some(profile) = self.profiles.chosen.as_ref().filter(|p| !p.is_empty()) {
            target.push_str(&format!("&profile={}", net::encode_query(profile)));
        }
        let asked = job.to_string();
        let epoch = self.image_epoch;
        let sent = self.marks.stamp();
        Task::perform(async move { net::api_json(&endpoint, &auth, &target).await }, move |result| {
            Msg::CronRuns { job: asked.clone(), result, epoch, sent }
        })
    }

    /// A run history read now (the tests').
    #[cfg(test)]
    pub(super) fn on_cron_runs(&mut self, job: String, result: Result<Value, String>) {
        let sent = self.marks.stamp();
        self.on_cron_runs_sent(job, result, sent);
    }

    /// A run history was read; `sent` is the marks' stamp when it was asked for.
    pub(super) fn on_cron_runs_sent(&mut self, job: String, result: Result<Value, String>, sent: u64) {
        self.list.runs_pending.remove(&job);
        let runs = match result {
            Ok(value) => transcript::cron_runs(&value),
            Err(_) => None,
        };
        let Some(runs) = runs else {
            self.list.runs_failed.insert(job);
            return;
        };
        self.list.runs_failed.remove(&job);
        for run in &runs {
            self.list.run_jobs.insert(run.id.clone(), Some(job.clone()));
        }
        // The listed rows are the list read's to note (a cached row would use up what the read in
        // flight is owed); the runs only this history names are noted here.
        let apart: Vec<SessionRow> = runs.iter().filter(|r| !self.sessions.iter().any(|s| s.id == r.id)).cloned().collect();
        self.list.runs.insert(job.clone(), runs);
        let named = self.list.reveal.as_deref().is_some_and(|id| self.list.runs.get(&job).is_some_and(|runs| runs.iter().any(|r| r.id == id)));
        if named {
            self.list.reveal = None;
            self.list.tab = Tab::Cron;
            self.list.job = Some(job);
            self.list.acting = None;
        }
        // The runs the history names are read and checked like the listed conversations.
        self.marks.listed_apart(&apart, sent);
        self.check_more();
    }

    /// A run opened before the list was read waits for the list. If the list holds it as a cron
    /// run, it belongs under the cron jobs (under the unknown job until a history names it);
    /// otherwise it is a conversation.
    pub(super) fn settle_reveal(&mut self) {
        let Some(id) = self.list.reveal.clone() else { return };
        let Some(row) = self.sessions.iter().find(|s| s.id == id) else { return };
        if self.is_cron_run(row) {
            self.list.tab = Tab::Cron;
            if let Some(job) = self.run_job(row) {
                self.list.job = Some(job.to_owned());
                self.list.reveal = None;
            } else {
                self.list.job.get_or_insert_with(String::new);
            }
        } else {
            self.list.tab = Tab::Chats;
            self.list.reveal = None;
        }
    }

    /// A new conversation starts among the conversations, not under the cron jobs.
    pub(super) fn show_chats(&mut self) {
        self.list.tab = Tab::Chats;
        self.list.reveal = None;
    }

    fn remember_cron_matches(&mut self, rows: &[SessionRow]) {
        for row in rows.iter().filter(|row| row.is_cron()) {
            let known = self.list.run_jobs.entry(row.id.clone()).or_default();
            if known.is_none() {
                *known = row.cron_job().map(str::to_owned);
            }
        }
    }

    fn run_job<'a>(&'a self, row: &'a SessionRow) -> Option<&'a str> {
        row.cron_job().or_else(|| self.list.run_jobs.get(&row.id).and_then(Option::as_deref))
    }

    /// A cron run: its own source says so, or a run history named the job it belongs to (and the
    /// name is kept). Such a row is kept out of the conversations even when session.list does not
    /// mark it as cron.
    pub(super) fn is_cron_run(&self, row: &SessionRow) -> bool {
        row.is_cron() || self.list.run_jobs.contains_key(&row.id)
    }

    pub(super) fn has_loaded_chats(&self) -> bool {
        self.list.chats.loaded
    }

    pub(super) fn read_older_chats(&mut self) -> Task<Msg> {
        match self.list.chats.next_offset {
            Some(offset) => self.read_chats(offset),
            None => Task::none(),
        }
    }

    /// Non-cron conversations from the dashboard REST API (`/api/sessions?exclude_sources=cron`).
    /// Keeps the Chats tab populated even when frequent cron runs fill `session.list`'s 80-row window.
    pub(super) fn read_chats(&mut self, offset: usize) -> Task<Msg> {
        if self.list.chats.pending {
            if offset == 0 {
                self.list.chats.stale = true;
            }
            return Task::none();
        }
        let Some((endpoint, auth)) = self.media_source() else {
            return Task::none();
        };
        self.list.chats.pending = true;
        if offset == 0 {
            self.list.chats.stale = false;
            self.list.chats.recheck = None;
            self.list.chats.requested = self.list.requested;
        }
        let mut target = format!("/api/sessions?order=recent&exclude_sources=cron&limit={CHAT_PAGE_LIMIT}&offset={offset}");
        if let Some(profile) = self.profiles.chosen.as_ref().filter(|p| !p.is_empty()) {
            target.push_str(&format!("&profile={}", net::encode_query(profile)));
        }
        let epoch = self.image_epoch;
        let generation = self.generation;
        let sent = self.marks.stamp();
        Task::perform(async move { net::api_json(&endpoint, &auth, &target).await }, move |result| {
            Msg::StoredChats { offset, result, epoch, generation, sent }
        })
    }

    pub(super) fn on_stored_chats(&mut self, offset: usize, result: Result<Value, String>, sent: u64) -> Task<Msg> {
        self.list.chats.pending = false;
        let parsed = result.ok().and_then(|value| transcript::stored_sessions(&value));
        let mut continue_at: Option<usize> = None;
        if let Some((mut rows, step, total)) = parsed {
            let step = step.min(CHAT_PAGE_LIMIT);
            rows.retain(|r| !self.is_cron_run(r));
            let apart: Vec<SessionRow> = rows.iter().filter(|r| !self.sessions.iter().any(|s| s.id == r.id)).cloned().collect();
            // Do not create the marks scope before the first WebSocket list baselines all rows
            // (including cron runs). Once the scope exists, only rows strictly older than the
            // WebSocket window (or on offset > 0) are baselined as already-old; newer rows remain
            // eligible to be marked unread by `listed_apart`.
            if self.marks.has_scope() {
                let floor = oldest(&self.sessions);
                let older_only: Vec<SessionRow> = apart
                    .iter()
                    .filter(|r| offset > 0 || floor.is_some_and(|f| r.last_active <= f))
                    .cloned()
                    .collect();
                self.marks.listed_below(&older_only);
                self.marks.listed_apart(&apart, sent);
            }
            let reached = offset + step;
            let next = match total {
                Some(total) if reached < total && step > 0 => Some(reached),
                _ => None,
            };
            if offset == 0 {
                let prev_depth = if self.list.chats.loaded { self.list.chats.fetched_offset } else { 0 };
                if prev_depth > CHAT_PAGE_LIMIT {
                    if let Some(next_off) = next {
                        self.list.chats.recheck = Some((rows, prev_depth));
                        continue_at = Some(next_off);
                    } else {
                        self.list.chats.rows = rows;
                        self.list.chats.next_offset = None;
                        self.list.chats.fetched_offset = reached;
                    }
                } else {
                    self.list.chats.rows = rows;
                    self.list.chats.next_offset = next;
                    self.list.chats.fetched_offset = reached;
                }
            } else if let Some((mut staged, until_offset)) = self.list.chats.recheck.take() {
                add_new(&mut staged, rows);
                match next {
                    Some(next_off) if next_off < until_offset => {
                        self.list.chats.recheck = Some((staged, until_offset));
                        continue_at = Some(next_off);
                    }
                    next => {
                        self.list.chats.rows = staged;
                        self.list.chats.next_offset = next;
                        self.list.chats.fetched_offset = reached;
                    }
                }
            } else {
                add_new(&mut self.list.chats.rows, rows);
                self.list.chats.next_offset = next;
                self.list.chats.fetched_offset = self.list.chats.fetched_offset.max(reached);
            }
            self.list.chats.loaded = true;
            self.settle_reveal();
            self.check_more();
            self.drop_actions_of_the_gone();
        } else {
            self.list.chats.recheck = None;
        }
        if self.phase != Phase::Online {
            self.list.cancel_chats();
            return Task::none();
        }
        if self.list.chats.stale {
            return self.read_chats(0);
        }
        if let Some(next_off) = continue_at {
            return self.read_chats(next_off);
        }
        Task::none()
    }

    /// Non-cron conversations to show in the Chats tab: `self.sessions` (live/recent WS rows,
    /// carrying `last_reply` and unsaved drafts) merged with `self.list.chats.rows` (from
    /// `GET /api/sessions?exclude_sources=cron`), each once (`self.sessions` wins).
    fn chat_rows(&self) -> Vec<&SessionRow> {
        let mut seen: HashSet<&str> = HashSet::new();
        let mut unsaved: Vec<&SessionRow> = Vec::new();
        let mut saved: Vec<&SessionRow> = Vec::new();
        for row in self.sessions.iter().filter(|r| !self.is_cron_run(r)) {
            if seen.insert(&row.id) {
                if self.unsaved(row) {
                    unsaved.push(row);
                } else {
                    saved.push(row);
                }
            }
        }
        for row in self.list.chats.rows.iter().filter(|r| !self.is_cron_run(r)) {
            if seen.insert(&row.id) {
                saved.push(row);
            }
        }
        saved.sort_by(|a, b| b.last_active.total_cmp(&a.last_active));
        unsaved.extend(saved);
        unsaved
    }

    /// The listed conversation with this id, among the conversations or a cron job's runs.
    pub(super) fn listed_row(&self, id: &str) -> Option<&SessionRow> {
        self.sessions.iter().find(|s| s.id == id)
            .or_else(|| self.list.chats.rows.iter().find(|s| s.id == id))
            .or_else(|| self.list.runs.values().flatten().find(|s| s.id == id))
            .or_else(|| self.list.found.rows.iter().find(|s| s.id == id))
    }

    fn current_matches(&self) -> &[SessionRow] {
        if self.found_now() { &self.list.found.rows } else { &[] }
    }

    fn listed_cron_runs(&self) -> impl Iterator<Item = &SessionRow> {
        self.sessions.iter().chain(&self.list.chats.rows).chain(self.current_matches()).filter(|s| self.is_cron_run(s))
    }

    /// Every cron run the list knows of: from the run histories and from session.list, each once.
    fn cron_run_rows(&self) -> Vec<&SessionRow> {
        let mut seen: HashSet<&str> = HashSet::new();
        let mut rows: Vec<&SessionRow> = Vec::new();
        for run in self.list.runs.values().flatten() {
            if seen.insert(&run.id) {
                rows.push(self.sessions.iter().find(|s| s.id == run.id).unwrap_or(run));
            }
        }
        for row in self.listed_cron_runs() {
            if seen.insert(&row.id) {
                rows.push(row);
            }
        }
        rows
    }

    /// A conversation is opened (here, or from a notification): the list behind it is the one it
    /// belongs to, so that going back lands on its job, or on the conversations.
    pub(super) fn reveal_in_list(&mut self, id: &str) {
        // A reveal waiting for an earlier conversation does not apply to this one.
        self.list.reveal = None;
        let job = self.listed_row(id).and_then(SessionRow::cron_job)
            .or_else(|| transcript::cron_job_of(id))
            .map(str::to_string)
            .or_else(|| self.list.run_jobs.get(id).cloned().flatten());
        if let Some(job) = job {
            (self.list.tab, self.list.job) = (Tab::Cron, Some(job));
        } else if let Some(row) = self.listed_row(id) {
            if self.is_cron_run(row) {
                // Its job is known only once the run histories name it. Until then the open
                // detail stays under the "ジョブ不明" group, which is the way back.
                self.list.tab = Tab::Cron;
                self.list.job = Some(String::new());
                self.list.reveal = Some(id.to_string());
            } else {
                self.list.tab = Tab::Chats;
            }
        } else {
            // Not in the list yet (a notification at connect, before the list is read). Its job
            // is named when the run histories arrive, so the reveal waits for them.
            self.list.job = Some(String::new());
            self.list.reveal = Some(id.to_string());
        }
        if self.list.tab == Tab::Cron || self.list.reveal.is_some() {
            self.read_jobs();
        }
    }

    /// The rows the read marks and the failure checks go by: the listed conversations, non-cron
    /// conversations only `/api/sessions` names, and the cron runs only a job's run history names,
    /// each once (a listed row wins).
    pub(super) fn tracked_rows(&self) -> Vec<SessionRow> {
        let mut rows = self.sessions.clone();
        rows.extend(self.chats_only_rows());
        rows.extend(self.history_only_rows());
        rows
    }

    /// Non-cron conversations that only `/api/sessions` names (pushed out of `session.list` by cron runs).
    pub(super) fn chats_only_rows(&self) -> Vec<SessionRow> {
        let listed: HashSet<&str> = self.sessions.iter().map(|s| s.id.as_str()).collect();
        self.list
            .chats
            .rows
            .iter()
            .filter(|r| !listed.contains(r.id.as_str()) && !self.is_cron_run(r))
            .cloned()
            .collect()
    }

    /// The cron runs that only a job's run history names, as last read, each once.
    pub(super) fn history_only_rows(&self) -> Vec<SessionRow> {
        let listed: HashSet<&str> = self.sessions.iter().map(|s| s.id.as_str()).collect();
        let mut added: HashSet<&str> = HashSet::new();
        let mut rows = Vec::new();
        for run in self.list.runs.values().flatten() {
            if !listed.contains(run.id.as_str()) && added.insert(run.id.as_str()) {
                rows.push(run.clone());
            }
        }
        rows
    }

    pub(super) fn read_activities(&mut self) {
        if !self.calls.values().any(|c| matches!(c, Call::Activities)) {
            self.call("session.active_list", json!({}), Decode::Value, Call::Activities);
        }
    }

    pub(super) fn on_activities(&mut self, reply: Reply) {
        // One that could not be read leaves what was known.
        if let Reply::Value(result) = reply {
            if let Some(activities) = transcript::activities(&result) {
                let before = std::mem::replace(&mut self.list.activities, activities.clone());
                // The first reading tells what is, not what changed.
                if std::mem::replace(&mut self.list.activities_read, true) {
                    self.announce_changes(&before, &activities);
                }
            }
        }
    }

    /// What a listed conversation is doing. One subscribed to says so itself, at once.
    fn activity(&self, row: &SessionRow) -> Activity {
        let subscribed: Option<&Live> =
            self.chat.live.as_ref().filter(|l| l.session_id == row.id).or_else(|| self.chat.parked(&row.id));
        match subscribed {
            Some(live) if live.waiting() => Activity::Waiting,
            Some(live) if live.running => Activity::Working,
            Some(_) => Activity::Idle,
            None => self.list.activities.get(&row.id).copied().unwrap_or(if row.running { Activity::Working } else { Activity::Idle }),
        }
    }

    /// The rows to show: those the search and the filter keep, the pinned ones first.
    fn listed(&self) -> Vec<&SessionRow> {
        let query = self.list.query.trim().to_lowercase();
        // What the Gateway found is not looked through again: it also looks where a row does not say.
        let found = self.current_matches();
        let chats = self.chat_rows();
        let kept = chats.iter().copied().filter(|row| query.is_empty() || row.matches(&query) || found.iter().any(|f| f.id == row.id));
        let found = found.iter().filter(|row| !chats.iter().any(|s| s.id == row.id));
        let mut rows: Vec<&SessionRow> = kept
            .chain(found)
            .filter(|row| !self.is_cron_run(row))
            .filter(|row| match self.list.filter {
                Filter::All => true,
                Filter::Active => self.activity(row) != Activity::Idle,
                Filter::Pinned => row.pinned,
            })
            .collect();
        if !query.is_empty() {
            rows.sort_by(|a, b| b.last_active.total_cmp(&a.last_active));
        }
        // Stable: within each half the order stays.
        rows.sort_by_key(|row| !row.pinned);
        rows
    }

    /// Shows the list again instead of the actions. True if they were shown.
    pub(super) fn close_actions(&mut self) -> bool {
        self.list.acting.take().is_some()
    }

    pub(super) fn list_update(&mut self, msg: ListMsg) -> Task<Msg> {
        match msg {
            ListMsg::Tab(tab) => {
                self.list.tab = tab;
                self.list.reveal = None;
                match tab {
                    Tab::Cron => self.read_jobs(),
                    Tab::Chats => self.find(),
                }
                self.list.acting = None;
                return self.restore(Some(Scroller::List));
            }
            ListMsg::Job(job) => {
                self.list.job = job;
                self.list.reveal = None;
                self.list.acting = None;
                return self.restore(Some(Scroller::List));
            }
            ListMsg::Search(query) => {
                self.list.query = query;
                self.list.searches += 1;
                let search = self.list.searches;
                if !self.list.query.trim().is_empty() && self.gateway.is_some() {
                    let pause = async { tokio::time::sleep(SEARCH_PAUSE).await };
                    return Task::perform(pause, move |()| Msg::List(ListMsg::Find(search)));
                }
            }
            ListMsg::Find(search) => {
                if search == self.list.searches {
                    self.find();
                }
            }
            ListMsg::FindAgain => self.find(),
            ListMsg::Older if self.found_now() => self.find_older(),
            ListMsg::Older if self.list.chats.loaded => {
                if let Some(offset) = self.list.chats.next_offset {
                    return self.read_chats(offset);
                }
            }
            ListMsg::Older => self.read_older_list(),
            ListMsg::Menu(session) => {
                if self.gateway.is_some() && self.listed_row(&session).is_some() {
                    self.list.menu = Some((session, None));
                }
            }
            // Told of every right press on the list: it is this conversation's if one was just named.
            ListMsg::MenuAt(at) => {
                if let Some((_, place @ None)) = &mut self.list.menu {
                    *place = Some(at);
                } else {
                    self.list.menu = None;
                }
            }
            ListMsg::CloseMenu => self.list.menu = None,
            ListMsg::From(session, msg) => {
                self.list.menu = None;
                let _ = self.list_update(ListMsg::Open(session));
                return self.list_update(*msg);
            }
            ListMsg::Filter(filter) => self.list.filter = filter,
            ListMsg::Open(session) => {
                if self.gateway.is_some() && self.listed_row(&session).is_some() {
                    self.fling = None;
                    self.list.acting = Some(Acting { session, step: Step::Choose, busy: false, notice: None, done: None });
                }
            }
            ListMsg::Close => {
                if self.close_actions() {
                    return self.restore(Some(Scroller::List));
                }
            }
            ListMsg::Rename => {
                let Some(session) = self.list.acting.as_ref().map(|a| a.session.clone()) else { return Task::none() };
                // From the whole stored title: what a label shows may be cut short.
                let title = self
                    .listed_row(&session)
                    .map(|s| if s.title.is_empty() { name_of(s) } else { s.title.clone() })
                    .unwrap_or_default();
                let Some(acting) = self.list.acting.as_mut() else { return Task::none() };
                acting.step = Step::Rename(title);
                acting.notice = None;
                // By touch the keyboard comes when the field is tapped.
                if !self.opts.touch {
                    return operation::focus(rename_id());
                }
            }
            ListMsg::Title(title) => {
                if let Some(Acting { step: Step::Rename(typed), .. }) = self.list.acting.as_mut() {
                    *typed = title;
                }
            }
            ListMsg::SaveTitle => {
                if let Some(Acting { step: Step::Rename(title), .. }) = &self.list.acting {
                    let title = title.trim().to_string();
                    if !title.is_empty() {
                        self.act(Mutation::Rename(title));
                    }
                }
            }
            ListMsg::Pin(pinned) => self.act(Mutation::Pin(pinned)),
            ListMsg::Archive => self.act(Mutation::Archive),
            ListMsg::Delete => {
                if let Some(acting) = self.list.acting.as_mut() {
                    acting.step = Step::Delete;
                    acting.notice = None;
                }
            }
            ListMsg::ConfirmDelete => {
                if self.list.acting.as_ref().is_some_and(|a| a.step == Step::Delete) {
                    self.act(Mutation::Delete);
                }
            }
            ListMsg::Poll => {
                // The Gateway does not say when another profile's list changes: it is read.
                if self.profiles.chosen.is_some() {
                    self.list.stale = true;
                }
                self.catch_up_list();
            }
            ListMsg::Profile(name) => return self.switch_profile(name),
            ListMsg::Projects => {
                if let Some(acting) = self.list.acting.as_mut().filter(|a| !a.busy) {
                    let session = acting.session.clone();
                    (acting.step, acting.notice, acting.done) = (Step::Projects(None), None, None);
                    self.call("projects.list", json!({}), Decode::Value, Call::Projects { session });
                }
            }
            ListMsg::Project(membership) => self.act(Mutation::Project(membership)),
        }
        Task::none()
    }

    /// What is typed in the search, as the Gateway is asked for it.
    fn searched(&self) -> String {
        self.list.query.trim().to_lowercase()
    }

    /// The Gateway answered the search that is typed.
    fn found_now(&self) -> bool {
        let query = self.searched();
        !query.is_empty() && self.list.found.query == query
    }

    /// What is typed in the search is being looked for.
    fn finding(&self) -> bool {
        let typed = self.searched();
        self.calls.values().any(|c| matches!(c, Call::Find { query, .. } | Call::FindOlder { query } if *query == typed))
    }

    /// Has the Gateway look for what is typed in the search, if anything is: as far down as it was
    /// read before.
    pub(super) fn find(&mut self) {
        let query = self.searched();
        if query.is_empty() || self.list.tab != Tab::Chats {
            return;
        }
        if self.finding() {
            self.list.found.stale = true;
            return;
        }
        self.list.found.stale = false;
        let until = if self.found_now() { self.list.found.rows.len() } else { 0 };
        self.ask_find(None, Call::Find { query, cursor: None, read: Vec::new(), until });
    }

    /// Asks for what was found after the last ones read, unless a search is on its way.
    fn find_older(&mut self) {
        let Some(cursor) = self.list.found.older.clone().filter(|_| !self.finding()) else { return };
        self.ask_find(Some(cursor), Call::FindOlder { query: self.searched() });
    }

    fn ask_find(&mut self, cursor: Option<String>, call: Call) {
        let asked: String = self.searched().chars().take(200).collect();
        let mut params = json!({"scope": "stored", "limit": LIST_LIMIT, "picker": true, "query": asked});
        if let Some(cursor) = cursor {
            params["cursor"] = json!(cursor);
        }
        self.call("session.list", params, Decode::SessionPage, call);
    }

    /// Asks for the conversations after the last ones read, unless they are on their way.
    pub(super) fn read_older_list(&mut self) {
        if self.reading_older_list() {
            return;
        }
        let Some(cursor) = self.list.older.clone() else { return };
        let params = json!({"scope": "stored", "limit": LIST_LIMIT, "picker": true, "cursor": cursor});
        self.call("session.list", params, Decode::SessionPage, Call::OlderSessions);
    }

    fn reading_older_list(&self) -> bool {
        self.calls.values().any(|c| matches!(c, Call::OlderSessions))
    }

    pub(super) fn on_older_list(&mut self, reply: Reply) {
        match reply {
            Reply::SessionPage(rows, next) => {
                // The same place again would be read for ever.
                self.list.older = next.filter(|next| Some(next) != self.list.older.as_ref());
                self.list.deep = true;
                self.marks.listed_below(&rows);
                for row in rows {
                    if !self.sessions.iter().any(|s| s.id == row.id) {
                        self.sessions.push(row);
                    }
                }
                self.sessions.sort_by(|a, b| b.last_active.total_cmp(&a.last_active));
                self.settle_reveal();
                self.check_unread();
            }
            Reply::Failed(reason) => {
                // A place no longer known: the list is read from its start, and goes on from there.
                self.list.deep = false;
                self.list.older = None;
                self.read_list();
                self.list_error = Some(format!("続きを読み込めませんでした（{}）", say(&reason)));
            }
            _ => {}
        }
    }

    /// Reads again what is listed after the first page, a page at a time: what is no longer there
    /// goes. `seen` was read by now, down to `above`.
    pub(super) fn recheck_list(&mut self, cursor: String, above: f64, seen: HashSet<String>) {
        let params = json!({"scope": "stored", "limit": LIST_LIMIT, "picker": true, "cursor": cursor});
        let read = self.list.requested;
        self.call("session.list", params, Decode::SessionPage, Call::Recheck { read, cursor, above, seen });
    }

    pub(super) fn on_rechecked(&mut self, read: u64, cursor: String, above: f64, mut seen: HashSet<String>, reply: Reply) {
        // One that could not be read leaves what was known; a newer read of the list checks anew.
        let Reply::SessionPage(rows, next) = reply else { return };
        if read != self.list.requested || next.as_ref() == Some(&cursor) {
            return;
        }
        let floor = if next.is_some() { oldest(&rows).unwrap_or(above) } else { f64::NEG_INFINITY };
        self.marks.listed_below(&rows);
        for row in rows {
            // One seen already moved down meanwhile, or was just told of by the first page.
            if !seen.insert(row.id.clone()) {
                continue;
            }
            match self.sessions.iter_mut().find(|s| s.id == row.id) {
                Some(known) if row.last_active >= known.last_active => *known = row,
                Some(_) => {}
                None => self.sessions.push(row),
            }
        }
        let mut sessions = std::mem::take(&mut self.sessions);
        sessions.retain(|s| seen.contains(&s.id) || self.unsaved(s) || s.last_active > above || s.last_active <= floor);
        sessions.sort_by(|a, b| b.last_active.total_cmp(&a.last_active));
        let more = sessions.iter().any(|s| s.last_active <= floor && !seen.contains(&s.id) && !self.unsaved(s));
        self.sessions = sessions;
        match next {
            Some(next) if more => self.recheck_list(next, floor, seen),
            // The page being read goes on from where it was asked for.
            _ if self.reading_older_list() => {}
            next => self.list.older = next,
        }
        self.settle_reveal();
        self.check_unread();
        self.drop_actions_of_the_gone();
    }

    /// What the Gateway found. Where it could not look, only what is listed is searched, which is
    /// said.
    pub(super) fn on_found(&mut self, query: String, cursor: Option<String>, mut read: Vec<SessionRow>, until: usize, reply: Reply) {
        if self.searched() != query {
            return;
        }
        match reply {
            Reply::SessionPage(rows, next) => {
                add_new(&mut read, rows);
                // The same place again would be read for ever.
                let next = next.filter(|next| Some(next) != cursor.as_ref());
                if next.is_some() && read.len() < until {
                    return self.ask_find(next.clone(), Call::Find { query, cursor: next, read, until });
                }
                let stale = self.list.found.stale;
                self.remember_cron_matches(&read);
                self.list.found = Found { query, rows: read, older: next, stale, failed: None };
            }
            Reply::Failed(reason) => self.list.found.failed = Some((query, say(&reason))),
            _ => {}
        }
        if self.list.found.stale {
            self.find();
        }
    }

    pub(super) fn on_found_older(&mut self, query: String, reply: Reply) {
        match reply {
            // Another search was answered since: these go on from what is no longer kept.
            _ if self.list.found.query != query => {}
            Reply::SessionPage(rows, next) => {
                self.remember_cron_matches(&rows);
                let found = &mut self.list.found;
                add_new(&mut found.rows, rows);
                found.older = next.filter(|next| Some(next) != found.older.as_ref());
            }
            Reply::Failed(reason) => {
                // A place no longer known: the search is made from its start.
                self.list.found.older = None;
                self.list.found.stale = true;
                self.list_error = Some(format!("続きを読み込めませんでした（{}）", say(&reason)));
            }
            _ => {}
        }
        if self.list.found.stale && self.searched() == query {
            self.find();
        }
    }

    /// Why the Gateway could not look for what is typed.
    fn search_failed(&self) -> Option<&str> {
        let (query, reason) = self.list.found.failed.as_ref()?;
        (*query == self.searched()).then_some(reason.as_str())
    }

    pub(super) fn close_menu(&mut self) -> bool {
        self.list.menu.take().is_some()
    }

    /// The conversation above (`by` -1) or below the one shown, as the list has them.
    pub(super) fn select_beside(&mut self, by: isize) -> Task<Msg> {
        let shown: Vec<String> = self.listed().into_iter().map(|row| row.id.clone()).collect();
        let at = self.selected.as_ref().and_then(|id| shown.iter().position(|s| s == id));
        let next = match at {
            Some(at) => at.checked_add_signed(by),
            None => Some(0),
        };
        match next.and_then(|at| shown.into_iter().nth(at)) {
            Some(id) => self.select(id),
            None => Task::none(),
        }
    }

    /// How wide the list is beside the conversation.
    pub(super) fn sidebar_width(&self) -> f32 {
        // Whatever it was dragged to, the conversation keeps its room in a small window.
        self.settings.sidebar.min(self.width * 0.6).max(SIDEBAR_MIN)
    }

    /// The menu of the conversation right-clicked, where it was.
    pub(super) fn menu_view(&self) -> Element<'_, Msg> {
        let shown = self.list.menu.as_ref().and_then(|(id, at)| Some((self.listed_row(id)?, (*at)?)));
        let Some((session, at)) = shown else { return Column::new().into() };
        let item = |label: &'static str, msg: Msg| {
            let style = |theme: &Theme, status| {
                let palette = theme.extended_palette();
                let over = matches!(status, button::Status::Hovered | button::Status::Pressed);
                button::Style {
                    background: over.then(|| palette.background.strong.color.into()),
                    text_color: palette.background.base.text,
                    border: iced::border::rounded(4),
                    ..button::Style::default()
                }
            };
            button(container(text(label).size(14)).align_y(iced::alignment::Vertical::Center).height(Fill))
                .style(style)
                .padding([0, 10])
                .width(Fill)
                .height(32)
                .on_press(msg)
        };
        let act = |msg| Msg::List(ListMsg::From(session.id.clone(), Box::new(msg)));
        let menu = column![
            item("開く", Msg::Select(session.id.clone())),
            item("名前を変更", act(ListMsg::Rename)),
            item(if session.pinned { "ピン留めを解除" } else { "先頭にピン留め" }, act(ListMsg::Pin(!session.pinned))),
            item("プロジェクトへ移動", act(ListMsg::Projects)),
            item("アーカイブ", act(ListMsg::Archive)),
            item("削除…", act(ListMsg::Delete)),
        ];
        let menu = container(menu).padding(5).width(MENU.width).height(MENU.height).style(container::bordered_box);
        // Kept inside the window.
        let left = at.x.min(self.width - MENU.width - 4.0).max(0.0);
        let top = at.y.min(self.height - MENU.height - 4.0).max(0.0);
        let placed = container(iced::widget::opaque(menu)).padding(Padding { left, top, ..Padding::ZERO }).width(Fill).height(Fill);
        let close = Msg::List(ListMsg::CloseMenu);
        mouse_area(placed).on_press(close.clone()).on_right_press(close).into()
    }

    /// The projects asked for, for the conversation whose actions are shown.
    pub(super) fn on_projects(&mut self, session: &str, reply: Reply) {
        let Some(acting) = self.list.acting.as_mut().filter(|a| a.session == session) else { return };
        let Step::Projects(listed) = &mut acting.step else { return };
        let projects = match &reply {
            Reply::Value(result) => result.get("projects").and_then(Value::as_array),
            _ => None,
        };
        let Some(projects) = projects else {
            acting.notice = Some("プロジェクトの一覧を読めませんでした".into());
            *listed = Some(Vec::new());
            return;
        };
        let open = projects.iter().filter(|p| p.get("archived").and_then(Value::as_bool) != Some(true));
        let named = open.filter_map(|p| Some((p.get("id")?.as_str()?.to_string(), p.get("name")?.as_str()?.to_string())));
        *listed = Some(named.collect());
    }

    /// Makes the change to the conversation whose actions are shown.
    fn act(&mut self, change: Mutation) {
        let Some(acting) = self.list.acting.as_ref().filter(|a| !a.busy) else { return };
        let session = acting.session.clone();
        // A listed row carries no revision: the first try learns it from the refusal. A delete is
        // fenced on the execution generation too.
        let generation = (change == Mutation::Delete).then_some(0);
        if self.mutate(session, change, 0, generation, false) {
            if let Some(acting) = self.list.acting.as_mut() {
                acting.busy = true;
                acting.notice = None;
                acting.done = None;
            }
        }
    }

    pub(super) fn mutate(&mut self, session: String, change: Mutation, revision: u64, generation: Option<u64>, again: bool) -> bool {
        let (operation, payload) = change.request();
        let request_id = self.chat.new_id();
        let mut params = json!({"session_id": session, "request_id": request_id, "expected_revision": revision,
                                "operation": operation, "payload": payload});
        if let Some(generation) = generation {
            params["expected_generation"] = json!(generation);
        }
        let profile = self.profiles.chosen.clone();
        self.call("session.mutate", params, Decode::Mutation, Call::Mutate { session, change, again, profile })
    }

    pub(super) fn on_mutated(&mut self, session: String, change: Mutation, again: bool, profile: Option<String>, reply: Reply) -> Task<Msg> {
        let reason = match reply {
            // Sent for the profile left: not sent again to the one shown.
            Reply::Stale { .. } if !again && profile != self.profiles.chosen => "プロフィールを切り替えたため、変更は送り直しませんでした".to_string(),
            // Something ran there since the reader asked: more would go than was agreed to.
            Reply::Stale { generation: now, .. } if matches!(change, Mutation::Rewind { generation, .. } if generation != now) => {
                if let Some(live) = self.chat.live.as_mut().filter(|l| l.session_id == session) {
                    live.execution_generation = i64::try_from(now).unwrap_or(live.execution_generation);
                }
                if self.selected.as_deref() == Some(session.as_str()) {
                    self.read_latest(&session, Fetch::Refresh);
                }
                message::WENT_ON.to_string()
            }
            Reply::Stale { revision, generation } if !again => {
                let generation = matches!(change, Mutation::Delete | Mutation::Branch(_) | Mutation::Rewind { .. } | Mutation::Compress | Mutation::Model { .. }).then_some(generation);
                if self.mutate(session.clone(), change.clone(), revision, generation, true) {
                    return Task::none();
                }
                "接続していません".to_string()
            }
            Reply::Stale { .. } => "ほかの画面で変更されました".to_string(),
            Reply::Failed(reason) => reason,
            Reply::Value(result) => return self.applied(&session, change, &result),
            _ => "応答を読み取れませんでした".to_string(),
        };
        let text = change.failed(&reason);
        if matches!(change, Mutation::Model { .. }) {
            self.model_refused(&session, text);
        } else if matches!(change, Mutation::Branch(_) | Mutation::Rewind { .. } | Mutation::Compress) {
            self.note(&session, text);
        } else {
            // The panel shows the reason only while it is up: it was closed, or its conversation left
            // the list, so the reason goes where the list shows its errors.
            let up = self.listed_row(&session).is_some();
            match self.list.acting.as_mut().filter(|a| a.session == session) {
                Some(acting) if up => {
                    acting.busy = false;
                    acting.notice = Some(text);
                }
                acting => {
                    if let Some(acting) = acting {
                        acting.busy = false;
                    }
                    self.list_error = Some(text);
                }
            }
        }
        Task::none()
    }

    /// The Gateway made the change: the list says so at once, and is read again.
    fn applied(&mut self, session: &str, change: Mutation, result: &Value) -> Task<Msg> {
        match change {
            Mutation::Model { model, provider, token } => {
                self.on_model_set(session, model, provider, token, result);
                return Task::none();
            }
            Mutation::Compress => {
                self.read_list();
                if self.selected.as_deref() == Some(session) {
                    self.chat.notice = Some("会話を圧縮しました".into());
                    self.read_latest(session, Fetch::Refresh);
                }
                return Task::none();
            }
            Mutation::Rewind { row, .. } => {
                self.read_list();
                return self.rewound(session, row);
            }
            Mutation::Branch(_) => {
                self.read_list();
                let branch = result.get("branched_session_id").and_then(Value::as_str).filter(|id| !id.is_empty());
                return match branch {
                    // Opened only for whoever is still on the conversation it came from.
                    Some(branch) if self.selected.as_deref() == Some(session) => self.select(branch.to_string()),
                    Some(_) => Task::none(),
                    None => {
                        self.note(session, change.failed("分岐した会話が分かりません"));
                        Task::none()
                    }
                };
            }
            Mutation::Rename(title) => {
                if let Some(row) = self.sessions.iter_mut().find(|s| s.id == session) {
                    row.title.clone_from(&title);
                }
                let staged = self.list.chats.recheck.iter_mut().flat_map(|(rows, _)| rows.iter_mut());
                for run in self.list.chats.rows.iter_mut().chain(staged).chain(self.list.runs.values_mut().flatten()).chain(&mut self.list.found.rows).filter(|r| r.id == session) {
                    run.title.clone_from(&title);
                }
                if let Some(thread) = self.thread.as_mut().filter(|t| t.session_id == session) {
                    thread.title = title;
                }
            }
            Mutation::Pin(pinned) => {
                if let Some(row) = self.sessions.iter_mut().find(|s| s.id == session) {
                    row.pinned = pinned;
                }
                let staged = self.list.chats.recheck.iter_mut().flat_map(|(rows, _)| rows.iter_mut());
                for run in self.list.chats.rows.iter_mut().chain(staged).chain(self.list.runs.values_mut().flatten()).chain(&mut self.list.found.rows).filter(|r| r.id == session) {
                    run.pinned = pinned;
                }
            }
            Mutation::Archive | Mutation::Delete => self.remove_conversation(session),
            Mutation::Project(_) => {
                // A row does not say its project: the actions stay, and say it was done.
                if let Some(acting) = self.list.acting.as_mut().filter(|a| a.session == session) {
                    (acting.step, acting.busy, acting.done) = (Step::Choose, false, Some("プロジェクトを変更しました"));
                }
                self.read_list();
                return Task::none();
            }
        }
        let shown = self.list.acting.as_ref().is_some_and(|a| a.session == session);
        if shown {
            self.list.acting = None;
        }
        self.read_list();
        if shown { self.restore(Some(Scroller::List)) } else { Task::none() }
    }

    /// Takes a conversation that is no more out of the list, and closes it if it is open.
    fn remove_conversation(&mut self, session: &str) {
        self.sessions.retain(|s| s.id != session);
        self.list.chats.rows.retain(|s| s.id != session);
        if let Some((staged, _)) = &mut self.list.chats.recheck {
            staged.retain(|s| s.id != session);
        }
        self.list.found.rows.retain(|s| s.id != session);
        self.list.run_jobs.remove(session);
        for runs in self.list.runs.values_mut() {
            runs.retain(|r| r.id != session);
        }
        if self.selected.as_deref() == Some(session) {
            self.leave_conversation();
            self.selected = None;
            self.thread = None;
            self.expanded.clear();
            self.open_error = None;
            self.opening = false;
            self.older_pending = false;
            self.awaiting_draw = false;
            self.timing = None;
            self.open_seq += 1;
            self.thread_epoch += 1;
            self.pane = Pane::List;
        }
        self.forget_chat(session);
        self.history.take(session);
    }

    pub(super) fn sidebar(&self) -> Element<'_, Msg> {
        let width = if self.narrow() { Length::Fill } else { Length::Fixed(self.sidebar_width()) };
        if self.settings.shown {
            return panel(self.settings_view(), width);
        }
        let session = self.list.acting.as_ref().and_then(|a| Some((a, self.listed_row(&a.session)?)));
        if let Some((acting, row)) = session {
            // Not a scroller itself: the list's own one is made anew when it comes back.
            return panel(scrolled(self.actions(acting, row)), width);
        }
        // Where the connection stands stays in view; by touch the rest scrolls with the rows, so
        // that a short window (a phone on its side) is not all headings.
        let lost: Element<'_, Msg> = match &self.phase {
            Phase::Offline(reason) => column![
                text(reason.as_str()).size(13).style(text::danger),
                self.action(text("再接続").size(13), Msg::Reconnect, [4, 10]),
            ]
            .spacing(6)
            .into(),
            _ => Column::new().into(),
        };
        let head = self.list_head();
        let rows = self.list_rows();
        let beside = Padding { right: BAR, ..Padding::ZERO };
        let body: Element<'_, Msg> = if self.opts.touch {
            scroller(column![head, rows].spacing(8).padding(beside).into()).into()
        } else {
            column![head, scroller(container(rows).padding(beside).into())].spacing(8).into()
        };
        let footer: Element<'_, Msg> = match (&self.recorder.csv_error, &self.last_record) {
            (Some(error), _) => text(error.as_str()).size(12).style(text::danger).into(),
            (None, Some(r)) => text(format!(
                "前回の表示: {:.0} ms（{}・取得 {:.0} ms）",
                r.draw_ms,
                if r.cached { "キャッシュ" } else { "取得" },
                r.fetch_ms
            ))
            .size(12)
            .style(text::secondary)
            .into(),
            (None, None) => space::horizontal().into(),
        };
        let whole = panel(column![lost, body, footer].spacing(8).into(), width);
        if self.opts.touch { whole } else { crate::pane::right_press_at(whole, |at| Msg::List(ListMsg::MenuAt(at))) }
    }

    /// The account, the connection, a new conversation, the search and the filters.
    fn list_head(&self) -> Element<'_, Msg> {
        // Every part keeps its place, so that the search field keeps its focus (see
        // `composer_view`).
        let who = self.account.as_ref().map(|(endpoint, user)| format!("{user} @ {}", endpoint.host)).unwrap_or_default();
        let who = text(who).size(13).style(text::secondary).width(Fill);
        let show = Msg::Settings(settings::SettingsMsg::Show);
        let settings_label = if self.updater.has_update_badge() { "設定 ●" } else { "設定" };
        let show = self.tappable(text(settings_label).size(13), show, true, Length::Shrink, self.target([4, 10], [10, 12]));
        let mut account = row![who, show].spacing(8).align_y(iced::Alignment::Center);
        if self.account.is_some() {
            let out = self.tappable(text("ログアウト").size(13), Msg::SignOut, true, Length::Shrink, self.target([4, 10], [10, 12]));
            account = account.push(out);
        }
        let status: Element<'_, Msg> = match &self.phase {
            Phase::Online => {
                let chats = self.chat_rows().len();
                let cron = self.cron_run_rows().len();
                text(format!("接続中 · 会話 {chats} 件 · cron {cron} 件")).size(13).style(text::secondary).into()
            }
            Phase::Connecting => text("接続しています…").size(13).style(text::secondary).into(),
            _ => Column::new().into(),
        };
        let failed: Element<'_, Msg> = match &self.save_error {
            Some(error) => text(error.as_str()).size(12).style(text::danger).into(),
            None => Column::new().into(),
        };
        let update_bar: Element<'_, Msg> = self.update_banner().unwrap_or_else(|| Column::new().into());
        let new: Element<'_, Msg> = if self.gateway.is_some() {
            self.action(text("＋ 新しい会話").size(13), Msg::NewChat, [5, 10])
        } else {
            Column::new().into()
        };
        let search = text_input(if self.list.tab == Tab::Cron { "cron を検索" } else { "会話を検索" }, &self.list.query)
            .id(frame::search_id())
            .on_input(|query| Msg::List(ListMsg::Search(query)))
            .size(14)
            .padding(self.target([6, 8], [10, 10]));
        let clear: Element<'_, Msg> = if self.list.query.is_empty() {
            Column::new().into()
        } else {
            let msg = Msg::List(ListMsg::Search(String::new()));
            self.tappable(text("×").size(16), msg, false, Length::Shrink, self.target([4, 8], [8, 12]))
        };
        let active = self.chat_rows().into_iter().filter(|s| self.activity(s) != Activity::Idle).count();
        let active = if active == 0 { "実行中・要対応".to_string() } else { format!("実行中・要対応 {active}") };
        let chip = |label: String, filter: Filter| {
            let msg = Msg::List(ListMsg::Filter(filter));
            let padding = self.target([4, 8], [9, 10]);
            let chosen = self.list.filter == filter;
            crate::access::choice(self.tappable(text(label).size(13), msg, chosen, Length::Shrink, padding), chosen)
        };
        let filters = row![
            chip("すべて".into(), Filter::All),
            chip(active, Filter::Active),
            chip("ピン留め".into(), Filter::Pinned),
        ]
        .spacing(4)
        .wrap();
        let tab = |label: String, tab: Tab| {
            let msg = Msg::List(ListMsg::Tab(tab));
            let padding = self.target([4, 10], [9, 12]);
            let chosen = self.list.tab == tab;
            crate::access::choice(self.tappable(text(label).size(13), msg, chosen, Length::Shrink, padding), chosen)
        };
        let cron = self.cron_run_rows();
        let cron_count = cron.len();
        let cron_marked = cron.iter().filter(|s| self.marks.badge(s).is_some()).count();
        let cron_label = match (cron_count, cron_marked) {
            (0, _) => "cron".to_string(),
            (n, 0) => format!("cron {n}"),
            (n, m) => format!("cron {n} （要確認 {m}）"),
        };
        let tabs = row![tab("会話".into(), Tab::Chats), tab(cron_label, Tab::Cron)].spacing(4);
        let filters: Element<'_, Msg> = if self.list.tab == Tab::Chats { filters.into() } else { Column::new().into() };
        let search = row![search, clear].spacing(4).align_y(iced::Alignment::Center);
        column![account, status, failed, update_bar, self.profile_chips(), self.shared_banner(), new, tabs, search, filters]
            .spacing(6)
            .into()
    }

    fn list_rows(&self) -> Element<'_, Msg> {
        if self.list.tab == Tab::Cron {
            return self.cron_rows();
        }
        let mut list = Column::new().spacing(2);
        let padding = self.target([6, 10], [12, 12]);
        let now = now();
        let rows = self.listed();
        let chats = self.chat_rows().len();
        let search_failed = self.search_failed();
        if let Some(reason) = search_failed {
            list = list.push(text(format!("検索できませんでした（{reason}）。読み込み済みの一覧だけを探しています。")).size(13).style(text::danger));
            if self.gateway.is_some() {
                list = list.push(self.action(text("もう一度検索する").size(13), Msg::List(ListMsg::FindAgain), [4, 10]));
            }
        }
        if rows.is_empty() && chats > 0 && search_failed.is_none() {
            list = list.push(text("条件に一致する会話がありません").size(13).style(text::secondary));
        }
        let mut items: Vec<ListItem<'_>> = Vec::with_capacity(rows.len() + 6);
        let mut heights: Vec<f32> = Vec::with_capacity(rows.len() + 6);
        let mut under = None;
        for session in rows {
            let heading = section(session, now);
            if under.replace(heading) != Some(heading) {
                items.push(ListItem::Heading(heading));
                heights.push(HEADING_HEIGHT);
            }
            items.push(ListItem::Row(session));
            heights.push(row_height(session, self.opts.touch));
        }
        let screen = self.list_sizes.map(|(b, _)| b.height).unwrap_or(self.height).max(400.0);
        // In touch mode `head` and `rows` share the scroller, so subtract the header's height
        // before slicing `rows`.
        let rows_height = if heights.is_empty() {
            0.0
        } else {
            heights.iter().sum::<f32>() + LIST_ROW_SPACING * (heights.len() - 1) as f32
        };
        let head_offset = if self.opts.touch {
            self.list_sizes.map(|(_, c)| (c.height - rows_height).max(0.0)).unwrap_or(0.0)
        } else {
            0.0
        };
        let (first, end, above, below) =
            list_visible_range(&heights, LIST_ROW_SPACING, (self.list.scroll_y - head_offset).max(0.0), screen);
        if above > 0.0 {
            list = list.push(space::vertical().height(above));
        }
        for item in &items[first..end] {
            match item {
                ListItem::Heading(heading) => {
                    let pad = Padding { top: 8.0, right: 10.0, bottom: 2.0, left: 10.0 };
                    list = list.push(container(text(*heading).size(12).style(text::secondary)).padding(pad).height(HEADING_HEIGHT).clip(true));
                }
                ListItem::Row(session) => {
                    let h = row_height(session, self.opts.touch);
                    list = list.push(container(self.session_entry(session, padding, now)).height(h).clip(true));
                }
            }
        }
        if below > 0.0 {
            list = list.push(space::vertical().height(below));
        }
        let (has_older, reading) = if self.found_now() {
            (self.list.found.older.is_some(), self.finding())
        } else if self.list.chats.loaded {
            (self.list.chats.next_offset.is_some(), self.list.chats.pending)
        } else {
            (self.list.older.is_some(), self.reading_older_list())
        };
        if has_older && self.list.filter != Filter::Active {
            let more = if reading {
                container(text("読み込み中…").size(13).style(text::secondary)).padding(self.target([6, 10], [14, 12])).into()
            } else {
                let more = text("以前の会話をさらに読み込む").size(13);
                self.tappable(more, Msg::List(ListMsg::Older), false, Fill, self.target([6, 10], [14, 12]))
            };
            list = list.push(more);
        }
        if let Some(error) = &self.list_error {
            list = list.push(text(error.as_str()).size(13).style(text::danger));
            // Connected, so the reconnect button is not there: ask for the list again here.
            if self.gateway.is_some() {
                list = list.push(self.action(text("一覧を読み直す").size(13), Msg::ReloadList, [4, 10]));
            }
        }
        list.width(Fill).into()
    }

    /// One conversation of the list: its name, what it is doing and the way to its actions.
    fn session_entry<'a>(&'a self, session: &'a SessionRow, padding: Padding, now: f64) -> Element<'a, Msg> {
        {
            let selected = self.selected.as_deref() == Some(session.id.as_str());
            let pin = if session.pinned { "★ " } else { "" };
            let mut detail = row![].spacing(6);
            detail = match self.activity(session) {
                Activity::Waiting => detail.push(text("要対応").size(12).style(text::warning)),
                Activity::Working => detail.push(text("実行中").size(12).style(text::success)),
                Activity::Idle => detail,
            };
            detail = match self.marks.badge(session) {
                Some(marks::Badge::Unread) => detail.push(text("● 未読").size(12)),
                Some(marks::Badge::Failed) => detail.push(text("失敗").size(12).style(text::danger)),
                None => detail,
            };
            let when = ago(session.last_active, now);
            let count = format!("{} 件", session.messages);
            let about = if when.is_empty() { count } else { format!("{when} · {count}") };
            detail = detail.push(text(about).size(12).style(text::secondary));
            let mut label = column![text(format!("{pin}{}", name_of(session))).size(14).wrapping(text::Wrapping::None), detail].spacing(2);
            // Without the Markdown marks: it is read here, not rendered.
            let reply = one_line(&plain(&session.last_reply), REPLY_BYTES);
            if !reply.is_empty() {
                label = label.push(text(reply).size(12).style(text::secondary).wrapping(text::Wrapping::None));
            }
            let open = self.tappable(label, Msg::Select(session.id.clone()), selected, Fill, padding);
            let open = crate::access::choice(open, selected);
            let entry: Element<'_, Msg> = if self.gateway.is_some() {
                let msg = Msg::List(ListMsg::Open(session.id.clone()));
                let more = self.tappable(text("…").size(16), msg, false, Length::Shrink, self.target([6, 8], [14, 12]));
                let more = crate::access::pressable_as(more, crate::access::Button { name: Some("会話の操作"), ..Default::default() });
                row![open, more].spacing(2).align_y(iced::Alignment::Center).into()
            } else {
                open
            };
            if self.opts.touch {
                crate::touch::on_hold(entry, Msg::Hold(Box::new(Msg::List(ListMsg::Open(session.id.clone())))))
            } else {
                mouse_area(entry).on_right_press(Msg::List(ListMsg::Menu(session.id.clone()))).into()
            }
        }
    }

    /// The cron tab: the jobs, each with its runs; or the runs of the job chosen.
    fn cron_rows(&self) -> Element<'_, Msg> {
        let padding = self.target([6, 10], [12, 12]);
        let now = now();
        let query = self.list.query.trim().to_lowercase();
        let mut list = Column::new().spacing(2);
        if let Some(error) = &self.list.jobs_error {
            list = list.push(text(error.as_str()).size(12).style(text::warning));
        }
        if !self.list.runs_failed.is_empty() {
            list = list.push(text("一部のジョブの実行履歴を読み込めませんでした").size(12).style(text::warning));
        }
        let jobs = self.cron_jobs();
        let found = self.current_matches();
        if let Some(chosen) = &self.list.job {
            let back = text("‹ cron ジョブ一覧").size(14);
            let back = self.tappable(back, Msg::List(ListMsg::Job(None)), false, Length::Shrink, self.target([4, 8], [12, 12]));
            let Some(job) = jobs.iter().find(|j| &j.id == chosen) else {
                // A job nothing is known of (removed, or not read yet): the way back.
                return column![back, text("このジョブの実行はありません").size(13).style(text::secondary)].spacing(8).into();
            };
            list = list.push(back).push(text(job.name.clone()).size(16));
            let mut about = column![].spacing(2);
            if let Some(info) = &job.info {
                about = about.push(text(format!("説明: {}", one_line(&info.prompt, TITLE_BYTES))).size(13));
                about = about.push(text(format!("スケジュール: {}", info.schedule)).size(13));
                if !info.next_run.is_empty() {
                    about = about.push(text(format!("次回: {}", info.next_run)).size(13).style(text::secondary));
                }
                about = about.push(text(format!("状態: {}", job.state_label())).size(13).style(if job.failed() { text::danger } else { text::secondary }));
            } else if job.id.is_empty() {
                about = about.push(text("この実行のジョブは特定できません").size(13).style(text::secondary));
            } else {
                about = about.push(text("ジョブの詳細は読めません（削除済みかもしれません）").size(13).style(text::secondary));
            }
            list = list.push(container(about).padding(self.target([4, 8], [8, 10])));
            if self.list.runs_failed.contains(&job.id) {
                list = list.push(text("このジョブの実行履歴を読み込めませんでした").size(12).style(text::warning));
            }
            list = list.push(text(format!("実行履歴 {} 件", job.runs.len())).size(13).style(text::secondary));
            // A search that names the job itself keeps all its runs.
            let runs = job_runs_shown(job, &query, found);
            if runs.is_empty() {
                let none = if self.list.runs_pending.contains(&job.id) {
                    "実行履歴を読み込み中…"
                } else if query.is_empty() {
                    "実行履歴はありません"
                } else {
                    "条件に一致する実行がありません"
                };
                list = list.push(text(none).size(13).style(text::secondary));
            }
            for run in runs {
                list = list.push(self.session_entry(run, padding, now));
            }
            return list.width(Fill).into();
        }
        let shown: Vec<&JobView> = jobs
            .iter()
            .filter(|j| {
                query.is_empty()
                    || j.info.is_some_and(|i| i.matches(&query))
                    || j.name.to_lowercase().contains(&query)
                    || j.runs.iter().any(|r| run_matches(r, &query, found))
            })
            .collect();
        if shown.is_empty() {
            let none = if jobs.is_empty() { "cron の会話はまだありません" } else { "条件に一致するジョブがありません" };
            list = list.push(text(none).size(13).style(text::secondary));
        }
        for job in shown {
            let mut detail = row![].spacing(6);
            let marked = job.runs.iter().filter(|r| self.marks.badge(r).is_some()).count();
            if job.runs.iter().any(|r| self.activity(r) != Activity::Idle) {
                detail = detail.push(text("実行中").size(12).style(text::success));
            }
            if job.failed() {
                detail = detail.push(text("失敗").size(12).style(text::danger));
            }
            if marked > 0 {
                detail = detail.push(text(format!("● 要確認 {marked}")).size(12));
            }
            let last = job.latest().unwrap_or(0.0);
            let when = ago(last, now);
            let runs = format!("実行 {} 回", job.runs.len());
            let about = if when.is_empty() { runs } else { format!("最新 {when} · {runs}") };
            detail = detail.push(text(about).size(12).style(text::secondary));
            let mut label = column![text(job.name.clone()).size(14), detail].spacing(2);
            if let Some(info) = job.info {
                label = label.push(text(format!("{}{}", info.schedule, if info.enabled { "" } else { " · 一時停止中" })).size(12).style(text::secondary));
            }
            let msg = Msg::List(ListMsg::Job(Some(job.id.clone())));
            list = list.push(crate::access::choice(self.tappable(label, msg, false, Fill, padding), false));
        }
        if let Some(error) = &self.list_error {
            list = list.push(text(error.as_str()).size(13).style(text::danger));
        }
        list.width(Fill).into()
    }

    /// The jobs to list: those the Gateway knows, with the runs its run history names; and any
    /// cron conversation only the session list tells of. Latest run first, runs newest first.
    fn cron_jobs(&self) -> Vec<JobView<'_>> {
        let mut views: Vec<JobView<'_>> = self
            .list
            .jobs
            .iter()
            .flatten()
            .map(|info| JobView { id: info.id.clone(), name: job_name(info), info: Some(info), runs: Vec::new() })
            .collect();
        let mut seen: HashSet<&str> = HashSet::new();
        for (job, runs) in &self.list.runs {
            let info = self.list.jobs.as_ref().and_then(|jobs| jobs.iter().find(|j| &j.id == job));
            let at = match views.iter().position(|v| &v.id == job) {
                Some(at) => at,
                None => {
                    let name = info.map_or_else(|| format!("ジョブ {job}"), job_name);
                    views.push(JobView { id: job.clone(), name, info, runs: Vec::new() });
                    views.len() - 1
                }
            };
            for run in runs {
                if !seen.insert(&run.id) {
                    continue;
                }
                // The session list row carries the newest title and reply when both know it.
                let row = self.sessions.iter().find(|s| s.id == run.id).unwrap_or(run);
                views[at].runs.push(row);
            }
        }
        for row in self.listed_cron_runs() {
            if seen.contains(row.id.as_str()) {
                continue;
            }
            // The id names the job, or a run history once did (and it has since dropped the run).
            if let Some(job) = self.run_job(row) {
                let at = match views.iter().position(|v| v.id == job) {
                    Some(at) => at,
                    None => {
                        let info = self.list.jobs.as_ref().and_then(|jobs| jobs.iter().find(|j| j.id == job));
                        let name = info.map_or_else(|| format!("ジョブ {job}"), job_name);
                        views.push(JobView { id: job.to_string(), name, info, runs: Vec::new() });
                        views.len() - 1
                    }
                };
                seen.insert(&row.id);
                views[at].runs.push(row);
                continue;
            }
            // A cron conversation whose job no run history names: kept, not lost.
            let at = match views.iter().position(|v| v.id.is_empty()) {
                Some(at) => at,
                None => {
                    views.push(JobView { id: String::new(), name: "ジョブ不明".into(), info: None, runs: Vec::new() });
                    views.len() - 1
                }
            };
            seen.insert(&row.id);
            views[at].runs.push(row);
        }
        // Pinned runs first, then the newest; the pin is shown where the run is listed.
        for view in &mut views {
            view.runs.sort_by(|a, b| b.pinned.cmp(&a.pinned).then_with(|| b.last_active.total_cmp(&a.last_active)));
        }
        // A job that has run goes before one that has not; stable within each.
        views.sort_by(|a, b| {
            let last = |v: &JobView<'_>| v.latest().unwrap_or(f64::MIN);
            last(b).total_cmp(&last(a))
        });
        views
    }

    /// What can be done with one conversation, in the list's place.
    fn actions<'a>(&'a self, acting: &'a Acting, session: &'a SessionRow) -> Element<'a, Msg> {
        let free = self.gateway.is_some() && !acting.busy;
        let choose = |msg: ListMsg| free.then_some(Msg::List(msg));
        let back = text("‹ 一覧").size(14);
        let back = self.tappable(back, Msg::List(ListMsg::Close), false, Length::Shrink, self.target([4, 8], [12, 12]));
        let mut panel = column![back, text(name_of(session)).size(15)].spacing(10).width(Fill);
        panel = match &acting.step {
            Step::Choose => {
                let pin = if session.pinned { "ピン留めを解除" } else { "先頭にピン留め" };
                panel
                    .push(self.command("名前を変更", choose(ListMsg::Rename), false))
                    .push(self.command(pin, choose(ListMsg::Pin(!session.pinned)), false))
                    .push(self.command("プロジェクトへ移動", choose(ListMsg::Projects), false))
                    .push(self.command("アーカイブ", choose(ListMsg::Archive), false))
                    .push(self.command("削除", choose(ListMsg::Delete), false))
            }
            Step::Rename(title) => {
                let field = text_input("タイトル", title)
                    .id(rename_id())
                    .on_input(|title| Msg::List(ListMsg::Title(title)))
                    .on_submit(Msg::List(ListMsg::SaveTitle))
                    .size(14)
                    .padding(self.target([6, 8], [10, 10]));
                let save = choose(ListMsg::SaveTitle).filter(|_| !title.trim().is_empty());
                let buttons = row![self.command("保存", save, true), self.command("やめる", Some(Msg::List(ListMsg::Close)), false)];
                panel.push(field).push(buttons.spacing(12))
            }
            Step::Projects(None) => panel.push(text("プロジェクトを読み込み中…").size(13).style(text::secondary)),
            Step::Projects(Some(projects)) => {
                for (id, name) in projects {
                    let into = ListMsg::Project(Membership::Assigned(id.clone()));
                    panel = panel.push(self.command(name.as_str(), choose(into), false));
                }
                if projects.is_empty() {
                    panel = panel.push(text("移せるプロジェクトがありません").size(13).style(text::secondary));
                }
                panel
                    .push(self.command("どのプロジェクトにも入れない", choose(ListMsg::Project(Membership::Detached)), false))
                    .push(self.command("作業フォルダーで自動的に決める", choose(ListMsg::Project(Membership::Auto)), false))
            }
            Step::Delete => {
                let warning = "この会話を完全に削除しますか？元に戻せません。";
                let buttons = row![
                    self.command("削除する", choose(ListMsg::ConfirmDelete), true),
                    self.command("やめる", Some(Msg::List(ListMsg::Close)), false)
                ];
                panel.push(text(warning).size(13).style(text::danger)).push(buttons.spacing(12))
            }
        };
        if acting.busy {
            panel = panel.push(text("送信中…").size(13).style(text::secondary));
        }
        if let Some(done) = acting.done {
            panel = panel.push(text(done).size(13).style(text::success));
        }
        if let Some(notice) = &acting.notice {
            panel = panel.push(text(notice.as_str()).size(13).style(text::danger));
        }
        panel.into()
    }
}

const LIST_ROW_SPACING: f32 = 2.0;
const HEADING_HEIGHT: f32 = 28.0;

enum ListItem<'a> {
    Heading(&'static str),
    Row(&'a SessionRow),
}

/// Fixed height of one conversation row, matching the `container(...).height(h).clip(true)` box
/// so virtual spacers above/below keep exact scroll geometry.
fn row_height(row: &SessionRow, touch: bool) -> f32 {
    let has_reply = !one_line(&plain(&row.last_reply), REPLY_BYTES).is_empty();
    match (touch, has_reply) {
        (false, false) => 54.0,
        (false, true) => 72.0,
        (true, false) => 68.0,
        (true, true) => 86.0,
    }
}

/// Which slice of `heights` is near the viewport `[offset, offset + screen]`, plus the exact
/// spacer heights above and below it (accounting for `spacing` between column children).
fn list_visible_range(heights: &[f32], spacing: f32, offset: f32, screen: f32) -> (usize, usize, f32, f32) {
    let n = heights.len();
    if n == 0 {
        return (0, 0, 0.0, 0.0);
    }
    let screen = screen.max(400.0);
    let total_height: f32 = heights.iter().sum::<f32>() + spacing * (n - 1) as f32;
    let offset = offset.clamp(0.0, (total_height - screen).max(0.0));
    let low = (offset - screen).max(0.0);
    let high = offset + screen * 2.0;
    let mut i = 0;
    let mut top = 0.0;
    while i < n && top + heights[i] + spacing <= low {
        top += heights[i] + spacing;
        i += 1;
    }
    let first = i;
    let mut covered = top;
    while i < n && covered < high {
        covered += heights[i] + spacing;
        i += 1;
    }
    let end = i;
    // The column inserts `spacing` after the `above` spacer (if present) and before the `below`
    // spacer (if present), so each spacer's own height is the sum of skipped item strides minus
    // that one spacing gap.
    let above = if first > 0 { (top - spacing).max(0.0) } else { 0.0 };
    let below = if end < n {
        let skipped: f32 = heights[end..].iter().map(|h| h + spacing).sum();
        (skipped - spacing).max(0.0)
    } else {
        0.0
    };
    (first, end, above, below)
}

/// A cron job and its runs among the listed conversations.
struct JobView<'a> {
    id: String,
    name: String,
    info: Option<&'a CronJob>,
    runs: Vec<&'a SessionRow>,
}

impl JobView<'_> {
    /// When its newest run was active. The runs are listed pinned first, so the first is not it.
    fn latest(&self) -> Option<f64> {
        self.runs.iter().map(|r| r.last_active).reduce(f64::max)
    }

    /// Its last run failed.
    fn failed(&self) -> bool {
        self.info.is_some_and(CronJob::failed)
    }

    fn state_label(&self) -> String {
        match self.info {
            Some(info) if !info.enabled => "一時停止中".into(),
            Some(info) if info.failed() => "直近の実行が失敗".into(),
            Some(info) if info.last_status.is_empty() => "まだ実行されていません".into(),
            Some(_) => "有効".into(),
            None => String::new(),
        }
    }
}

// A Gateway hit may match only the body, which is absent from the row.
fn run_matches(row: &SessionRow, query: &str, found: &[SessionRow]) -> bool {
    row.matches(query) || found.iter().any(|hit| hit.id == row.id)
}

/// The runs of a job that a search keeps: all of them when the search names the job itself.
fn job_runs_shown<'a>(job: &JobView<'a>, query: &str, found: &[SessionRow]) -> Vec<&'a SessionRow> {
    let whole = query.is_empty() || job.name.to_lowercase().contains(query) || job.info.is_some_and(|i| i.matches(query));
    job.runs.iter().copied().filter(|r| whole || run_matches(r, query, found)).collect()
}

fn job_name(info: &CronJob) -> String {
    if info.name.is_empty() { format!("ジョブ {}", info.id) } else { info.name.clone() }
}

/// The side of the window the list is in.
fn panel(content: Element<'_, Msg>, width: Length) -> Element<'_, Msg> {
    container(content).width(width).height(Fill).padding(10).style(container::rounded_box).into()
}

/// Content that scrolls in the list's place, clear of the scroll bar.
pub(super) fn scrolled(content: Element<'_, Msg>) -> Element<'_, Msg> {
    let beside = Padding { right: BAR, ..Padding::ZERO };
    scrollable(container(content).padding(beside)).height(Fill).width(Fill).into()
}

fn scroller(content: Element<'_, Msg>) -> scrollable::Scrollable<'_, Msg> {
    scrollable(content).id(list_id()).width(Fill).height(Fill).on_scroll(|v| {
        Msg::ListScrolled(ListView { offset: v.absolute_offset().y, bounds: v.bounds().size(), content: v.content_bounds().size() })
    })
}

fn rename_id() -> iced::widget::Id {
    iced::widget::Id::new("rename")
}

#[cfg(test)]
mod tests {
    use super::*;
    use hermes_core::gateway::Command;
    use tokio::sync::mpsc::UnboundedReceiver;

    struct Bench {
        app: App,
        sent: UnboundedReceiver<Command>,
        /// Calls made and not yet looked at.
        waiting: Vec<(u64, &'static str, Value)>,
    }

    impl Bench {
        /// Connected, with the list read: "a" (newest) and "b".
        fn new() -> Self {
            let (mut app, _) = App::new(Options::default(), Instant::now());
            let (handle, sent) = Handle::detached();
            let _ = app.on_gateway(Event::Connected { handle, cookies: None });
            let mut bench = Self { app, sent, waiting: Vec::new() };
            bench.read(vec![listed("a", "朝の相談", 200.0), listed("b", "Build fix", 100.0)]);
            bench
        }

        /// Answers the list read in flight with these rows.
        fn read(&mut self, rows: Vec<SessionRow>) {
            let (live, _) = self.call("session.list");
            self.answer(live, Reply::Sessions(rows));
            let (stored, _) = self.call("session.list");
            self.answer(stored, Reply::Sessions(Vec::new()));
        }

        fn collect(&mut self) {
            while let Ok(c) = self.sent.try_recv() {
                let (id, method, params) = c.call();
                self.waiting.push((id, method, params.clone()));
            }
        }

        /// All the calls not yet looked at.
        fn drain(&mut self) -> Vec<(u64, &'static str, Value)> {
            self.collect();
            std::mem::take(&mut self.waiting)
        }

        /// The first call of this method not yet looked at; the others stay.
        fn call(&mut self, method: &str) -> (u64, Value) {
            self.collect();
            let at = self.waiting.iter().position(|c| c.1 == method).unwrap_or_else(|| panic!("no {method} in {:?}", self.waiting));
            let found = self.waiting.remove(at);
            (found.0, found.2)
        }

        fn answer(&mut self, id: u64, reply: Reply) {
            let at = Instant::now();
            let _ = self.app.on_gateway(Event::Reply { id, reply, received: at, decoded: at });
        }

        fn send(&mut self, msg: ListMsg) {
            let _ = self.app.update(Msg::List(msg));
        }

        fn ids(&self) -> Vec<&str> {
            self.app.listed().iter().map(|r| r.id.as_str()).collect()
        }

        fn row(&self, id: &str) -> SessionRow {
            self.app.sessions.iter().find(|s| s.id == id).unwrap().clone()
        }

        fn notice(&self) -> Option<&str> {
            self.app.list.acting.as_ref().and_then(|a| a.notice.as_deref())
        }

        fn changed(&mut self) {
            let event = GatewayEvent { kind: "sessions.changed".into(), session_id: String::new(), payload: json!({}), seq: None, replay_epoch: String::new(), execution_generation: None };
            let _ = self.app.on_gateway(Event::Notify(Box::new(event)));
        }
    }

    use hermes_core::live::GatewayEvent;

    fn listed(id: &str, title: &str, last_active: f64) -> SessionRow {
        SessionRow { id: id.into(), title: title.into(), last_active, ..SessionRow::default() }
    }

    #[test]
    fn the_rest_of_a_long_list_is_read_a_page_at_a_time() {
        let mut t = Bench::new();
        t.app.list.older = Some("p2".into());
        t.send(ListMsg::Older);
        t.send(ListMsg::Older);
        let (id, params) = t.call("session.list");
        assert_eq!((&params["cursor"], &params["scope"]), (&json!("p2"), &json!("stored")));
        assert!(!t.drain().iter().any(|c| c.1 == "session.list"), "one page at a time");
        t.answer(id, Reply::SessionPage(vec![listed("b", "Build fix", 100.0), SessionRow { messages: 4, ..listed("c", "昔の話", 5.0) }], Some("p3".into())));
        assert_eq!(t.ids(), ["a", "b", "c"]);
        assert_eq!(t.app.list.older.as_deref(), Some("p3"));
        assert!(t.app.marks.badge(&t.row("c")).is_none(), "old, not new");
        // What was read stays when the list is read again, until its page is.
        t.changed();
        let (live, _) = t.call("session.list");
        t.answer(live, Reply::Sessions(Vec::new()));
        let (stored, _) = t.call("session.list");
        let first = vec![listed("a", "朝の相談", 300.0), listed("b", "Build fix", 100.0)];
        t.answer(stored, Reply::SessionPage(first, Some("p2".into())));
        assert_eq!(t.ids(), ["a", "b", "c"]);
        let (again, params) = t.call("session.list");
        assert_eq!(params["cursor"], "p2");
        t.answer(again, Reply::SessionPage(vec![listed("c", "昔の話", 5.0)], Some("p3".into())));
        assert_eq!(t.ids(), ["a", "b", "c"]);
        assert_eq!(t.app.list.older.as_deref(), Some("p3"));
        // The same place again is the end.
        t.send(ListMsg::Older);
        let (id, _) = t.call("session.list");
        t.answer(id, Reply::SessionPage(Vec::new(), Some("p3".into())));
        assert_eq!(t.app.list.older, None);
    }

    #[test]
    fn one_removed_elsewhere_leaves_the_pages_read_further_down() {
        let mut t = Bench::new();
        t.app.list.older = Some("p2".into());
        for (rows, next) in [(["c", "d"], "p3"), (["e", "f"], "p4")] {
            t.send(ListMsg::Older);
            let (id, _) = t.call("session.list");
            let at = if next == "p3" { 50.0 } else { 30.0 };
            t.answer(id, Reply::SessionPage(vec![listed(rows[0], "", at), listed(rows[1], "", at - 10.0)], Some(next.into())));
        }
        assert_eq!(t.ids(), ["a", "b", "c", "d", "e", "f"]);
        let first = |t: &mut Bench| {
            t.changed();
            let (live, _) = t.call("session.list");
            t.answer(live, Reply::Sessions(Vec::new()));
            let (stored, _) = t.call("session.list");
            t.answer(stored, Reply::SessionPage(vec![listed("a", "", 300.0), listed("b", "", 100.0)], Some("p2".into())));
            t.call("session.list")
        };
        let (late, _) = first(&mut t);
        // Read anew meanwhile: the earlier check says nothing any more.
        let (id, _) = first(&mut t);
        t.answer(late, Reply::SessionPage(Vec::new(), None));
        assert_eq!(t.ids(), ["a", "b", "c", "d", "e", "f"]);
        // "c" is gone, and "e" moved up a page; "f" is looked for on the next one.
        t.answer(id, Reply::SessionPage(vec![listed("d", "", 40.0), listed("e", "", 30.0)], Some("q3".into())));
        assert_eq!(t.ids(), ["a", "b", "d", "e", "f"]);
        let (id, params) = t.call("session.list");
        assert_eq!(params["cursor"], "q3");
        t.answer(id, Reply::SessionPage(vec![listed("g", "", 10.0)], Some("q4".into())));
        assert_eq!(t.ids(), ["a", "b", "d", "e", "g"]);
        assert_eq!(t.app.list.older.as_deref(), Some("q4"));
        assert!(!t.drain().iter().any(|c| c.1 == "session.list"), "no further than was read before");
    }

    #[test]
    fn one_the_gateway_found_is_shown_though_its_row_does_not_say_why() {
        let mut t = Bench::new();
        t.send(ListMsg::Search("本文だけ".into()));
        assert!(t.ids().is_empty());
        t.send(ListMsg::Find(t.app.list.searches));
        let (id, _) = t.call("session.list");
        t.answer(id, Reply::SessionPage(vec![listed("b", "Build fix", 100.0)], None));
        assert_eq!(t.ids(), ["b"]);
    }

    #[test]
    fn one_removed_elsewhere_leaves_what_a_search_found() {
        let mut t = Bench::new();
        t.send(ListMsg::Search("昔".into()));
        t.send(ListMsg::Find(t.app.list.searches));
        let (id, _) = t.call("session.list");
        t.answer(id, Reply::SessionPage(vec![listed("y", "昔の話", 6.0), listed("z", "昔の話", 5.0)], None));
        assert_eq!(t.ids(), ["y", "z"]);
        t.drain();
        t.changed();
        let calls = t.drain();
        let (id, ..) = calls.iter().find(|c| c.1 == "session.list" && c.2["query"] == "昔").expect("searched again");
        t.answer(*id, Reply::SessionPage(vec![listed("z", "昔の話", 5.0)], None));
        assert_eq!(t.ids(), ["z"]);
    }

    #[test]
    fn the_rest_of_what_a_search_found_is_read_a_page_at_a_time() {
        let mut t = Bench::new();
        t.app.list.older = Some("p2".into());
        t.drain();
        t.send(ListMsg::Search("昔".into()));
        t.send(ListMsg::Find(t.app.list.searches));
        let page = |id: &str, at, next: Option<&str>| Reply::SessionPage(vec![listed(id, "本文だけ", at)], next.map(str::to_string));
        let (id, _) = t.call("session.list");
        t.answer(id, page("x", 9.0, Some("f2")));
        t.send(ListMsg::Older);
        t.send(ListMsg::Older);
        let calls = t.drain();
        let [(id, _, params)] = &calls[..] else { panic!("one page at a time: {calls:?}") };
        assert_eq!((&params["query"], &params["cursor"]), (&json!("昔"), &json!("f2")), "the search's own place");
        // The list changes meanwhile: the search is made again after this page, as far down.
        t.app.find();
        assert!(t.drain().is_empty());
        t.answer(*id, page("y", 8.0, Some("f3")));
        assert_eq!(t.ids(), ["x", "y"]);
        let (id, params) = t.call("session.list");
        assert!(params.get("cursor").is_none());
        t.answer(id, page("x", 9.0, Some("f2")));
        let (id, params) = t.call("session.list");
        assert_eq!(params["cursor"], "f2");
        assert_eq!(t.ids(), ["x", "y"], "until all of it is read");
        t.answer(id, page("z", 7.0, None));
        assert_eq!(t.ids(), ["x", "z"]);
        t.send(ListMsg::Older);
        assert!(t.drain().is_empty(), "no more");
        assert_eq!(t.app.list.older.as_deref(), Some("p2"));
    }

    #[test]
    fn a_page_of_a_search_that_is_no_longer_known_starts_it_again() {
        let mut t = Bench::new();
        t.drain();
        t.send(ListMsg::Search("昔".into()));
        t.send(ListMsg::Find(t.app.list.searches));
        let (id, _) = t.call("session.list");
        t.answer(id, Reply::SessionPage(vec![listed("x", "本文だけ", 9.0)], Some("f2".into())));
        t.send(ListMsg::Older);
        let (id, _) = t.call("session.list");
        t.answer(id, Reply::Failed("x".into()));
        assert!(t.app.list_error.is_some());
        let (id, params) = t.call("session.list");
        assert!(params.get("cursor").is_none());
        t.answer(id, Reply::Failed("x".into()));
        let calls = t.drain();
        assert!(calls.is_empty(), "not for ever: {calls:?}");
        assert_eq!(t.ids(), ["x"]);
    }

    #[test]
    fn a_search_that_failed_says_so_until_it_is_made_again() {
        let mut t = Bench::new();
        t.drain();
        t.send(ListMsg::Search("昔".into()));
        t.send(ListMsg::Find(t.app.list.searches));
        let (id, _) = t.call("session.list");
        t.answer(id, Reply::Failed("x".into()));
        assert!(t.app.search_failed().is_some());
        t.send(ListMsg::Search("朝".into()));
        assert!(t.app.search_failed().is_none(), "of another search");
        t.send(ListMsg::Search("昔".into()));
        t.send(ListMsg::FindAgain);
        let (id, params) = t.call("session.list");
        assert_eq!(params["query"], "昔");
        t.answer(id, Reply::SessionPage(Vec::new(), None));
        assert!(t.app.search_failed().is_none(), "nothing was found");
    }

    #[test]
    fn a_page_of_one_search_is_not_added_to_another() {
        let mut t = Bench::new();
        t.drain();
        let page = |id: &str, next: &str| Reply::SessionPage(vec![listed(id, "本文だけ", 9.0)], Some(next.into()));
        let find = |t: &mut Bench, query: &str| {
            t.send(ListMsg::Search(query.into()));
            t.send(ListMsg::Find(t.app.list.searches));
        };
        find(&mut t, "昔");
        let (id, _) = t.call("session.list");
        t.answer(id, page("x", "x2"));
        t.send(ListMsg::Older);
        let (older, _) = t.call("session.list");
        find(&mut t, "夜");
        let (id, _) = t.call("session.list");
        t.answer(id, page("y", "y2"));
        find(&mut t, "昔");
        t.answer(older, page("z", "x3"));
        assert_eq!((t.app.list.found.rows.len(), t.app.list.found.older.as_deref()), (1, Some("y2")));
        let (_, params) = t.call("session.list");
        assert!(params["query"] == "昔" && params.get("cursor").is_none(), "searched anew");
        t.send(ListMsg::Search("夜".into()));
        assert_eq!(t.ids(), ["y"]);
    }

    #[test]
    fn a_search_shows_what_the_gateway_found_for_it_and_for_no_other() {
        let mut t = Bench::new();
        t.drain();
        t.send(ListMsg::Search("昔".into()));
        let first = t.app.list.searches;
        t.send(ListMsg::Search("昔の".into()));
        t.send(ListMsg::Find(first));
        assert!(t.drain().is_empty(), "typing went on");
        t.send(ListMsg::Find(t.app.list.searches));
        let (id, params) = t.call("session.list");
        assert_eq!(params["query"], "昔の");
        t.answer(id, Reply::SessionPage(vec![listed("z", "昔の話", 5.0)], None));
        assert_eq!(t.ids(), ["z"]);
        t.send(ListMsg::Search("朝".into()));
        assert_eq!(t.ids(), ["a"]);
    }

    #[test]
    fn the_menu_acts_on_the_conversation_it_was_opened_on() {
        let mut t = Bench::new();
        t.send(ListMsg::Menu("b".into()));
        t.send(ListMsg::MenuAt(iced::Point::new(10.0, 10.0)));
        assert!(matches!(&t.app.list.menu, Some((id, Some(_))) if id == "b"));
        t.send(ListMsg::From("b".into(), Box::new(ListMsg::Rename)));
        assert!(t.app.list.menu.is_none());
        assert!(matches!(&t.app.list.acting, Some(Acting { session, step: Step::Rename(_), .. }) if session == "b"));
        t.send(ListMsg::MenuAt(iced::Point::ORIGIN));
        assert!(t.app.list.menu.is_none(), "beside the rows");
        t.send(ListMsg::Menu("a".into()));
        assert!(t.app.close_menu() && !t.app.close_menu());
    }

    #[test]
    fn the_keyboard_goes_through_the_list_in_its_order() {
        let mut t = Bench::new();
        for (by, shown) in [(1, "a"), (1, "b"), (1, "b"), (-1, "a"), (-1, "a")] {
            let _ = t.app.select_beside(by);
            assert_eq!(t.app.selected.as_deref(), Some(shown));
        }
    }

    #[test]
    fn a_phone_app_behind_others_reads_nothing_until_it_is_back() {
        let mut t = Bench::new();
        t.app.opts.touch = true;
        t.drain();
        t.app.calls.clear();
        let _ = t.app.update(Msg::Focused(false));
        t.changed();
        assert!(t.drain().is_empty());
        let _ = t.app.update(Msg::Focused(true));
        t.call("session.list");
    }

    #[test]
    fn renaming_starts_from_the_whole_title() {
        let mut t = Bench::new();
        let long = "長い題名".repeat(30);
        t.app.sessions[0].title = long.clone();
        t.send(ListMsg::Open("a".into()));
        t.send(ListMsg::Rename);
        assert!(matches!(&t.app.list.acting, Some(Acting { step: Step::Rename(typed), .. }) if *typed == long));
    }

    #[test]
    fn a_change_on_the_gateway_reads_the_list_again() {
        let mut t = Bench::new();
        t.drain();
        t.app.calls.clear();
        t.changed();
        let (live, _) = t.call("session.list");
        // Changed again while being read: once more, after this read.
        t.changed();
        t.changed();
        assert!(t.drain().iter().all(|c| c.1 != "session.list"));
        t.answer(live, Reply::Sessions(vec![listed("a", "朝の相談", 200.0)]));
        let (stored, _) = t.call("session.list");
        t.answer(stored, Reply::Sessions(Vec::new()));
        assert_eq!(t.ids(), vec!["a"]);
        t.read(vec![listed("c", "new", 300.0)]);
        assert_eq!(t.ids(), vec!["c"]);
        assert!(t.drain().iter().all(|c| c.1 != "session.list"), "and then it rests");
    }

    #[test]
    fn a_list_out_of_sight_is_read_when_it_comes_back() {
        let mut t = Bench::new();
        // A phone held upright.
        t.app.width = 400.0;
        let _ = t.app.select("a".into());
        t.drain();
        t.changed();
        assert!(t.drain().is_empty(), "the conversation is in front of a narrow window");
        let _ = t.app.update(Msg::Back);
        t.call("session.list");
    }

    #[test]
    fn what_conversations_are_doing_is_asked_for_and_shown() {
        let mut t = Bench::new();
        let (id, _) = t.call("session.active_list");
        t.answer(id, Reply::Value(json!({"sessions": [{"id": "b", "status": "waiting"}]})));
        assert_eq!(t.app.activity(&t.row("b")), Activity::Waiting);
        assert_eq!(t.app.activity(&t.row("a")), Activity::Idle);
        t.send(ListMsg::Filter(Filter::Active));
        assert_eq!(t.ids(), vec!["b"]);
        t.send(ListMsg::Poll);
        t.send(ListMsg::Poll);
        assert_eq!(t.drain().iter().filter(|c| c.1 == "session.active_list").count(), 1, "one question at a time");
    }

    #[test]
    fn cron_metadata_separates_runs_before_the_job_history_is_loaded() {
        let mut t = Bench::new();
        t.changed();
        let (live, _) = t.call("session.list");
        t.answer(live, Reply::Sessions(vec![listed("local-run", "running", 30.0)]));
        let (stored, _) = t.call("session.list");
        let rows = transcript::sessions(&json!({"sessions": [
            {"session_id": "chat", "title": "cron の設定"},
            {"session_id": "local-run", "cron_job_id": "daily", "pinned": true, "last_active_at": 20},
            {"session_id": "cron_?_unreadable", "last_active_at": 10},
            {"session_id": "cron_output:daily:2026-12-18_03-00-00"},
            {"session_id": "local-output", "source": "cron_output"}
        ]})).unwrap();
        t.answer(stored, Reply::Sessions(rows));
        assert_eq!(t.ids(), ["chat"]);
        let jobs = t.app.cron_jobs();
        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs[0].id, "daily");
        assert_eq!(jobs[1].id, "");
        assert_eq!(jobs[1].runs[0].id, "cron_?_unreadable");
        t.app.reveal_in_list("local-run");
        assert_eq!((t.app.list.tab, t.app.list.job.as_deref()), (Tab::Cron, Some("daily")));
    }

    #[test]
    fn cron_runs_are_kept_out_of_the_conversations_and_grouped_by_job() {
        let mut t = Bench::new();
        t.changed();
        t.read(vec![
            listed("a", "morning", 200.0),
            listed("cron_j1_20261218_070000", "run 2", 150.0),
            listed("cron_j1_20261217_070000", "run 1", 100.0),
            listed("cron_j2_20261218_030000", "backup", 120.0),
        ]);
        assert_eq!(t.ids(), ["a"]);

        t.send(ListMsg::Tab(Tab::Cron));
        let jobs = t.app.cron_jobs();
        let named: Vec<(&str, usize)> = jobs.iter().map(|j| (j.id.as_str(), j.runs.len())).collect();
        assert_eq!(named, [("j1", 2), ("j2", 1)]);
        assert_eq!(jobs[0].runs[0].id, "cron_j1_20261218_070000", "newest first");
        drop(jobs);
        let (id, params) = t.call("cron.manage");
        assert_eq!(params["action"], "list");
        t.answer(id, Reply::Value(json!({"success": true, "jobs": [{"job_id": "j2", "name": "backup job", "schedule": "weekly"}, {"job_id": "j3", "name": "idle"}]})));
        let jobs = t.app.cron_jobs();
        let named: Vec<(&str, usize)> = jobs.iter().map(|j| (j.name.as_str(), j.runs.len())).collect();
        assert_eq!(named, [("ジョブ j1", 2), ("backup job", 1), ("idle", 0)]);
        drop(jobs);

        // A current run (opaque id) names its source; the job comes from its run history.
        t.app.sessions.push(SessionRow { id: "local-live".into(), title: "real run".into(), source: "cron".into(), last_active: 180.0, ..Default::default() });
        t.send(ListMsg::Tab(Tab::Chats));
        assert_eq!(t.ids(), ["a"], "a source=cron row does not become a normal conversation");
        let _ = t.app.update(Msg::Select("local-live".into()));
        assert_eq!((t.app.list.tab, t.app.list.job.as_deref(), t.app.list.reveal.as_deref()), (Tab::Cron, Some(""), Some("local-live")));
        t.app.on_cron_runs("j3".into(), Ok(json!({"runs": [
            {"id": "local-live", "source": "cron", "title": "real run", "message_count": 2, "is_active": true, "last_active": 300.0},
            {"id": "cron_output:j3:2026-12-18_03-00-00", "source": "cron_output", "title": "FAILED"},
        ]})));
        assert_eq!((t.app.list.tab, t.app.list.job.as_deref(), t.app.list.reveal.as_deref()), (Tab::Cron, Some("j3"), None));
        let jobs = t.app.cron_jobs();
        let named: Vec<(&str, usize)> = jobs.iter().map(|j| (j.id.as_str(), j.runs.len())).collect();
        assert_eq!(named, [("j3", 1), ("j1", 2), ("j2", 1)], "the run history names the opaque run's job");
        assert_eq!((jobs[0].runs[0].id.as_str(), jobs[0].runs[0].title.as_str()), ("local-live", "real run"));
        drop(jobs);
        assert!(t.app.listed_row("local-live").is_some(), "a run known only from the history can be opened");

        // Opened from elsewhere (a notification), a run shows its job; a conversation, the conversations.
        t.send(ListMsg::Tab(Tab::Chats));
        let _ = t.app.update(Msg::Select("cron_j2_20261218_030000".into()));
        assert_eq!((t.app.list.tab, t.app.list.job.as_deref()), (Tab::Cron, Some("j2")));
        let _ = t.app.update(Msg::Select("a".into()));
        assert_eq!(t.app.list.tab, Tab::Chats);
    }

    #[test]
    fn a_run_a_history_named_stays_a_run_after_the_history_drops_it_and_a_pin_does_not_hide_the_newest() {
        let mut t = Bench::new();
        t.changed();
        t.read(vec![listed("a", "morning", 200.0), listed("local-old", "old run", 100.0)]);
        assert_eq!(t.ids(), ["a", "local-old"], "nothing says it is a run yet");
        t.app.on_cron_runs("j1".into(), Ok(json!({"runs": [
            {"id": "local-old", "source": "cron", "title": "old run", "message_count": 1, "last_active": 100.0, "pinned": true},
            {"id": "local-new", "source": "cron", "title": "new run", "message_count": 1, "last_active": 300.0},
        ]})));
        assert_eq!(t.ids(), ["a"], "named by the history");
        // The next read of the history no longer lists the old run (its limit), or fails.
        t.app.on_cron_runs("j1".into(), Ok(json!({"runs": [
            {"id": "local-new", "source": "cron", "title": "new run", "message_count": 1, "last_active": 300.0},
        ]})));
        t.app.on_cron_runs("j1".into(), Err("unreachable".into()));
        assert_eq!(t.ids(), ["a"], "it does not return among the conversations");
        let jobs = t.app.cron_jobs();
        let named: Vec<(&str, usize)> = jobs.iter().map(|j| (j.id.as_str(), j.runs.len())).collect();
        assert_eq!(named, [("j1", 2)], "and it stays under its job");
        drop(jobs);
    }

    #[test]
    fn a_job_is_as_recent_as_its_newest_run_whichever_run_is_pinned() {
        let mut t = Bench::new();
        t.changed();
        t.read(vec![
            SessionRow { id: "cron_j1_20261217_070000".into(), title: "pinned old".into(), last_active: 100.0, pinned: true, ..Default::default() },
            listed("cron_j1_20261218_070000", "new", 300.0),
            listed("cron_j2_20261218_030000", "middle", 200.0),
        ]);
        t.send(ListMsg::Tab(Tab::Cron));
        let jobs = t.app.cron_jobs();
        assert_eq!(jobs[0].runs[0].id, "cron_j1_20261217_070000", "inside a job, the pinned run comes first");
        assert_eq!(jobs[0].latest(), Some(300.0));
        let named: Vec<&str> = jobs.iter().map(|j| j.id.as_str()).collect();
        assert_eq!(named, ["j1", "j2"], "between jobs, the newest run decides");
    }

    #[test]
    fn a_run_opened_before_the_list_is_read_is_placed_when_the_list_arrives() {
        let mut t = Bench::new();
        let _ = t.app.update(Msg::Select("local-early".into()));
        assert_eq!(t.app.list.reveal.as_deref(), Some("local-early"));
        // The list tells it is a cron run, but no history names its job (a deleted job, say).
        let early = SessionRow { id: "local-early".into(), title: "early".into(), source: "cron".into(), last_active: 50.0, ..Default::default() };
        t.changed();
        t.read(vec![listed("a", "morning", 200.0), early]);
        assert_eq!((t.app.list.tab, t.app.list.job.as_deref()), (Tab::Cron, Some("")), "under the unknown job");
        assert_eq!(t.app.list.reveal.as_deref(), Some("local-early"), "a history may still name it");
        let jobs = t.app.cron_jobs();
        assert!(jobs.iter().any(|j| j.id.is_empty() && j.runs.iter().any(|r| r.id == "local-early")));
        drop(jobs);

        // One that is a plain conversation lands on the conversations.
        let mut t = Bench::new();
        let _ = t.app.update(Msg::Select("late".into()));
        t.changed();
        t.read(vec![listed("a", "morning", 200.0), listed("late", "late one", 150.0)]);
        assert_eq!((t.app.list.tab, t.app.list.reveal.as_deref()), (Tab::Chats, None));
    }

    #[test]
    fn a_new_conversation_from_the_cron_tab_is_shown_among_the_conversations() {
        let mut t = Bench::new();
        t.send(ListMsg::Tab(Tab::Cron));
        assert_eq!(t.app.list.tab, Tab::Cron);
        let _ = t.app.update(Msg::NewChat);
        assert_eq!(t.app.list.tab, Tab::Chats, "the list behind the new conversation is the conversations");
        assert_eq!(t.app.list.reveal, None);
    }

    #[test]
    fn a_run_opened_before_the_list_is_read_is_revealed_once_its_job_is_named() {
        let mut t = Bench::new();
        t.changed();
        // A notification opens a run at connect, before any list is read: the run is not listed yet.
        let _ = t.app.update(Msg::Select("local-early".into()));
        assert_eq!(t.app.list.reveal.as_deref(), Some("local-early"));
        t.app.on_cron_runs("j4".into(), Ok(json!({"runs": [
            {"id": "local-early", "source": "cron", "title": "early run", "message_count": 1, "last_active": 50.0},
        ]})));
        assert_eq!((t.app.list.tab, t.app.list.job.as_deref(), t.app.list.reveal.as_deref()), (Tab::Cron, Some("j4"), None));
    }

    #[test]
    fn cron_metadata_from_search_applies_to_every_copy_of_the_session() {
        let mut t = Bench::new();
        t.changed();
        t.read(vec![listed("local-run", "new title", 20.0)]);
        t.app.list.chats.rows.push(listed("local-other", "other", 15.0));
        t.send(ListMsg::Search("body".into()));
        t.send(ListMsg::Find(t.app.list.searches));
        let (id, _) = t.call("session.list");
        let named = SessionRow { cron_job_id: "daily".into(), ..listed("local-run", "old title", 10.0) };
        t.answer(id, Reply::SessionPage(vec![named], Some("next".into())));
        t.send(ListMsg::Older);
        let (id, _) = t.call("session.list");
        let unknown = SessionRow { source: "cron".into(), ..listed("local-other", "other", 10.0) };
        t.answer(id, Reply::SessionPage(vec![unknown], None));
        assert!(t.ids().is_empty());
        assert!(t.app.chat_rows().is_empty());
        assert_eq!(t.app.cron_run_rows().len(), 2);
        let jobs = t.app.cron_jobs();
        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs[0].id, "daily");
        assert_eq!(jobs[0].runs[0].title, "new title");
        assert_eq!(jobs[1].id, "");
        t.app.reveal_in_list("local-run");
        assert_eq!(t.app.list.job.as_deref(), Some("daily"));
        t.app.reveal_in_list("local-other");
        assert_eq!((t.app.list.tab, t.app.list.job.as_deref()), (Tab::Cron, Some("")));
    }

    #[test]
    fn a_search_only_cron_run_is_openable_under_its_job() {
        let mut t = Bench::new();
        t.send(ListMsg::Search("本文だけ".into()));
        t.send(ListMsg::Find(t.app.list.searches));
        let (id, _) = t.call("session.list");
        let run = listed("cron_?_unreadable", "old run", 10.0);
        t.answer(id, Reply::SessionPage(vec![run.clone()], None));
        assert!(t.ids().is_empty());
        t.send(ListMsg::Tab(Tab::Cron));
        let jobs = t.app.cron_jobs();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].id, "");
        assert_eq!(job_runs_shown(&jobs[0], "本文だけ", t.app.current_matches()), [&run]);
        assert_eq!(t.app.cron_run_rows(), [&run]);
        let _ = t.app.update(Msg::Select(run.id.clone()));
        assert_eq!(t.app.list.job.as_deref(), Some(""));
        t.send(ListMsg::Search("別の検索".into()));
        assert!(t.app.cron_jobs().is_empty());
        assert!(t.app.cron_run_rows().is_empty());
    }

    #[test]
    fn a_search_that_names_a_job_keeps_all_its_runs_and_a_tab_switch_drops_a_waiting_reveal() {
        let mut t = Bench::new();
        t.changed();
        t.read(vec![listed("cron_j1_20261218_070000", "digest", 200.0), listed("cron_j1_20261217_070000", "other", 100.0)]);
        t.send(ListMsg::Tab(Tab::Cron));
        let (id, _) = t.call("cron.manage");
        t.answer(id, Reply::Value(json!({"success": true, "jobs": [{"job_id": "j1", "name": "morning", "schedule": "daily"}]})));
        t.send(ListMsg::Job(Some("j1".into())));
        t.send(ListMsg::Search("morning".into()));
        {
            let jobs = t.app.cron_jobs();
            let job = jobs.iter().find(|j| j.id == "j1").unwrap();
            assert_eq!(job_runs_shown(job, "morning", &[]).len(), 2, "the job's name matches, so no run is filtered out");
            assert_eq!(job_runs_shown(job, "digest", &[]).len(), 1, "a search for a run's own text still filters the runs");
        }

        let _ = t.app.update(Msg::Select("local-waiting".into()));
        assert_eq!(t.app.list.reveal.as_deref(), Some("local-waiting"));
        t.send(ListMsg::Tab(Tab::Chats));
        assert_eq!(t.app.list.reveal, None, "a tab switch drops the reveal waiting for a job");
    }

    #[test]
    fn the_search_and_the_pins_order_the_list() {
        let mut t = Bench::new();
        t.send(ListMsg::Search("build".into()));
        assert_eq!(t.ids(), vec!["b"]);
        t.send(ListMsg::Search("朝".into()));
        assert_eq!(t.ids(), vec!["a"]);
        t.send(ListMsg::Search(String::new()));
        t.app.sessions[1].pinned = true;
        assert_eq!(t.ids(), vec!["b", "a"]);
        t.send(ListMsg::Filter(Filter::Pinned));
        assert_eq!(t.ids(), vec!["b"]);
    }

    #[test]
    fn a_change_is_sent_again_with_the_current_fences() {
        let mut t = Bench::new();
        t.drain();
        t.send(ListMsg::Open("b".into()));
        t.send(ListMsg::Rename);
        t.send(ListMsg::Title("  直した名前  ".into()));
        t.send(ListMsg::SaveTitle);
        let (id, params) = t.call("session.mutate");
        assert_eq!((params["operation"].as_str(), params["expected_revision"].as_u64()), (Some("rename"), Some(0)));
        assert_eq!(params["payload"]["title"], "直した名前");
        assert!(params.get("expected_generation").is_none());
        t.send(ListMsg::SaveTitle);
        assert!(t.drain().is_empty(), "one change at a time");
        t.answer(id, Reply::Stale { revision: 3, generation: 1 });
        let (again, retried) = t.call("session.mutate");
        assert_eq!(retried["expected_revision"], 3);
        assert_ne!(retried["request_id"], params["request_id"]);
        t.answer(again, Reply::Value(json!({"revision": 4})));
        assert_eq!(t.row("b").title, "直した名前");
        assert!(t.app.list.acting.is_none());
        assert!(t.drain().iter().any(|c| c.1 == "session.list"));
    }

    #[test]
    fn a_delete_is_asked_twice_and_closes_the_conversation() {
        let mut t = Bench::new();
        let _ = t.app.select("b".into());
        t.drain();
        t.send(ListMsg::Open("b".into()));
        t.send(ListMsg::ConfirmDelete);
        assert!(t.drain().is_empty(), "not before the question");
        t.send(ListMsg::Delete);
        t.send(ListMsg::ConfirmDelete);
        let (id, params) = t.call("session.mutate");
        assert_eq!((params["operation"].as_str(), params["expected_generation"].as_u64()), (Some("delete"), Some(0)));
        t.answer(id, Reply::Stale { revision: 1, generation: 2 });
        let (again, params) = t.call("session.mutate");
        assert_eq!((params["expected_revision"].as_u64(), params["expected_generation"].as_u64()), (Some(1), Some(2)));
        t.answer(again, Reply::Value(json!({"deleted_ids": ["b"]})));
        assert_eq!(t.ids(), vec!["a"]);
        assert!(t.app.selected.is_none() && t.app.thread.is_none() && t.app.pane == Pane::List);
    }

    #[test]
    fn a_refused_delete_says_why_and_changes_nothing() {
        let mut t = Bench::new();
        t.drain();
        t.send(ListMsg::Open("a".into()));
        t.send(ListMsg::Delete);
        t.send(ListMsg::ConfirmDelete);
        let (id, _) = t.call("session.mutate");
        t.answer(id, Reply::Failed("session_busy".into()));
        assert_eq!(t.ids(), vec!["a", "b"]);
        assert!(t.notice().is_some_and(|n| n.contains("停止してから")), "{:?}", t.notice());
        // Back closes the actions before anything else.
        let _ = t.app.update(Msg::Back);
        assert!(t.app.list.acting.is_none());
    }

    #[test]
    fn a_dropped_connection_leaves_the_change_unconfirmed() {
        let mut t = Bench::new();
        t.drain();
        t.send(ListMsg::Open("a".into()));
        t.send(ListMsg::Archive);
        let _ = t.app.on_gateway(Event::Disconnected { reason: "r".into(), sign_in: false });
        assert!(t.notice().is_some_and(|n| n.contains("接続が切れました")));
        assert_eq!(t.ids(), vec!["a", "b"]);
    }

    #[test]
    fn the_actions_of_a_conversation_removed_elsewhere_close() {
        let mut t = Bench::new();
        t.drain();
        t.app.calls.clear();
        t.send(ListMsg::Open("b".into()));
        t.changed();
        t.read(vec![listed("a", "朝の相談", 200.0)]);
        assert!(t.app.list.acting.is_none());
    }

    #[test]
    fn another_profiles_conversations_are_asked_for_by_name() {
        let mut t = Bench::new();
        let (id, params) = t.call("profiles.list");
        assert_eq!(params, json!({}));
        let profiles = json!([{"name": "default", "is_default": true}, {"name": "work", "is_default": false, "display_name": "仕事"}]);
        t.answer(id, Reply::Value(json!({"profiles": profiles})));
        t.drain();
        let _ = t.app.select("a".into());
        t.app.chat.composer = iced::widget::text_editor::Content::with_text("書きかけ");
        t.drain();
        t.send(ListMsg::Profile(Some("work".into())));
        assert!(t.app.selected.is_none() && t.app.sessions.is_empty());
        let (live, params) = t.call("session.list");
        assert_eq!(params["profile"], "work");
        t.answer(live, Reply::Sessions(vec![listed("w", "仕事の相談", 300.0)]));
        let (stored, params) = t.call("session.list");
        assert_eq!(params["profile"], "work");
        t.answer(stored, Reply::Sessions(Vec::new()));
        let _ = t.app.select("w".into());
        let (_, params) = t.call("session.resume");
        assert_eq!((params["session_id"].as_str(), params["profile"].as_str()), (Some("w"), Some("work")));
        // Nothing says when that profile's list changes, so the poll reads it.
        t.drain();
        t.app.calls.clear();
        t.send(ListMsg::Poll);
        assert_eq!(t.call("session.list").1["profile"], "work");
        // Back: the default is not named, and what was half typed is where it was.
        t.drain();
        t.send(ListMsg::Profile(None));
        let (_, params) = t.call("session.list");
        assert!(params.get("profile").is_none());
        let _ = t.app.select("a".into());
        assert_eq!(t.app.chat.composer.text(), "書きかけ");
    }

    #[test]
    fn a_profile_left_keeps_its_drafts_and_ends_its_subscriptions() {
        let mut t = Bench::new();
        t.drain();
        // A conversation not listed yet, with something typed, and one still being subscribed to.
        t.app.sessions.insert(0, SessionRow { id: "new".into(), ..SessionRow::default() });
        let _ = t.app.select("new".into());
        t.app.chat.composer = iced::widget::text_editor::Content::with_text("書きかけ");
        let (attach, _) = t.call("session.resume");
        t.send(ListMsg::Profile(Some("work".into())));
        t.drain();
        let snapshot = json!({"session_id": "new", "subscription_id": "sub", "replay_epoch": "e", "last_sequence": 0,
                              "execution_generation": 1, "running": false, "pending": [], "prompts": []});
        t.answer(attach, Reply::Value(snapshot));
        let (_, params) = t.call("session.detach");
        assert_eq!((params["session_id"].as_str(), params.get("profile")), (Some("new"), None), "where it began");
        // Back: it is still there, with what was typed.
        t.send(ListMsg::Profile(None));
        assert!(t.app.sessions.iter().any(|s| s.id == "new"));
        t.app.calls.clear();
        t.app.read_list();
        t.read(vec![listed("a", "朝の相談", 200.0)]);
        assert!(t.app.sessions.iter().any(|s| s.id == "new"));
    }

    #[test]
    fn a_conversation_is_moved_to_a_project() {
        let mut t = Bench::new();
        t.send(ListMsg::Open("a".into()));
        t.send(ListMsg::Projects);
        let (id, _) = t.call("projects.list");
        let projects = json!([{"id": "p_1", "name": "確認用", "archived": false}, {"id": "p_2", "name": "昔の", "archived": true}]);
        t.answer(id, Reply::Value(json!({"projects": projects})));
        assert_eq!(t.app.list.acting.as_ref().unwrap().step, Step::Projects(Some(vec![("p_1".into(), "確認用".into())])));
        t.send(ListMsg::Project(Membership::Assigned("p_1".into())));
        let (id, params) = t.call("session.mutate");
        assert_eq!(params["operation"], "sidebar");
        assert_eq!(params["payload"], json!({"project_membership": {"state": "assigned", "project_id": "p_1"}}));
        t.answer(id, Reply::Value(json!({"session_id": "a", "revision": 1})));
        let acting = t.app.list.acting.as_ref().unwrap();
        assert_eq!((acting.busy, acting.done), (false, Some("プロジェクトを変更しました")));
    }

    #[test]
    fn an_unread_conversation_whose_turn_failed_says_so() {
        let mut t = Bench::new();
        t.drain();
        t.changed();
        let grown = SessionRow { messages: 2, ..listed("a", "朝の相談", 300.0) };
        t.read(vec![grown.clone(), listed("b", "Build fix", 100.0)]);
        assert_eq!(t.app.marks.badge(&grown), Some(marks::Badge::Unread));
        let (id, params) = t.call("session.events.since");
        assert_eq!(params, json!({"session_id": "a"}));
        t.answer(id, Reply::Value(json!({"replay_epoch": "e", "latest_seq": 9, "snapshot_required": true, "events": []})));
        let (id, params) = t.call("session.events.since");
        assert_eq!((params["replay_epoch"].as_str(), params["last_sequence"].as_i64()), (Some("e"), Some(0)));
        let failed = json!({"type": "message.complete", "session_id": "a", "seq": 8, "replay_epoch": "e", "payload": {"status": "error"}});
        t.answer(id, Reply::Value(json!({"replay_epoch": "e", "latest_seq": 9, "snapshot_required": false, "events": [failed]})));
        assert_eq!(t.app.marks.badge(&grown), Some(marks::Badge::Failed));
        // Opened, it is read once its rows are in.
        let _ = t.app.update(Msg::Select("a".into()));
        assert_eq!(t.app.marks.badge(&grown), Some(marks::Badge::Failed), "not read before its rows are in");
        let (id, _) = t.call("session.transcript");
        let page = Page { session_id: "a".into(), rows: 0, entries: Vec::new(), trailing: Work::default(), next_cursor: None, reset: false, frame_bytes: 0, markdown: Vec::new() };
        t.answer(id, Reply::Transcript(Box::new(page)));
        // Any change of the screen is what marks it read.
        let _ = t.app.update(Msg::List(ListMsg::Search(String::new())));
        assert_eq!(t.app.marks.badge(&grown), None);
    }

    #[test]
    fn times_are_told_from_now() {
        let now = 40_000_000.0;
        for (before, told) in [(0.0, "たった今"), (59.0, "たった今"), (60.0, "1分前"), (3_600.0, "1時間前"), (86_400.0 * 2.0, "2日前"),
            (86_400.0 * 15.0, "2週間前"), (86_400.0 * 70.0, "2か月前"), (86_400.0 * 400.0, "1年前")] {
            assert_eq!(ago(now - before, now), told);
        }
        assert_eq!(ago(0.0, now), "");
        assert_eq!(ago(now + 30.0, now), "たった今", "a clock a little behind");
    }

    #[test]
    fn stored_chats_fill_the_list_when_cron_runs_crowd_session_list() {
        let mut t = Bench::new();
        t.changed();
        // session.list is crowded with cron runs and only 1 recent regular conversation.
        let recent = SessionRow { last_reply: "最新の返事".into(), ..listed("recent", "日次運用世話役", 500.0) };
        let cron = SessionRow { source: "cron".into(), ..listed("local-cron-1", "cron run", 490.0) };
        t.read(vec![recent, cron]);
        assert_eq!(t.ids(), ["recent"]);
        // /api/sessions?exclude_sources=cron supplies older non-cron conversations.
        let page0 = json!({
            "sessions": [
                {"id": "recent", "title": "日次運用世話役", "source": "gui", "message_count": 5, "last_active": 500.0},
                {"id": "older1", "title": "昔の相談", "source": "cli", "message_count": 8, "last_active": 200.0},
                {"id": "local-cron-2", "title": "should skip", "source": "cron", "message_count": 2, "last_active": 400.0}
            ],
            "total": 4,
            "limit": 100,
            "offset": 0
        });
        let epoch = t.app.image_epoch;
        let generation = t.app.generation;
        let sent = t.app.marks.stamp();
        let _ = t.app.update(Msg::StoredChats { offset: 0, result: Ok(page0), epoch, generation, sent });
        assert_eq!(t.ids(), ["recent", "older1"]);
        // The WS row wins for shared ids so last_reply is preserved.
        assert_eq!(t.app.listed_row("recent").unwrap().last_reply, "最新の返事");
        // Older chats loaded from /api/sessions are not marked unread.
        let older1 = t.app.listed_row("older1").unwrap().clone();
        assert!(t.app.marks.badge(&older1).is_none());
        assert_eq!(t.app.list.chats.next_offset, Some(3));
        // Next page appends and clears next_offset at the end.
        let page1 = json!({
            "sessions": [
                {"id": "older2", "title": "もっと昔", "source": "gui", "message_count": 3, "last_active": 100.0, "pinned": true}
            ],
            "total": 4,
            "limit": 100,
            "offset": 3
        });
        let sent = t.app.marks.stamp();
        let _ = t.app.update(Msg::StoredChats { offset: 3, result: Ok(page1), epoch, generation, sent });
        assert_eq!(t.ids(), ["older2", "recent", "older1"], "pinned first, then newest");
        assert_eq!(t.app.list.chats.next_offset, None);
        // Viewing and leaving a REST-only conversation settles its mark on the subsequent refresh.
        let _ = t.app.update(Msg::Select("older1".into()));
        let (id, _) = t.call("session.transcript");
        let page = Page { session_id: "older1".into(), rows: 0, entries: Vec::new(), trailing: Work::default(), next_cursor: None, reset: false, frame_bytes: 0, markdown: Vec::new() };
        t.answer(id, Reply::Transcript(Box::new(page)));
        // Mark the loaded conversation as viewed on screen before leaving it.
        let _ = t.app.update(Msg::List(ListMsg::Search(String::new())));
        let _ = t.app.update(Msg::Select("recent".into()));
        let sent_after_leave = t.app.marks.stamp();
        let refreshed = json!({
            "sessions": [
                {"id": "recent", "title": "日次運用世話役", "source": "gui", "message_count": 5, "last_active": 500.0},
                {"id": "older1", "title": "昔の相談", "source": "cli", "message_count": 10, "last_active": 250.0},
                {"id": "older2", "title": "もっと昔", "source": "gui", "message_count": 3, "last_active": 100.0, "pinned": true}
            ],
            "total": 3,
            "limit": 100,
            "offset": 0
        });
        let _ = t.app.update(Msg::StoredChats { offset: 0, result: Ok(refreshed), epoch, generation, sent: sent_after_leave });
        let older1_after = t.app.listed_row("older1").unwrap().clone();
        assert!(t.app.marks.badge(&older1_after).is_none(), "just-left REST-only chat settles read");
        // Removing a conversation removes it from StoredChats too.
        t.app.remove_conversation("older1");
        assert_eq!(t.ids(), ["older2", "recent"]);
        // Stale connection generation replies are ignored without overwriting current rows.
        t.app.generation += 1;
        let stale_gen = json!({"sessions": [{"id": "pre-disconnect", "title": "old", "last_active": 999.0}], "total": 1});
        let _ = t.app.update(Msg::StoredChats { offset: 0, result: Ok(stale_gen), epoch, generation, sent: t.app.marks.stamp() });
        assert_eq!(t.ids(), ["older2", "recent"]);
        // Stale epoch replies are ignored.
        t.app.forget_conversations();
        let stale = json!({"sessions": [{"id": "ghost", "title": "stale", "last_active": 999.0}], "total": 1});
        let _ = t.app.update(Msg::StoredChats { offset: 0, result: Ok(stale), epoch, generation: t.app.generation, sent: t.app.marks.stamp() });
        assert!(t.ids().is_empty());
    }

    #[test]
    fn list_visible_range_skips_offscreen_rows_with_spacers() {
        let spacing = 2.0;
        let heights = vec![54.0; 200];
        let full_height: f32 = heights.iter().sum::<f32>() + spacing * (heights.len() - 1) as f32;
        let (first, end, above, below) = list_visible_range(&heights, spacing, 0.0, 500.0);
        assert_eq!(first, 0);
        assert_eq!(above, 0.0);
        assert!(end < 30, "only top rows plus overscan built, got {end}");
        assert!(below > 0.0);
        // Rendered column height with spacers matches unvirtualized height exactly.
        let rendered_top = heights[first..end].iter().sum::<f32>() + below + spacing * (end - first) as f32;
        assert!((rendered_top - full_height).abs() < 0.01);
        let (first, end, above, below) = list_visible_range(&heights, spacing, 6_000.0, 500.0);
        assert!(first > 70 && end < 130, "middle slice only: {first}..{end}");
        assert!(above > 0.0 && below > 0.0);
        let children = (end - first) + 2; // above spacer + visible rows + below spacer
        let rendered_mid = above + heights[first..end].iter().sum::<f32>() + below + spacing * (children - 1) as f32;
        assert!((rendered_mid - full_height).abs() < 0.01);
        // Shrinking the list while offset is large still renders all matching rows.
        let short = vec![54.0; 3];
        let (first, end, above, below) = list_visible_range(&short, spacing, 6_000.0, 500.0);
        assert_eq!((first, end, above, below), (0, 3, 0.0, 0.0));
    }

    #[test]
    fn rest_finishing_before_first_ws_list_preserves_first_list_baseline() {
        let (mut app, _) = App::new(Options::default(), Instant::now());
        let (handle, mut rx) = Handle::detached();
        let _ = app.on_gateway(Event::Connected { handle, cookies: None });
        // REST /api/sessions arrives BEFORE the first WebSocket session.list finishes.
        let epoch = app.image_epoch;
        let generation = app.generation;
        let rest = json!({"sessions": [{"id": "chat-1", "title": "会話", "source": "gui", "message_count": 3, "last_active": 200.0}], "total": 1});
        let _ = app.update(Msg::StoredChats { offset: 0, result: Ok(rest), epoch, generation, sent: app.marks.stamp() });
        assert!(!app.marks.has_scope(), "REST must not create marks scope before first WS list");
        // Now the first WS list arrives with a cron run absent from REST.
        let mut next_call = || {
            while let Ok(c) = rx.try_recv() {
                let (id, method, _) = c.call();
                if method == "session.list" {
                    return id;
                }
            }
            panic!("missing session.list");
        };
        let live = next_call();
        let at = Instant::now();
        let _ = app.on_gateway(Event::Reply { id: live, reply: Reply::Sessions(Vec::new()), received: at, decoded: at });
        let stored = next_call();
        let cron = SessionRow { source: "cron".into(), messages: 2, ..listed("cron-1", "cron", 300.0) };
        let _ = app.on_gateway(Event::Reply { id: stored, reply: Reply::SessionPage(vec![cron.clone()], None), received: at, decoded: at });
        assert!(app.marks.badge(&cron).is_none(), "cron run must be baselined, not unread");
        // A brand-new conversation newer than the WS window arriving via REST is marked unread,
        // while an older conversation below the WS window is baselined as read.
        let rest2 = json!({
            "sessions": [
                {"id": "new-offline", "title": "新規", "source": "gui", "message_count": 2, "last_active": 500.0},
                {"id": "old-pushed", "title": "古い", "source": "gui", "message_count": 2, "last_active": 100.0}
            ],
            "total": 2
        });
        let _ = app.update(Msg::StoredChats { offset: 0, result: Ok(rest2), epoch, generation, sent: app.marks.stamp() });
        let new_row = app.listed_row("new-offline").unwrap().clone();
        let old_row = app.listed_row("old-pushed").unwrap().clone();
        assert_eq!(app.marks.badge(&new_row), Some(marks::Badge::Unread));
        assert!(app.marks.badge(&old_row).is_none());
    }

    #[test]
    fn revalidating_multi_page_stored_chats_stages_until_complete() {
        let mut t = Bench::new();
        let epoch = t.app.image_epoch;
        let generation = t.app.generation;
        // Pre-populate > CHAT_PAGE_LIMIT rows to simulate a reader scrolled into page 2.
        let initial: Vec<SessionRow> = (0..120).map(|i| listed(&format!("s{i}"), &format!("t{i}"), (1000 - i) as f64)).collect();
        t.app.list.chats.rows = initial;
        t.app.list.chats.fetched_offset = 120;
        t.app.list.chats.loaded = true;
        // Page 0 of a refresh arrives (only 100 rows, more on server): visible rows must not shrink yet.
        let page0_json: Vec<Value> = (0..100).map(|i| json!({"id": format!("s{i}"), "title": format!("t{i}"), "last_active": (1000 - i) as f64})).collect();
        let _ = t.app.update(Msg::StoredChats { offset: 0, result: Ok(json!({"sessions": page0_json, "total": 119})), epoch, generation, sent: t.app.marks.stamp() });
        assert_eq!(t.app.list.chats.rows.len(), 120, "displayed rows stay intact while staging");
        assert!(t.app.list.chats.recheck.is_some());
        // Deleting a staged row mid-revalidation removes it from staged rows too so it won't resurrect.
        t.app.remove_conversation("s0");
        // Page 1 arrives with 19 rows (1 deleted on server): now swaps atomically without s0.
        let page1_json: Vec<Value> = (100..119).map(|i| json!({"id": format!("s{i}"), "title": format!("t{i}"), "last_active": (1000 - i) as f64})).collect();
        let _ = t.app.update(Msg::StoredChats { offset: 100, result: Ok(json!({"sessions": page1_json, "total": 119})), epoch, generation, sent: t.app.marks.stamp() });
        assert_eq!(t.app.list.chats.rows.len(), 118);
        assert!(!t.app.list.chats.rows.iter().any(|r| r.id == "s0"), "deleted row stays removed");
        assert_eq!(t.app.list.chats.next_offset, None);
        assert!(t.app.list.chats.recheck.is_none());
    }
}
