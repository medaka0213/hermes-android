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
    Filter(Filter),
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
    /// The conversation's history summarised to free its context.
    Compress,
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
            Self::Compress => ("compress", json!({})),
            Self::Project(membership) => ("sidebar", json!({"project_membership": membership.wire()})),
        }
    }

    fn failed(&self, reason: &str) -> String {
        if reason == "session_busy" {
            return match self {
                Self::Branch(_) => "実行中の会話は分岐できません。返信が終わってから、もう一度試してください。".into(),
                Self::Compress => "実行中の会話は圧縮できません。返信が終わってから、もう一度試してください。".into(),
                _ => "実行中の会話は削除できません。停止してから、もう一度試してください。".into(),
            };
        }
        let what = match self {
            Self::Rename(_) => "名前を変更できませんでした",
            Self::Pin(_) => "ピン留めを変更できませんでした",
            Self::Archive => "アーカイブできませんでした",
            Self::Delete => "削除できませんでした",
            Self::Branch(_) => "分岐できませんでした",
            Self::Compress => "圧縮できませんでした",
            Self::Project(_) => "プロジェクトを移動できませんでした",
        };
        format!("{what}（{reason}）")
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

#[derive(Default)]
pub(super) struct List {
    query: String,
    filter: Filter,
    /// What the resident conversations are doing, as last asked.
    activities: HashMap<String, Activity>,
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
}

impl List {
    /// Nothing of another server's conversations.
    pub fn forget_server(&mut self) {
        *self = Self { query: std::mem::take(&mut self.query), filter: self.filter, ..Self::default() };
    }

    pub fn disconnected(&mut self) {
        self.activities.clear();
        self.stale = false;
        if let Some(acting) = self.acting.as_mut().filter(|a| a.busy) {
            acting.busy = false;
            acting.notice = Some("接続が切れました。変更されたかどうかは、一覧で確認してください。".into());
        }
    }
}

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

fn name_of(row: &SessionRow) -> String {
    let title = if row.title.is_empty() { &row.preview } else { &row.title };
    let title = one_line(title, TITLE_BYTES);
    if title.is_empty() { chat::UNTITLED.to_string() } else { title }
}

impl App {
    /// Whether the list is what the reader can see.
    pub(super) fn list_visible(&self) -> bool {
        !self.signing_in() && !(self.narrow() && self.thread_in_front())
    }

    /// Whether what the conversations are doing is worth asking for. A phone app out of sight
    /// asks nothing; a desktop window stays in view while another one has the focus.
    pub(super) fn polling(&self) -> bool {
        self.phase == Phase::Online && self.list_visible() && (self.focused || !self.opts.touch)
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
        let gone = self.list.acting.as_ref().is_some_and(|a| !a.busy && !self.sessions.iter().any(|s| s.id == a.session));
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

    /// The scheduled jobs, for the cron tab.
    pub(super) fn read_jobs(&mut self) {
        if self.calls.values().any(|c| matches!(c, Call::Jobs)) {
            return;
        }
        self.call("cron.manage", json!({"action": "list", "include_disabled": true}), Decode::Value, Call::Jobs);
    }

    pub(super) fn on_jobs(&mut self, reply: Reply) {
        const UNREADABLE: &str = "cron ジョブの一覧を読めませんでした。実行履歴だけを表示しています。";
        match reply {
            Reply::Value(result) => match transcript::cron_jobs(&result) {
                Some(jobs) => (self.list.jobs, self.list.jobs_error) = (Some(jobs), None),
                None => self.list.jobs_error = Some(UNREADABLE.into()),
            },
            Reply::Failed(_) => self.list.jobs_error = Some(UNREADABLE.into()),
            _ => {}
        }
    }

    /// A conversation is opened (here, or from a notification): the list behind it is the one it
    /// belongs to, so that going back lands on its job, or on the conversations.
    pub(super) fn reveal_in_list(&mut self, id: &str) {
        match transcript::cron_job_of(id) {
            Some(job) => (self.list.tab, self.list.job) = (Tab::Cron, Some(job.to_string())),
            None if self.sessions.iter().any(|s| s.id == id) => self.list.tab = Tab::Chats,
            None => {}
        }
        if self.list.tab == Tab::Cron && self.list.jobs.is_none() {
            self.read_jobs();
        }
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
                self.list.activities = activities;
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
        let mut rows: Vec<&SessionRow> = self
            .sessions
            .iter()
            .filter(|row| row.cron_job().is_none())
            .filter(|row| match self.list.filter {
                Filter::All => true,
                Filter::Active => self.activity(row) != Activity::Idle,
                Filter::Pinned => row.pinned,
            })
            .filter(|row| query.is_empty() || row.matches(&query))
            .collect();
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
                if tab == Tab::Cron {
                    self.read_jobs();
                }
                self.list.acting = None;
                return self.restore(Some(Scroller::List));
            }
            ListMsg::Job(job) => {
                self.list.job = job;
                self.list.acting = None;
                return self.restore(Some(Scroller::List));
            }
            ListMsg::Search(query) => self.list.query = query,
            ListMsg::Filter(filter) => self.list.filter = filter,
            ListMsg::Open(session) => {
                if self.gateway.is_some() && self.sessions.iter().any(|s| s.id == session) {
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
                let Some(acting) = self.list.acting.as_mut() else { return Task::none() };
                // From the whole stored title: what a label shows may be cut short.
                let row = self.sessions.iter().find(|s| s.id == acting.session);
                let title = row.map(|s| if s.title.is_empty() { name_of(s) } else { s.title.clone() }).unwrap_or_default();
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
            Reply::Stale { revision, generation } if !again => {
                let generation = matches!(change, Mutation::Delete | Mutation::Branch(_) | Mutation::Compress).then_some(generation);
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
        if matches!(change, Mutation::Branch(_) | Mutation::Compress) {
            self.note(&session, text);
        } else {
            // The panel shows the reason only while it is up: it was closed, or its conversation left
            // the list, so the reason goes where the list shows its errors.
            let up = self.sessions.iter().any(|r| r.id == session);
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
            Mutation::Compress => {
                self.read_list();
                if self.selected.as_deref() == Some(session) {
                    self.chat.notice = Some("会話を圧縮しました".into());
                    self.read_latest(session, Fetch::Refresh);
                }
                return Task::none();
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
                if let Some(thread) = self.thread.as_mut().filter(|t| t.session_id == session) {
                    thread.title = title;
                }
            }
            Mutation::Pin(pinned) => {
                if let Some(row) = self.sessions.iter_mut().find(|s| s.id == session) {
                    row.pinned = pinned;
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
        let width = if self.narrow() { Length::Fill } else { Length::Fixed(SIDEBAR_WIDTH) };
        if self.settings.shown {
            return panel(self.settings_view(), width);
        }
        let session = self.list.acting.as_ref().and_then(|a| Some((a, self.sessions.iter().find(|s| s.id == a.session)?)));
        if let Some((acting, row)) = session {
            // Not a scroller itself: the list's own one is made anew when it comes back.
            return panel(scrolled(self.actions(acting, row)), width);
        }
        // Where the connection stands stays in view; by touch the rest scrolls with the rows, so
        // that a short window (a phone on its side) is not all headings.
        let lost: Element<'_, Msg> = match &self.phase {
            Phase::Offline(reason) => column![
                text(reason.as_str()).size(12).style(text::danger),
                self.action(text("再接続").size(12), Msg::Reconnect, [4, 10]),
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
            (Some(error), _) => text(error.as_str()).size(11).style(text::danger).into(),
            (None, Some(r)) => text(format!(
                "前回の表示: {:.0} ms（{}・取得 {:.0} ms）",
                r.draw_ms,
                if r.cached { "キャッシュ" } else { "取得" },
                r.fetch_ms
            ))
            .size(11)
            .style(text::secondary)
            .into(),
            (None, None) => space::horizontal().into(),
        };
        panel(column![lost, body, footer].spacing(8).into(), width)
    }

    /// The account, the connection, a new conversation, the search and the filters.
    fn list_head(&self) -> Element<'_, Msg> {
        // Every part keeps its place, so that the search field keeps its focus (see
        // `composer_view`).
        let who = self.account.as_ref().map(|(endpoint, user)| format!("{user} @ {}", endpoint.host)).unwrap_or_default();
        let who = text(who).size(12).style(text::secondary).width(Fill);
        let show = Msg::Settings(settings::SettingsMsg::Show);
        let show = self.tappable(text("設定").size(12), show, true, Length::Shrink, self.target([4, 10], [10, 12]));
        let mut account = row![who, show].spacing(8).align_y(iced::Alignment::Center);
        if self.account.is_some() {
            let out = self.tappable(text("ログアウト").size(12), Msg::SignOut, true, Length::Shrink, self.target([4, 10], [10, 12]));
            account = account.push(out);
        }
        let status: Element<'_, Msg> = match &self.phase {
            Phase::Online => {
                let cron = self.sessions.iter().filter(|s| s.cron_job().is_some()).count();
                text(format!("接続中 · 会話 {} 件 · cron {cron} 件", self.sessions.len() - cron)).size(12).style(text::secondary).into()
            }
            Phase::Connecting => text("接続しています…").size(12).style(text::secondary).into(),
            _ => Column::new().into(),
        };
        let failed: Element<'_, Msg> = match &self.save_error {
            Some(error) => text(error.as_str()).size(11).style(text::danger).into(),
            None => Column::new().into(),
        };
        let new: Element<'_, Msg> = if self.gateway.is_some() {
            self.action(text("＋ 新しい会話").size(13), Msg::NewChat, [5, 10])
        } else {
            Column::new().into()
        };
        let search = text_input("会話を検索", &self.list.query)
            .on_input(|query| Msg::List(ListMsg::Search(query)))
            .size(14)
            .padding(self.target([6, 8], [10, 10]));
        let clear: Element<'_, Msg> = if self.list.query.is_empty() {
            Column::new().into()
        } else {
            let msg = Msg::List(ListMsg::Search(String::new()));
            self.tappable(text("×").size(16), msg, false, Length::Shrink, self.target([4, 8], [8, 12]))
        };
        let active = self.sessions.iter().filter(|s| s.cron_job().is_none() && self.activity(s) != Activity::Idle).count();
        let active = if active == 0 { "実行中・要対応".to_string() } else { format!("実行中・要対応 {active}") };
        let chip = |label: String, filter: Filter| {
            let msg = Msg::List(ListMsg::Filter(filter));
            let padding = self.target([4, 8], [9, 10]);
            let chosen = self.list.filter == filter;
            crate::access::choice(self.tappable(text(label).size(12), msg, chosen, Length::Shrink, padding), chosen)
        };
        let filters = row![
            chip("すべて".into(), Filter::All),
            chip(active, Filter::Active),
            chip("ピン留め".into(), Filter::Pinned),
        ]
        .spacing(4);
        let tab = |label: String, tab: Tab| {
            let msg = Msg::List(ListMsg::Tab(tab));
            let padding = self.target([4, 10], [9, 12]);
            let chosen = self.list.tab == tab;
            crate::access::choice(self.tappable(text(label).size(13), msg, chosen, Length::Shrink, padding), chosen)
        };
        let cron = self.sessions.iter().filter(|s| s.cron_job().is_some());
        let cron_count = cron.clone().count();
        let cron_marked = cron.filter(|s| self.marks.badge(s).is_some()).count();
        let cron_label = match (cron_count, cron_marked) {
            (0, _) => "cron".to_string(),
            (n, 0) => format!("cron {n}"),
            (n, m) => format!("cron {n} （要確認 {m}）"),
        };
        let tabs = row![tab("会話".into(), Tab::Chats), tab(cron_label, Tab::Cron)].spacing(4);
        let filters: Element<'_, Msg> = if self.list.tab == Tab::Chats { filters.into() } else { Column::new().into() };
        let search = row![search, clear].spacing(4).align_y(iced::Alignment::Center);
        column![account, status, failed, self.profile_chips(), self.shared_banner(), new, tabs, search, filters]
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
        if rows.is_empty() && !self.sessions.is_empty() {
            list = list.push(text("条件に一致する会話がありません").size(12).style(text::secondary));
        }
        for session in rows {
            list = list.push(self.session_entry(session, padding, now));
        }
        if let Some(error) = &self.list_error {
            list = list.push(text(error.as_str()).size(12).style(text::danger));
            // Connected, so the reconnect button is not there: ask for the list again here.
            if self.gateway.is_some() {
                list = list.push(self.action(text("一覧を読み直す").size(12), Msg::ReloadList, [4, 10]));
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
                Activity::Waiting => detail.push(text("要対応").size(11).style(text::warning)),
                Activity::Working => detail.push(text("実行中").size(11).style(text::success)),
                Activity::Idle => detail,
            };
            detail = match self.marks.badge(session) {
                Some(marks::Badge::Unread) => detail.push(text("● 未読").size(11)),
                Some(marks::Badge::Failed) => detail.push(text("失敗").size(11).style(text::danger)),
                None => detail,
            };
            let when = ago(session.last_active, now);
            let count = format!("{} 件", session.messages);
            let about = if when.is_empty() { count } else { format!("{when} · {count}") };
            detail = detail.push(text(about).size(11).style(text::secondary));
            let mut label = column![text(format!("{pin}{}", name_of(session))).size(14), detail].spacing(2);
            // Without the Markdown marks: it is read here, not rendered.
            let reply = one_line(&plain(&session.last_reply), REPLY_BYTES);
            if !reply.is_empty() {
                label = label.push(text(reply).size(11).style(text::secondary));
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
                entry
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
            list = list.push(text(error.as_str()).size(11).style(text::warning));
        }
        let jobs = self.cron_jobs();
        if let Some(chosen) = &self.list.job {
            let back = text("‹ cron ジョブ一覧").size(14);
            let back = self.tappable(back, Msg::List(ListMsg::Job(None)), false, Length::Shrink, self.target([4, 8], [12, 12]));
            let Some(job) = jobs.iter().find(|j| &j.id == chosen) else {
                // A job nothing is known of (removed, or not read yet): the way back.
                return column![back, text("このジョブの実行はありません").size(12).style(text::secondary)].spacing(8).into();
            };
            list = list.push(back).push(text(job.name.clone()).size(16));
            let mut about = column![].spacing(2);
            if let Some(info) = &job.info {
                about = about.push(text(format!("説明: {}", one_line(&info.prompt, TITLE_BYTES))).size(12));
                about = about.push(text(format!("スケジュール: {}", info.schedule)).size(12));
                if !info.next_run.is_empty() {
                    about = about.push(text(format!("次回: {}", info.next_run)).size(12).style(text::secondary));
                }
                about = about.push(text(format!("状態: {}", job.state_label())).size(12).style(if job.failed() { text::danger } else { text::secondary }));
            } else {
                about = about.push(text("ジョブの詳細は読めません（削除済みかもしれません）").size(12).style(text::secondary));
            }
            list = list.push(container(about).padding(self.target([4, 8], [8, 10])));
            list = list.push(text(format!("実行履歴 {} 件", job.runs.len())).size(12).style(text::secondary));
            let runs: Vec<&SessionRow> = job.runs.iter().copied().filter(|r| query.is_empty() || r.matches(&query)).collect();
            if runs.is_empty() {
                list = list.push(text("条件に一致する実行がありません").size(12).style(text::secondary));
            }
            for run in runs {
                list = list.push(self.session_entry(run, padding, now));
            }
            return list.width(Fill).into();
        }
        let shown: Vec<&JobView> = jobs
            .iter()
            .filter(|j| query.is_empty() || j.info.is_some_and(|i| i.matches(&query)) || j.name.to_lowercase().contains(&query))
            .collect();
        if shown.is_empty() {
            let none = if jobs.is_empty() { "cron の会話はまだありません" } else { "条件に一致するジョブがありません" };
            list = list.push(text(none).size(12).style(text::secondary));
        }
        for job in shown {
            let mut detail = row![].spacing(6);
            let marked = job.runs.iter().filter(|r| self.marks.badge(r).is_some()).count();
            if job.runs.iter().any(|r| self.activity(r) != Activity::Idle) {
                detail = detail.push(text("実行中").size(11).style(text::success));
            }
            if job.failed() {
                detail = detail.push(text("失敗").size(11).style(text::danger));
            }
            if marked > 0 {
                detail = detail.push(text(format!("● 要確認 {marked}")).size(11));
            }
            let last = job.runs.first().map_or(0.0, |r| r.last_active);
            let when = ago(last, now);
            let runs = format!("実行 {} 回", job.runs.len());
            let about = if when.is_empty() { runs } else { format!("最新 {when} · {runs}") };
            detail = detail.push(text(about).size(11).style(text::secondary));
            let mut label = column![text(job.name.clone()).size(14), detail].spacing(2);
            if let Some(info) = job.info {
                label = label.push(text(format!("{}{}", info.schedule, if info.enabled { "" } else { " · 一時停止中" })).size(11).style(text::secondary));
            }
            let msg = Msg::List(ListMsg::Job(Some(job.id.clone())));
            list = list.push(crate::access::choice(self.tappable(label, msg, false, Fill, padding), false));
        }
        if let Some(error) = &self.list_error {
            list = list.push(text(error.as_str()).size(12).style(text::danger));
        }
        list.width(Fill).into()
    }

    /// The jobs to list: those the Gateway knows, and those only the conversations tell of; the one
    /// with the latest run first, runs newest first.
    fn cron_jobs(&self) -> Vec<JobView<'_>> {
        let mut views: Vec<JobView<'_>> = self
            .list
            .jobs
            .iter()
            .flatten()
            .map(|info| JobView { id: info.id.clone(), name: job_name(info), info: Some(info), runs: Vec::new() })
            .collect();
        for run in self.sessions.iter().filter(|s| s.cron_job().is_some()) {
            let id = run.cron_job().unwrap_or_default();
            match views.iter_mut().find(|v| v.id == id) {
                Some(view) => view.runs.push(run),
                None => views.push(JobView { id: id.to_string(), name: format!("ジョブ {id}"), info: None, runs: vec![run] }),
            }
        }
        for view in &mut views {
            view.runs.sort_by(|a, b| b.last_active.total_cmp(&a.last_active));
        }
        // A job that has run goes before one that has not; stable within each.
        views.sort_by(|a, b| {
            let last = |v: &JobView<'_>| v.runs.first().map_or(f64::MIN, |r| r.last_active);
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
            Step::Projects(None) => panel.push(text("プロジェクトを読み込み中…").size(12).style(text::secondary)),
            Step::Projects(Some(projects)) => {
                for (id, name) in projects {
                    let into = ListMsg::Project(Membership::Assigned(id.clone()));
                    panel = panel.push(self.command(name.as_str(), choose(into), false));
                }
                if projects.is_empty() {
                    panel = panel.push(text("移せるプロジェクトがありません").size(12).style(text::secondary));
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
            panel = panel.push(text("送信中…").size(12).style(text::secondary));
        }
        if let Some(done) = acting.done {
            panel = panel.push(text(done).size(12).style(text::success));
        }
        if let Some(notice) = &acting.notice {
            panel = panel.push(text(notice.as_str()).size(12).style(text::danger));
        }
        panel.into()
    }
}

/// A cron job and its runs among the listed conversations.
struct JobView<'a> {
    id: String,
    name: String,
    info: Option<&'a CronJob>,
    runs: Vec<&'a SessionRow>,
}

impl JobView<'_> {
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
    fn cron_runs_are_kept_out_of_the_conversations_and_grouped_by_job() {
        let mut t = Bench::new();
        t.changed();
        t.read(vec![
            listed("a", "morning", 200.0),
            listed("cron_j1_20261218_070000", "run 2", 150.0),
            listed("cron_j1_20261217_070000", "run 1", 100.0),
            listed("cron_j2_20261218_030000", "backup", 120.0),
            listed("cron_?_unreadable", "odd", 90.0),
        ]);
        assert_eq!(t.ids(), ["a", "cron_?_unreadable"], "what cannot be told stays among the conversations");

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

        // Opened from elsewhere (a notification), a run shows its job; a conversation, the conversations.
        t.send(ListMsg::Tab(Tab::Chats));
        let _ = t.app.update(Msg::Select("cron_j2_20261218_030000".into()));
        assert_eq!((t.app.list.tab, t.app.list.job.as_deref()), (Tab::Cron, Some("j2")));
        let _ = t.app.update(Msg::Select("a".into()));
        assert_eq!(t.app.list.tab, Tab::Chats);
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
}
