//! Watching every conversation of an account without showing any: what a phone's notifications
//! come from.
//!
//! A [`Watcher`] follows the conversations that run (`session.resume`) for their questions,
//! approvals and replies, and finds the turns that came and went unseen with
//! `session.events.since`. It only reads; nothing is answered or sent. What it has said already is
//! in its [`Memory`], so that nothing is said twice, also after a restart.
//!
//! [`run`] keeps one connection for it, reconnecting when it drops. What shows an alert and keeps
//! the sign-in is the platform's part (a [`Host`]).

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Duration;

use futures_util::SinkExt;
use serde_json::{Map, Value, json};

use crate::gateway::{self, Decode, Event, Handle, Reply};
use crate::live::{GatewayEvent, Live, Prompt, PromptKind};
use crate::net::{Auth, Cookies, Endpoint};
use crate::session::{SavedLogin, account_context, chosen_profile};
use crate::transcript::{self, SessionRow};

/// How often everything is compared again, to cover a change that was not told.
const RECONCILE: Duration = Duration::from_secs(120);
/// For a profile that is not the server's default, whose changes the Gateway does not announce.
const RECONCILE_UNANNOUNCED: Duration = Duration::from_secs(30);
/// Changes told close together are looked at once.
const SETTLE: Duration = Duration::from_millis(350);
const RETRY_FIRST: Duration = Duration::from_secs(2);
const RETRY_MAX: Duration = Duration::from_secs(120);
const LIST_LIMIT: u64 = 200;
/// Characters of a notification's text.
const BODY_CHARS: usize = 240;
/// Bytes of a streamed reply kept, for an end that carries no text.
const STREAM_KEEP: usize = 1200;
/// Alerts remembered for each conversation, and conversations remembered.
const STAMPS: usize = 8;
const REMEMBERED: usize = 500;
/// Events kept while a conversation is being subscribed to.
const EARLY: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Reply,
    Failed,
    Question,
    Approval,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    pub session: String,
    pub kind: Kind,
    /// The conversation's name; empty when it has none.
    pub title: String,
    /// What was said or asked, as plain text; may be empty.
    pub body: String,
}

/// Why a call was made.
#[derive(Debug, Clone, PartialEq)]
pub enum Purpose {
    /// The running conversations.
    List,
    /// The saved ones, after these running ones.
    Saved(Vec<SessionRow>),
    Attach(String),
    /// The events since what was seen (`seen`: its epoch and sequence when asked), for a
    /// conversation listed as `row`. `from_start` once it is asked from the beginning of its
    /// current epoch.
    Since { row: Box<Row>, from_start: bool, seen: (String, i64) },
    Ignore,
}

/// What a list said about a conversation that was not running.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub id: String,
    pub messages: u64,
    pub active: f64,
    pub last_reply: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Call { method: &'static str, params: Value, purpose: Purpose },
    Alert(Alert),
    /// The question this conversation was alerted for is settled.
    Cancel(String),
}

/// What was last seen of a conversation.
#[derive(Debug, Clone, Default, PartialEq)]
struct Known {
    epoch: String,
    seq: i64,
    messages: u64,
    active: f64,
    /// The newest last.
    stamps: VecDeque<String>,
    /// The question the alert shown now is for.
    asking: Option<String>,
    /// The running turn's failure was told by its `error`: its completion does not tell it again,
    /// also when that is read after a reconnect.
    failing: Option<i64>,
    /// Where a replay that failed was asked from: asked again from there, however far the
    /// subscription has gone since.
    behind: Option<(String, i64)>,
}

/// What survives a restart.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Memory {
    /// Whose conversations these are.
    account: String,
    /// The conversations there have been listed once: a new one from now on is news.
    ready: bool,
    /// The newest activity listed so far, by the server's clock: a conversation not seen before
    /// is news only past this, so an old one coming into the listed window is not.
    newest: Option<f64>,
    sessions: HashMap<String, Known>,
}

impl Memory {
    pub fn to_json(&self) -> String {
        let sessions: Map<String, Value> = self
            .sessions
            .iter()
            .map(|(id, k)| {
                let known = json!({"epoch": k.epoch, "seq": k.seq, "messages": k.messages, "active": k.active,
                                   "stamps": k.stamps, "asking": k.asking, "behind": k.behind, "failing": k.failing});
                (id.clone(), known)
            })
            .collect();
        json!({"v": 1, "account": self.account, "ready": self.ready, "newest": self.newest, "sessions": sessions}).to_string()
    }

    /// Empty for anything [`Self::to_json`] did not write.
    pub fn from_json(data: &str) -> Self {
        let Ok(value) = serde_json::from_str::<Value>(data) else { return Self::default() };
        if value.get("v").and_then(Value::as_u64) != Some(1) {
            return Self::default();
        }
        let sessions = value.get("sessions").and_then(Value::as_object);
        let sessions = sessions
            .into_iter()
            .flatten()
            .map(|(id, k)| {
                let known = Known {
                    epoch: text(k, "epoch").into(),
                    seq: k.get("seq").and_then(Value::as_i64).unwrap_or(0),
                    messages: k.get("messages").and_then(Value::as_u64).unwrap_or(0),
                    active: k.get("active").and_then(Value::as_f64).unwrap_or(0.0),
                    stamps: k.get("stamps").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect(),
                    asking: k.get("asking").and_then(Value::as_str).map(str::to_string),
                    failing: k.get("failing").and_then(Value::as_i64),
                    behind: k.get("behind").and_then(|b| Some((b.get(0)?.as_str()?.to_string(), b.get(1)?.as_i64()?))),
                };
                (id.clone(), known)
            })
            .collect();
        let ready = value.get("ready").and_then(Value::as_bool).unwrap_or(false);
        let newest = value.get("newest").and_then(Value::as_f64);
        Self { account: text(&value, "account").into(), ready, newest, sessions }
    }
}

/// A conversation followed because it runs.
#[derive(Debug, Default)]
struct Sub {
    /// Empty until `session.resume` answers.
    subscription: String,
    epoch: String,
    seq: i64,
    /// The first of the reply being streamed.
    streamed: String,
    /// Events that came before the answer did.
    early: Vec<GatewayEvent>,
    /// The turn's failure was told by an `error` event, so its completion does not tell it again.
    erred: bool,
}

#[derive(Debug, Default)]
pub struct Watcher {
    memory: Memory,
    attached: HashMap<String, Sub>,
    /// Conversations whose unseen events are being read.
    catching: HashSet<String>,
    /// The questions and approvals a subscribed conversation still waits on.
    open: HashMap<String, Vec<Prompt>>,
    titles: HashMap<String, String>,
    /// The listed conversations that are cron runs: their failures and silent ends are not told.
    cron: HashSet<String>,
    /// The newest turn end alerted from a subscription on this connection, as (epoch, sequence):
    /// a replay that answers later must not put an older one in its notification's place.
    told: HashMap<String, (String, i64)>,
    listing: bool,
    /// Asked to compare again while comparing.
    again: bool,
    /// The list changed: compare soon.
    changed: bool,
    /// The memory changed since it was last taken.
    dirty: bool,
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

impl Watcher {
    pub fn new(memory: Memory) -> Self {
        Self { memory, ..Self::default() }
    }

    pub fn memory(&self) -> &Memory {
        &self.memory
    }

    /// Forgets another account's conversations: all of this one's would pass for news.
    pub fn for_account(&mut self, account: &str) {
        if self.memory.account != account {
            *self = Self { memory: Memory { account: account.into(), ..Memory::default() }, dirty: true, ..Self::default() };
        }
    }

    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// A new connection: nothing is subscribed to or on its way.
    pub fn connected(&mut self) -> Vec<Step> {
        self.attached.clear();
        self.open.clear();
        self.catching.clear();
        self.told.clear();
        self.listing = false;
        self.again = false;
        self.reconcile()
    }

    /// Compares the conversations there with what was seen of them.
    pub fn reconcile(&mut self) -> Vec<Step> {
        if self.listing {
            self.again = true;
            return Vec::new();
        }
        self.listing = true;
        let params = json!({"scope": "live", "limit": LIST_LIMIT, "picker": true});
        vec![Step::Call { method: "session.list", params, purpose: Purpose::List }]
    }

    pub fn reply(&mut self, purpose: Purpose, result: Result<Value, String>) -> Vec<Step> {
        match purpose {
            Purpose::List => self.running_listed(result),
            Purpose::Saved(running) => self.listed(running, result),
            Purpose::Attach(session) => self.on_attached(session, result),
            Purpose::Since { row, from_start, seen } => self.on_since(*row, from_start, seen, result),
            Purpose::Ignore => Vec::new(),
        }
    }

    /// The saved conversations are read after the running ones: one that ended while nothing
    /// was received is only among them.
    fn running_listed(&mut self, result: Result<Value, String>) -> Vec<Step> {
        match result.ok().as_ref().and_then(transcript::sessions) {
            Some(running) => {
                let params = json!({"scope": "stored", "limit": LIST_LIMIT, "picker": true});
                vec![Step::Call { method: "session.list", params, purpose: Purpose::Saved(running) }]
            }
            None => self.compared(),
        }
    }

    fn listed(&mut self, mut rows: Vec<SessionRow>, result: Result<Value, String>) -> Vec<Step> {
        let mut steps = Vec::new();
        if let Some(saved) = result.ok().as_ref().and_then(transcript::sessions) {
            let at: HashMap<String, usize> = rows.iter().enumerate().map(|(i, r)| (r.id.clone(), i)).collect();
            for row in saved {
                match at.get(&row.id) {
                    None => rows.push(row),
                    // It ended between the two reads: the later news wins.
                    Some(&i) if row.last_active > rows[i].last_active => rows[i] = row,
                    Some(_) => {}
                }
            }
            let before = (self.memory.ready, self.memory.newest, self.memory.sessions.len());
            let newest = self.memory.newest;
            for row in &rows {
                self.compare(row, newest, &mut steps);
            }
            self.memory.ready = true;
            self.memory.newest = Some(rows.iter().map(|r| r.last_active).fold(newest.unwrap_or(0.0), f64::max));
            self.prune(&rows);
            // Most comparisons find nothing new, and nothing is written then.
            self.dirty |= before != (self.memory.ready, self.memory.newest, self.memory.sessions.len());
        }
        steps.extend(self.compared());
        steps
    }

    /// A comparison is over: one asked for meanwhile is made now.
    fn compared(&mut self) -> Vec<Step> {
        self.listing = false;
        if std::mem::take(&mut self.again) { self.reconcile() } else { Vec::new() }
    }

    fn compare(&mut self, row: &SessionRow, newest: Option<f64>, steps: &mut Vec<Step>) {
        let id = &row.id;
        let name = if row.title.is_empty() { &row.preview } else { &row.title };
        if !name.is_empty() {
            self.titles.insert(id.clone(), name.clone());
        }
        if row.is_cron() {
            self.cron.insert(id.clone());
        }
        let known = self.memory.sessions.get(id);
        let moved = match known {
            Some(known) => row.messages != known.messages || row.last_active > known.active,
            None => self.memory.ready && newest.is_some_and(|newest| row.last_active > newest),
        };
        let cursor = known.is_some_and(|k| !k.epoch.is_empty());
        let behind = known.is_some_and(|k| k.behind.is_some());
        let listed = Row { id: id.clone(), messages: row.messages, active: row.last_active, last_reply: row.last_reply.clone() };
        if row.running {
            if !self.attached.contains_key(id) {
                // A turn may have ended and another begun since it was seen: what was missed is
                // read from there, before the subscription moves on.
                if behind || (moved && cursor) {
                    steps.extend(self.catch_up(listed));
                }
                steps.push(self.attach(id));
            } else if behind {
                steps.extend(self.catch_up(listed));
            }
            return;
        }
        // It asks nothing now: an answer given elsewhere may not have been heard here.
        steps.extend(self.withdraw(id));
        match self.attached.get(id) {
            Some(sub) if sub.subscription.is_empty() => return,
            // Its end was not heard: the subscription goes and what was missed is read.
            Some(_) => steps.extend(self.detach(id)),
            None => {}
        }
        if moved || behind {
            steps.extend(self.catch_up(listed));
        } else {
            self.memory.sessions.entry(listed.id).or_insert(Known { messages: listed.messages, active: listed.active, ..Known::default() });
        }
    }

    /// Takes back the alert for a question or approval that waits no more.
    fn withdraw(&mut self, session: &str) -> Option<Step> {
        self.open.remove(session);
        self.memory.sessions.get_mut(session)?.asking.take()?;
        self.dirty = true;
        Some(Step::Cancel(session.to_string()))
    }

    /// The prompt the alert was for is settled: one still waiting takes its place, or it goes.
    fn settled(&mut self, session: &str) -> Option<Step> {
        self.memory.sessions.get_mut(session)?.asking.take()?;
        self.dirty = true;
        match self.open.get(session).and_then(|open| open.last()).cloned() {
            // Told before, when it may have made way for the one just settled: shown again.
            Some(next) => {
                let (kind, body) = words(&next);
                self.memory.sessions.entry(session.to_string()).or_default().asking = Some(next.id);
                let title = self.title_of(session);
                Some(Step::Alert(Alert { session: session.to_string(), kind, title, body }))
            }
            None => Some(Step::Cancel(session.to_string())),
        }
    }

    fn title_of(&self, session: &str) -> String {
        self.titles.get(session).map(|t| cut(t.trim(), 80)).unwrap_or_default()
    }

    /// Keeps what is remembered bounded: conversations no longer listed go first.
    fn prune(&mut self, rows: &[SessionRow]) {
        if self.memory.sessions.len() <= REMEMBERED {
            return;
        }
        let listed: HashSet<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        self.memory.sessions.retain(|id, _| listed.contains(id.as_str()));
    }

    fn attach(&mut self, session: &str) -> Step {
        self.attached.insert(session.to_string(), Sub::default());
        let params = json!({"session_id": session, "omit_messages": true});
        Step::Call { method: "session.resume", params, purpose: Purpose::Attach(session.to_string()) }
    }

    fn detach(&mut self, session: &str) -> Option<Step> {
        let sub = self.attached.remove(session).filter(|s| !s.subscription.is_empty())?;
        let params = json!({"session_id": session, "subscription_id": sub.subscription});
        Some(Step::Call { method: "session.detach", params, purpose: Purpose::Ignore })
    }

    fn catch_up(&mut self, row: Row) -> Option<Step> {
        if !self.catching.insert(row.id.clone()) {
            return None;
        }
        let mut params = json!({"session_id": row.id});
        // Kept from now until it is answered: the subscription goes further meanwhile, and the
        // connection may drop first.
        let known = self.memory.sessions.entry(row.id.clone()).or_default();
        let current = (known.epoch.clone(), known.seq);
        let seen = known.behind.get_or_insert(current).clone();
        self.dirty = true;
        if !seen.0.is_empty() {
            params["replay_epoch"] = json!(seen.0);
            params["last_sequence"] = json!(seen.1);
        }
        let purpose = Purpose::Since { row: Box::new(row), from_start: false, seen };
        Some(Step::Call { method: "session.events.since", params, purpose })
    }

    fn on_since(&mut self, row: Row, from_start: bool, seen: (String, i64), result: Result<Value, String>) -> Vec<Step> {
        let Ok(result) = result else {
            // Asked again at the next comparison, from the same place.
            self.catching.remove(&row.id);
            return Vec::new();
        };
        // The failure mark a replay leaves behind, from where the conversation stood before it.
        let mut carried = self.memory.sessions.get(&row.id).and_then(|k| k.failing);
        let epoch = text(&result, "replay_epoch").to_string();
        let latest = result.get("latest_seq").and_then(Value::as_i64).unwrap_or(0);
        let missing = result.get("snapshot_required").and_then(Value::as_bool).unwrap_or(false);
        let known = self.memory.sessions.get(&row.id).cloned();
        // Nothing seen of it, or of this epoch: the whole of the current one is asked for.
        if missing && !from_start && !epoch.is_empty() && seen.0 != epoch {
            let params = json!({"session_id": row.id, "replay_epoch": epoch, "last_sequence": 0});
            let purpose = Purpose::Since { row: Box::new(row), from_start: true, seen };
            return vec![Step::Call { method: "session.events.since", params, purpose }];
        }
        self.catching.remove(&row.id);
        let mut steps = Vec::new();
        // A question it asks now is newer than anything that was missed, and keeps its alert.
        if self.attached.contains_key(&row.id) && known.as_ref().is_some_and(|k| k.asking.is_some()) {
        } else if missing {
            // The events are gone: the list's own words are all there is, and they are not newer
            // than an end already heard.
            let grew = known.as_ref().is_none_or(|k| row.messages > k.messages);
            if grew && self.unwanted(&row.id, Kind::Reply, &row.last_reply) {
                steps.extend(self.withdraw(&row.id));
            } else if grew && !row.last_reply.is_empty() && !self.told.contains_key(&row.id) {
                let stamp = format!("count:{}", row.messages);
                steps.extend(self.alert(&row.id, stamp, Kind::Reply, plain(&row.last_reply)));
            }
        } else {
            let after = if seen.0 == epoch { seen.1 } else { 0 };
            let frames = result.get("events").and_then(Value::as_array).into_iter().flatten();
            let mut missed: Vec<GatewayEvent> =
                frames.filter_map(GatewayEvent::from_params).filter(|e| e.seq.is_some_and(|s| s > after)).collect();
            // In the order they came, as the subscription hears them: a failure told by its error
            // is not told again by its completion, and a turn begun since is another one.
            missed.retain(|e| match e.kind.as_str() {
                "message.start" => {
                    carried = None;
                    true
                }
                "error" => {
                    carried = e.seq;
                    true
                }
                "message.complete" => !(carried.take().is_some() && news(e) == Some(Kind::Failed)),
                _ => true,
            });
            // Suppressed above, in order: what the mark said before is not asked of the news below.
            if let Some(known) = self.memory.sessions.get_mut(&row.id) {
                known.failing = None;
            }
            // Only its count was known: the turns before that are not news, however far back the
            // replay goes.
            if let Some(known) = known.as_ref().filter(|_| seen.0.is_empty()) {
                let turns = row.messages.saturating_sub(known.messages).div_ceil(2).max(1) as usize;
                let starts: Vec<usize> = missed.iter().enumerate().filter(|(_, e)| e.kind == "message.start").map(|(i, _)| i).collect();
                if starts.len() > turns {
                    missed.drain(..starts[starts.len() - turns]);
                }
            }
            let newer = self.told.get(&row.id).filter(|told| told.0 == epoch).map_or(i64::MIN, |told| told.1);
            match last_news(missed.into_iter()).filter(|end| end.seq.unwrap_or_default() > newer) {
                Some(end) if end.kind == "error" => steps.extend(self.broke(&row.id, &end)),
                Some(end) => steps.extend(self.ended(&row.id, &end, "")),
                None => {}
            }
        }
        let known = self.memory.sessions.entry(row.id).or_default();
        // A subscription may have gone further meanwhile.
        known.seq = if known.epoch == epoch { known.seq.max(latest) } else { latest };
        known.behind = None;
        known.failing = carried;
        (known.epoch, known.messages, known.active) = (epoch, row.messages, row.active);
        self.dirty = true;
        steps
    }

    fn on_attached(&mut self, session: String, result: Result<Value, String>) -> Vec<Step> {
        let snapshot = result.ok();
        let live = snapshot.as_ref().and_then(Live::from_snapshot);
        let (Some(snapshot), Some(live)) = (snapshot.as_ref(), live) else {
            self.attached.remove(&session);
            return Vec::new();
        };
        let Some(sub) = self.attached.get_mut(&session) else { return Vec::new() };
        sub.subscription = live.subscription_id.clone();
        sub.epoch = text(snapshot, "replay_epoch").into();
        sub.seq = snapshot.get("last_sequence").and_then(Value::as_i64).unwrap_or(-1);
        let (epoch, seq) = (sub.epoch.clone(), sub.seq);
        let early = std::mem::take(&mut sub.early);
        let mut steps = Vec::new();
        // Answered or withdrawn while it was not heard: its alert is for nothing now.
        self.open.insert(session.clone(), live.prompts.clone());
        let asked = self.memory.sessions.get(&session).and_then(|k| k.asking.as_ref());
        let answered = asked.is_some_and(|asked| !live.prompts.iter().any(|p| &p.id == asked));
        let mut told = Vec::new();
        for prompt in &live.prompts {
            told.extend(self.asked(&session, prompt));
        }
        // What the alert was for is answered, and nothing new took its place.
        if answered && told.is_empty() {
            steps.extend(self.settled(&session));
        }
        steps.extend(told);
        for event in early {
            steps.extend(self.event(&event));
        }
        if live.running || !live.prompts.is_empty() {
            let known = self.memory.sessions.entry(session).or_default();
            if known.epoch != epoch {
                (known.epoch, known.seq) = (epoch, seq);
                self.dirty = true;
            }
        } else if self.attached.contains_key(&session) {
            // It ended between the list and the subscription: the next comparison reads its end.
            steps.extend(self.detach(&session));
            self.again = false;
            steps.extend(self.reconcile());
        }
        steps
    }

    pub fn event(&mut self, event: &GatewayEvent) -> Vec<Step> {
        if event.kind == "sessions.changed" {
            self.changed = true;
            return Vec::new();
        }
        let id = event.session_id.clone();
        if event.kind == "session.title" {
            let title = text(&event.payload, "title");
            if !title.is_empty() {
                self.titles.insert(id.clone(), title.to_string());
            }
        }
        let Some(sub) = self.attached.get_mut(&id) else { return Vec::new() };
        if sub.subscription.is_empty() {
            if sub.early.len() < EARLY && event.kind != "message.delta" && event.kind != "thinking.delta" {
                sub.early.push(event.clone());
            }
            return Vec::new();
        }
        if event.kind == "session.replay_gap" || event.kind == "session.reclaimed" {
            // The server's side of the subscription is over: only a new one brings it back. What
            // came between is read from where it was heard up to.
            self.attached.remove(&id);
            let known = self.memory.sessions.entry(id.clone()).or_default();
            let cursor = (known.epoch.clone(), known.seq);
            known.behind.get_or_insert(cursor);
            self.dirty = true;
            let mut steps = vec![self.attach(&id)];
            steps.extend(self.reconcile());
            return steps;
        }
        if let Some(seq) = event.seq {
            if event.replay_epoch == sub.epoch && seq <= sub.seq {
                return Vec::new();
            }
            sub.seq = seq;
            sub.epoch = event.replay_epoch.clone();
            let known = self.memory.sessions.entry(id.clone()).or_default();
            (known.epoch, known.seq) = (sub.epoch.clone(), seq);
        }
        let mut steps = Vec::new();
        match event.kind.as_str() {
            "message.start" => {
                sub.streamed.clear();
                sub.erred = false;
                if let Some(known) = self.memory.sessions.get_mut(&id) {
                    known.failing = None;
                }
            }
            "message.delta" => {
                if sub.streamed.len() < STREAM_KEEP {
                    sub.streamed.push_str(text(&event.payload, "text"));
                }
            }
            "message.complete" => {
                let streamed = std::mem::take(&mut sub.streamed);
                if !(std::mem::take(&mut sub.erred) && news(event) == Some(Kind::Failed)) {
                    steps.extend(self.ended(&id, event, &streamed));
                    // Also when it is not worth an alert: an older end is not told after it.
                    if news(event).is_some() {
                        self.told_of(&id, event);
                    }
                }
                steps.extend(self.detach(&id));
                self.dirty = true;
            }
            // A turn that failed without a completion, or before it.
            "error" => {
                sub.erred = true;
                steps.extend(self.broke(&id, event));
                self.told_of(&id, event);
                self.dirty = true;
            }
            "approval.request" | "clarify.request" => {
                if let Some(prompt) = prompt_of(event) {
                    let open = self.open.entry(id.clone()).or_default();
                    open.retain(|p| p.id != prompt.id);
                    open.push(prompt.clone());
                    steps.extend(self.asked(&id, &prompt));
                }
            }
            "approval.settled" | "approval.cancelled" | "clarify.settled" => {
                let settled = text(&event.payload, "prompt_id");
                if let Some(open) = self.open.get_mut(&id) {
                    open.retain(|p| p.id != settled);
                }
                if self.memory.sessions.get(&id).is_some_and(|k| k.asking.as_deref() == Some(settled)) {
                    steps.extend(self.settled(&id));
                }
            }
            _ => {}
        }
        steps
    }

    fn told_of(&mut self, session: &str, event: &GatewayEvent) {
        self.told.insert(session.to_string(), (event.replay_epoch.clone(), event.seq.unwrap_or_default()));
    }

    /// The alert for a turn's end; a turn the reader stopped says nothing.
    fn ended(&mut self, session: &str, event: &GatewayEvent, streamed: &str) -> Option<Step> {
        let payload = &event.payload;
        let kind = news(event)?;
        let body = if kind == Kind::Failed {
            let surface = payload.get("error_surface").map_or("", |s| text(s, "message"));
            [surface, text(payload, "error"), text(payload, "text"), text(payload, "failure_reason")]
                .into_iter()
                .find(|s| !s.is_empty())
                .unwrap_or_default()
        } else {
            [text(payload, "text"), text(payload, "rendered"), streamed].into_iter().find(|s| !s.is_empty()).unwrap_or_default()
        };
        let told = self.memory.sessions.get_mut(session).is_some_and(|k| k.failing.take().is_some());
        if told && kind == Kind::Failed {
            return None;
        }
        if self.unwanted(session, kind, body) {
            return self.withdraw(session);
        }
        let admission = text(payload, "admission_id");
        let stamp = if admission.is_empty() {
            format!("end:{}:{}", event.replay_epoch, event.seq.unwrap_or_default())
        } else {
            format!("end:{admission}")
        };
        let body = plain(body);
        self.alert(session, stamp, kind, body)
    }

    /// The alert for an `error` event.
    fn broke(&mut self, session: &str, event: &GatewayEvent) -> Option<Step> {
        let stamp = format!("error:{}:{}", event.replay_epoch, event.seq.unwrap_or_default());
        let body = text(&event.payload, "message");
        let step = if self.unwanted(session, Kind::Failed, body) {
            self.withdraw(session)
        } else {
            self.alert(session, stamp, Kind::Failed, plain(body))
        };
        self.memory.sessions.entry(session.to_string()).or_default().failing = event.seq;
        step
    }

    /// Whether a turn's end is not worth an alert: a cron run that failed (the list of jobs shows
    /// it) or that says it has nothing to report. `body` is as the server gave it.
    fn unwanted(&self, session: &str, kind: Kind, body: &str) -> bool {
        self.cron.contains(session) && (kind == Kind::Failed || body.trim_start().starts_with(CRON_FAILURE) || silent(body))
    }

    fn asked(&mut self, session: &str, prompt: &Prompt) -> Option<Step> {
        let (kind, body) = words(prompt);
        let stamp = format!("ask:{}:{}", prompt.generation, prompt.id);
        let step = self.alert(session, stamp, kind, body)?;
        self.memory.sessions.entry(session.to_string()).or_default().asking = Some(prompt.id.clone());
        Some(step)
    }

    /// One alert for `stamp`, however often it is come upon.
    fn alert(&mut self, session: &str, stamp: String, kind: Kind, body: String) -> Option<Step> {
        let known = self.memory.sessions.entry(session.to_string()).or_default();
        if known.stamps.contains(&stamp) {
            return None;
        }
        known.stamps.push_back(stamp);
        while known.stamps.len() > STAMPS {
            known.stamps.pop_front();
        }
        known.asking = None;
        self.dirty = true;
        let title = self.title_of(session);
        Some(Step::Alert(Alert { session: session.to_string(), kind, title, body }))
    }
}

/// What a cron run's reply begins with when the agent itself says the job failed.
const CRON_FAILURE: &str = "[CRON_FAILURE]";
/// What a reply says for "nothing to report". The bracketed ones may be followed by a note.
const SILENCE: [&str; 10] =
    ["[SILENT]", "[静默]", "[沉默]", "[审核]", "SILENT", "NO_REPLY", "NO REPLY", "静默", "沉默", "审核"];

/// Whether a cron run's reply is one the Gateway does not deliver either (its
/// `is_autonomous_silence_response`): a marker as the whole reply, as its first or last line, or a
/// bracketed one that opens it. One in the middle of a sentence is part of a report.
fn silent(reply: &str) -> bool {
    let visible = |c: &char| !matches!(*c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{feff}');
    let reply: String = reply.chars().filter(visible).collect();
    // One space between words, none just inside brackets, no emphasis or code marks around.
    let bare = |part: &str| {
        let words = part.to_uppercase().split_whitespace().collect::<Vec<_>>().join(" ");
        let words = words.replace("[ ", "[").replace(" ]", "]");
        words.trim_matches(|c: char| !c.is_alphanumeric() && c != '[' && c != ']').to_string()
    };
    let whole = bare(&reply);
    let mut lines = reply.lines().filter(|line| line.chars().any(|c| c.is_alphanumeric()));
    let first = lines.next();
    let edges = [first, lines.next_back()];
    SILENCE.iter().any(|marker| marker.starts_with('[') && whole.starts_with(marker))
        || SILENCE.contains(&whole.as_str())
        || edges.into_iter().flatten().any(|line| SILENCE.contains(&bare(line).as_str()))
        || misspelt(&whole)
}

/// `[SILENT]` alone, with one letter dropped, added, changed or swapped with the next.
fn misspelt(reply: &str) -> bool {
    let Some(word) = reply.strip_prefix('[').map(|rest| rest.strip_suffix(']').unwrap_or(rest)) else { return false };
    let (word, right): (Vec<char>, Vec<char>) = (word.chars().collect(), "SILENT".chars().collect());
    let same = |a: &[char], b: &[char]| a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let start = same(&word, &right);
    let (word, right) = (&word[start..], &right[start..]);
    match (word, right) {
        ([], []) => true,
        ([a, b, word @ ..], [c, d, right @ ..]) if a == d && b == c && word == right => true,
        _ => {
            let rest = |part: &[char]| part.get(1..).map(<[char]>::to_vec);
            rest(word).is_some_and(|w| w == right || Some(w) == rest(right)) || rest(right).is_some_and(|r| r == word)
        }
    }
}

/// Whether the last turn that ended in these replayed events (`session.events.since`) failed.
/// One stopped after a failure did not.
pub fn ended_in_failure(replay: &Value) -> bool {
    let frames = replay.get("events").and_then(Value::as_array).into_iter().flatten();
    let mut failed = false;
    for event in frames.filter_map(GatewayEvent::from_params) {
        match event.kind.as_str() {
            "message.start" => failed = false,
            "error" => failed = true,
            "message.complete" => failed = news(&event) == Some(Kind::Failed),
            _ => {}
        }
    }
    failed
}

/// How a question or an approval is told.
fn words(prompt: &Prompt) -> (Kind, String) {
    match prompt.kind {
        PromptKind::Approval => {
            let what = if prompt.command.is_empty() { prompt.path.clone() } else { format!("$ {}", prompt.command) };
            let body = [prompt.description.clone(), what].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
            (Kind::Approval, cut(body.trim(), BODY_CHARS))
        }
        PromptKind::Clarify => {
            let choices = prompt.choices.iter().take(4).cloned().collect::<Vec<_>>().join(" / ");
            let body = if choices.is_empty() { prompt.question.clone() } else { format!("{}\n{choices}", prompt.question) };
            (Kind::Question, plain(&body))
        }
    }
}

/// What a turn's completion is to be told as; nothing for a turn the reader stopped.
fn news(event: &GatewayEvent) -> Option<Kind> {
    let (status, outcome) = (text(&event.payload, "status"), text(&event.payload, "outcome"));
    if [status, outcome].iter().any(|s| matches!(*s, "interrupted" | "cancelled")) {
        None
    } else if status == "error" || status == "failed" || outcome == "failed" {
        Some(Kind::Failed)
    } else {
        (status == "complete" || outcome == "completed").then_some(Kind::Reply)
    }
}

/// Of the events missed, the one to tell: the last turn that ended with something to say. A turn
/// stopped after it does not hide it, and a failure told by its `error` is not told again by the
/// completion that follows.
fn last_news(events: impl Iterator<Item = GatewayEvent>) -> Option<GatewayEvent> {
    let mut last = None;
    let mut erred = false;
    for event in events {
        match event.kind.as_str() {
            "message.start" => erred = false,
            "error" => {
                erred = true;
                last = Some(event);
            }
            "message.complete" => {
                if news(&event).is_some_and(|kind| !(erred && kind == Kind::Failed)) {
                    last = Some(event);
                }
            }
            _ => {}
        }
    }
    last
}

/// The prompt a request event carries, with its kind and generation taken from the event where the
/// payload does not say.
fn prompt_of(event: &GatewayEvent) -> Option<Prompt> {
    let mut payload = event.payload.as_object()?.clone();
    let kind = event.kind.split('.').next()?;
    payload.entry("kind").or_insert_with(|| json!(kind));
    if let Some(generation) = event.execution_generation {
        payload.entry("execution_generation").or_insert_with(|| json!(generation));
    }
    Prompt::from_value(&Value::Object(payload))
}

fn cut(value: &str, max: usize) -> String {
    match value.char_indices().nth(max) {
        None => value.to_string(),
        Some(_) => {
            let end = value.char_indices().nth(max - 1).map_or(value.len(), |(i, _)| i);
            format!("{}…", value[..end].trim_end())
        }
    }
}

/// Markdown as a notification shows it: without the marks, and shortened.
/// Each `MEDIA:` path in a text as the word for an image, so that it is not read out.
fn pictures(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("MEDIA:") {
        let (before, named) = rest.split_at(at);
        out.push_str(before);
        let line = named.lines().next().unwrap_or_default();
        let lower = line.to_ascii_lowercase();
        // The path ends with an image's extension that stands at the end of the line or before a
        // space: one earlier in a folder or file name is part of the path.
        let end = [".png", ".jpg", ".jpeg", ".webp", ".gif"]
            .iter()
            .flat_map(|kind| lower.match_indices(kind).map(move |(i, _)| i + kind.len()))
            .filter(|&end| end == line.len() || line[end..].starts_with(char::is_whitespace))
            .min();
        // The server shortens what a list shows, which can cut a path before its ending.
        let cut = line.ends_with("...") || line.ends_with('…');
        let path = &line["MEDIA:".len()..];
        let absolute = path.starts_with('/') || path.get(1..3).is_some_and(|s| s == ":\\" || s == ":/");
        let used = match end.or_else(|| (cut && absolute).then_some(line.len())) {
            Some(end) => {
                out.push_str("[画像]");
                end
            }
            None => {
                out.push_str("MEDIA:");
                "MEDIA:".len()
            }
        };
        rest = &named[used..];
    }
    out.push_str(rest);
    out
}

pub fn plain(markdown: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    // A list's preview puts the reply on one line, so paths are found anywhere in it.
    let shown = pictures(markdown);
    for line in shown.lines() {
        let line = line.trim_end();
        let bare = line.trim_start();
        if bare.starts_with("```") {
            continue;
        }
        // A table's rule line says nothing.
        if bare.starts_with('|') && bare.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ')) {
            continue;
        }
        let line = if bare.starts_with('|') { bare.trim_matches('|').trim() } else { bare.trim_start_matches('#').trim_start() };
        let mut out = String::with_capacity(line.len());
        let mut rest = line;
        // [words](address) keeps the words.
        while let Some(open) = rest.find('[') {
            let link = rest[open + 1..].find("](").and_then(|close| {
                let after = open + 1 + close + 2;
                rest[after..].find(')').map(|end| (open + 1 + close, after + end + 1))
            });
            match link {
                Some((label_end, next)) => {
                    out.push_str(&rest[..open]);
                    out.push_str(&rest[open + 1..label_end]);
                    rest = &rest[next..];
                }
                None => break,
            }
        }
        out.push_str(rest);
        let out = out.replace("**", "").replace("__", "").replace("~~", "").replace('`', "");
        if out.is_empty() && lines.last().is_none_or(|l| l.is_empty()) {
            continue;
        }
        lines.push(out);
    }
    cut(lines.join("\n").trim(), BODY_CHARS)
}

/// Where the connection stands, for the notice that says reception is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Connecting,
    Watching,
    Retrying,
    /// The saved sign-in no longer does: reception ends until the app signs in again.
    SignIn,
}

/// The platform's side of [`run`].
pub trait Host: Send + Sync {
    /// The saved sign-in, read anew each time: the app may have renewed it.
    fn login(&self) -> Option<SavedLogin>;
    /// Keeps cookies the server renewed, if the saved sign-in is still this account's.
    fn keep(&self, login: &SavedLogin);
    fn alert(&self, alert: &Alert);
    fn cancel(&self, session: &str);
    fn state(&self, state: State);
    /// What [`Self::remember`] was last given.
    fn recall(&self) -> Option<String>;
    fn remember(&self, memory: &str);
    /// The profile chosen in the app, as [`crate::session::profile_choice`] wrote it.
    fn profile_choice(&self) -> Option<String> {
        None
    }
}

/// How one connection ended.
enum Ended {
    Lost,
    /// The server wants a password again.
    Refused,
}

/// Watches until the sign-in no longer does. Dropping the future ends it.
pub async fn run(host: &dyn Host) {
    let mut watcher = Watcher::new(host.recall().map(|m| Memory::from_json(&m)).unwrap_or_default());
    let mut delay = RETRY_FIRST;
    let mut refused: Option<Cookies> = None;
    loop {
        let login = host.login().filter(|l| !l.cookies.is_empty() && refused.as_ref() != Some(&l.cookies));
        let Some((login, endpoint)) = login.and_then(|l| Endpoint::parse(&l.origin).ok().map(|e| (l, e))) else {
            host.state(State::SignIn);
            return;
        };
        let context = account_context(&login.origin, &login.user);
        let profile = host.profile_choice().and_then(|data| chosen_profile(&data, &context));
        // Another profile's conversations are new ones to remember: what is there is not news.
        match &profile {
            Some(profile) => watcher.for_account(&format!("{}#{}#{profile}", login.origin, login.user)),
            None => watcher.for_account(&format!("{}#{}", login.origin, login.user)),
        }
        host.state(State::Connecting);
        match connection(host, &mut watcher, &login, &endpoint, profile.as_deref(), &mut delay).await {
            Ended::Refused => refused = Some(login.cookies),
            Ended::Lost => {
                refused = None;
                host.state(State::Retrying);
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(RETRY_MAX);
            }
        }
    }
}

async fn connection(
    host: &dyn Host,
    watcher: &mut Watcher,
    login: &SavedLogin,
    endpoint: &Endpoint,
    profile: Option<&str>,
    delay: &mut Duration,
) -> Ended {
    let (events, mut incoming) = tokio::sync::mpsc::unbounded_channel::<Event<()>>();
    let auth = Auth::Session(login.cookies.clone());
    let serve = async move {
        let out = futures_util::sink::unfold(events, |events, event| async move {
            events.send(event).map_err(drop)?;
            Ok::<_, ()>(events)
        });
        let mut out = std::pin::pin!(out);
        gateway::serve(endpoint, Some(auth), &mut out, |_| ()).await;
        let _ = out.close().await;
    };
    let drive = async {
        let mut handle: Option<Handle> = None;
        let mut calls: HashMap<u64, Purpose> = HashMap::new();
        let mut tick = tokio::time::interval(if profile.is_some() { RECONCILE_UNANNOUNCED } else { RECONCILE });
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tick.tick().await;
        let mut soon: Option<tokio::time::Instant> = None;
        loop {
            let steps = tokio::select! {
                event = incoming.recv() => match event {
                    Some(Event::Connected { handle: connected, cookies }) => {
                        handle = Some(connected);
                        if let Some(cookies) = cookies.filter(|c| *c != login.cookies) {
                            host.keep(&SavedLogin { cookies, ..login.clone() });
                        }
                        *delay = RETRY_FIRST;
                        host.state(State::Watching);
                        watcher.connected()
                    }
                    Some(Event::Reply { id, reply, .. }) => {
                        let Some(purpose) = calls.remove(&id) else { continue };
                        let result = match reply {
                            Reply::Value(value) => Ok(value),
                            Reply::Failed(reason) => Err(reason),
                            _ => Err(String::new()),
                        };
                        // A list that cannot be read over a socket that looks open: a new one.
                        let dead = matches!(purpose, Purpose::List | Purpose::Saved(_)) && result.is_err();
                        let steps = watcher.reply(purpose, result);
                        if dead {
                            return Ended::Lost;
                        }
                        steps
                    }
                    Some(Event::Notify(event)) => {
                        let steps = watcher.event(&event);
                        if watcher.take_changed() && soon.is_none() {
                            soon = Some(tokio::time::Instant::now() + SETTLE);
                        }
                        steps
                    }
                    Some(Event::Disconnected { sign_in: true, .. }) => return Ended::Refused,
                    Some(Event::Disconnected { .. }) | None => return Ended::Lost,
                },
                _ = tick.tick() => watcher.reconcile(),
                () = tokio::time::sleep_until(soon.unwrap_or_else(tokio::time::Instant::now)), if soon.is_some() => {
                    soon = None;
                    watcher.reconcile()
                }
            };
            for step in steps {
                match step {
                    Step::Call { method, mut params, purpose } => {
                        if let Some(profile) = profile {
                            params["profile"] = json!(profile);
                        }
                        if let Some(id) = handle.as_ref().and_then(|h| h.call(method, params, Decode::Value)) {
                            calls.insert(id, purpose);
                        }
                    }
                    Step::Alert(alert) => host.alert(&alert),
                    Step::Cancel(session) => host.cancel(&session),
                }
            }
            if watcher.take_dirty() {
                host.remember(&watcher.memory().to_json());
            }
        }
    };
    let mut serve = std::pin::pin!(serve);
    let mut drive = std::pin::pin!(drive);
    tokio::select! {
        biased;
        ended = &mut drive => ended,
        () = &mut serve => drive.await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, running: bool, messages: u64, active: f64, reply: &str) -> Value {
        json!({"session_id": id, "title": format!("会話 {id}"), "running": running, "message_count": messages,
               "last_active_at": active, "last_reply": reply})
    }

    fn list(rows: Vec<Value>) -> Result<Value, String> {
        Ok(json!({"sessions": rows}))
    }

    /// Answers a comparison: the running conversations, then the saved ones.
    fn compared(watcher: &mut Watcher, running: Vec<Value>, saved: Vec<Value>) -> Vec<Step> {
        let steps = watcher.reply(Purpose::List, list(running));
        let (method, params, purpose) = calls(&steps)[0].clone();
        assert_eq!((method, params["scope"].as_str()), ("session.list", Some("stored")));
        watcher.reply(purpose, list(saved))
    }

    fn calls(steps: &[Step]) -> Vec<(&'static str, Value, Purpose)> {
        steps
            .iter()
            .filter_map(|s| match s {
                Step::Call { method, params, purpose } => Some((*method, params.clone(), purpose.clone())),
                _ => None,
            })
            .collect()
    }

    fn alerts(steps: &[Step]) -> Vec<Alert> {
        steps.iter().filter_map(|s| match s { Step::Alert(a) => Some(a.clone()), _ => None }).collect()
    }

    fn event(seq: i64, kind: &str, session: &str, payload: Value) -> GatewayEvent {
        GatewayEvent { kind: kind.into(), session_id: session.into(), payload, seq: Some(seq), replay_epoch: "e".into(), execution_generation: Some(1) }
    }

    /// The first comparison, after which conversations are known.
    fn ready(rows: Vec<Value>) -> Watcher {
        let mut watcher = Watcher::new(Memory::default());
        let steps = watcher.connected();
        assert_eq!(calls(&steps)[0].0, "session.list");
        let steps = compared(&mut watcher, rows, vec![]);
        assert!(alerts(&steps).is_empty(), "what was there before is not news");
        watcher
    }

    fn snapshot(session: &str, running: bool, prompts: Value) -> Result<Value, String> {
        Ok(json!({"session_id": session, "subscription_id": "sub", "replay_epoch": "e", "last_sequence": 3,
                  "execution_generation": 1, "running": running, "pending": [], "prompts": prompts}))
    }

    /// A running conversation, subscribed to.
    fn following(prompts: Value) -> (Watcher, Vec<Step>) {
        let mut watcher = ready(vec![row("s", false, 2, 10.0, "前の返信")]);
        watcher.reconcile();
        let steps = compared(&mut watcher, vec![row("s", true, 3, 11.0, "前の返信")], vec![]);
        assert_eq!(calls(&steps)[0].0, "session.resume");
        let steps = watcher.reply(Purpose::Attach("s".into()), snapshot("s", true, prompts));
        (watcher, steps)
    }

    #[test]
    fn a_reply_is_told_once_with_its_text() {
        let (mut watcher, _) = following(json!([]));
        watcher.event(&event(4, "message.start", "s", json!({})));
        watcher.event(&event(5, "message.delta", "s", json!({"text": "**でき**"})));
        let done = event(6, "message.complete", "s", json!({"status": "complete", "outcome": "completed", "admission_id": "a1", "text": "**できました**。[詳細](http://x)"}));
        let steps = watcher.event(&done);
        assert_eq!(alerts(&steps), vec![Alert { session: "s".into(), kind: Kind::Reply, title: "会話 s".into(), body: "できました。詳細".into() }]);
        assert_eq!(calls(&steps)[0].0, "session.detach");
        assert!(watcher.event(&done).is_empty(), "replayed");
        // The list shows the new row; the events after what was seen hold nothing new.
        watcher.reconcile();
        let steps = compared(&mut watcher, vec![row("s", false, 4, 12.0, "できました")], vec![]);
        let (method, params, purpose) = calls(&steps)[0].clone();
        assert_eq!((method, params["last_sequence"].as_i64()), ("session.events.since", Some(6)));
        let steps = watcher.reply(purpose, Ok(json!({"replay_epoch": "e", "latest_seq": 7, "snapshot_required": false, "events": []})));
        assert!(steps.is_empty());
    }

    /// A running cron run, subscribed to.
    fn cron_run(prompts: Value) -> Watcher {
        let cron = |running, messages, active| {
            let mut row = row("s", running, messages, active, "");
            row["source"] = json!("cron");
            row
        };
        let mut watcher = ready(vec![cron(false, 2, 10.0)]);
        watcher.reconcile();
        compared(&mut watcher, vec![cron(true, 3, 11.0)], vec![]);
        watcher.reply(Purpose::Attach("s".into()), snapshot("s", true, prompts));
        watcher
    }

    #[test]
    fn a_cron_run_tells_its_report_but_not_silence_or_failure() {
        let end = |text: &str, status: &str| event(6, "message.complete", "s", json!({"status": status, "text": text}));
        assert_eq!(alerts(&cron_run(json!([])).event(&end("雨が降ります", "complete")))[0].body, "雨が降ります");
        for quiet in [end("[SILENT]", "complete"), end("モデルに届きません", "error"), end("[CRON_FAILURE]\n取得できません", "complete")] {
            let steps = cron_run(json!([])).event(&quiet);
            assert!(alerts(&steps).is_empty(), "{quiet:?}");
            assert_eq!(calls(&steps)[0].0, "session.detach");
        }
        // A failure told by its error, and the completion after it.
        let mut watcher = cron_run(json!([]));
        assert!(watcher.event(&event(5, "error", "s", json!({"message": "x"}))).is_empty());
        assert!(alerts(&watcher.event(&end("x", "error"))).is_empty());
        // Any other conversation tells both.
        for (text, status, kind) in [("[SILENT]", "complete", Kind::Reply), ("x", "error", Kind::Failed)] {
            assert_eq!(alerts(&following(json!([])).0.event(&end(text, status)))[0].kind, kind);
        }
    }

    #[test]
    fn a_cron_runs_question_is_told_and_goes_when_the_run_ends_quietly() {
        let mut watcher = cron_run(json!([]));
        let asked = watcher.event(&event(4, "clarify.request", "s", json!({"prompt_id": "q", "question": "どれ？"})));
        assert_eq!(alerts(&asked)[0].kind, Kind::Question);
        let steps = watcher.event(&event(5, "message.complete", "s", json!({"status": "complete", "text": "[SILENT]"})));
        assert_eq!(steps[0], Step::Cancel("s".into()));
        assert!(alerts(&steps).is_empty());
    }

    #[test]
    fn a_late_replay_does_not_tell_what_came_before_a_quiet_end() {
        let quiet = [("message.complete", json!({"status": "complete", "text": "[SILENT]"})), ("error", json!({"message": "x"}))];
        for (kind, payload) in quiet {
            let mut watcher = cron_run(json!([]));
            watcher.event(&event(4, "message.delta", "s", json!({"text": "a"})));
            watcher.connected();
            let steps = compared(&mut watcher, vec![row("s", true, 7, 30.0, "")], vec![]);
            let replay = calls(&steps)[0].2.clone();
            watcher.reply(Purpose::Attach("s".into()), snapshot("s", true, json!([])));
            assert!(alerts(&watcher.event(&event(9, kind, "s", payload))).is_empty());
            let older = frame(6, "message.complete", json!({"status": "complete", "text": "前の報告"}));
            assert!(alerts(&watcher.reply(replay, since(vec![older]))).is_empty(), "{kind}");
        }
    }

    #[test]
    fn a_cron_run_missed_is_judged_from_its_events_or_the_list() {
        for (id, reply, told) in [("cron_j_20261218_070000", "[SILENT]", 0), ("cron_j_20261218_080000", "晴れ", 1), ("chat", "[SILENT]", 1)] {
            for lost in [true, false] {
                let mut watcher = ready(vec![row("old", false, 2, 10.0, "")]);
                watcher.reconcile();
                let steps = compared(&mut watcher, vec![], vec![row(id, false, 2, 20.0, reply)]);
                let done = json!({"type": "message.complete", "session_id": id, "seq": 2, "replay_epoch": "e", "payload": {"status": "complete", "text": reply}});
                let events = if lost { json!([]) } else { json!([done]) };
                let epoch = if lost { "" } else { "e" };
                let result = json!({"replay_epoch": epoch, "latest_seq": 2, "snapshot_required": lost, "events": events});
                assert_eq!(alerts(&watcher.reply(calls(&steps)[0].2.clone(), Ok(result))).len(), told, "{id} {lost}");
            }
        }
    }

    #[test]
    fn silence_is_told_from_a_report_that_mentions_it() {
        for quiet in ["[SILENT]", " silent. ", "`[SILENT]`", "```\n[SILENT]\n```", "[ SILENT ]", "[\u{200b}SILENT]", "**NO_REPLY**", "no reply",
                      "[SILENT] 変化なし", "変化なし\n\n[SILENT]", "NO_REPLY\n変化なし", "【静默】", "[SLENT]", "[SLIENT]", "[SILENTT]", "[SILENT"] {
            assert!(silent(quiet), "{quiet}");
        }
        for report in ["", "晴れ", "今回は [SILENT] を返しませんでした", "Silent retry succeeded", "[URGENT]", "[SILVER]", "[SLENT] 続き", "[1]", "[画像]"] {
            assert!(!silent(report), "{report}");
        }
    }

    #[test]
    fn questions_and_approvals_are_told_and_withdrawn() {
        let approval = json!([{"kind": "approval", "prompt_id": "p", "execution_generation": 1, "description": "recursive delete",
                               "command": "rm -rf x", "choices": ["once", "deny"]}]);
        let (mut watcher, steps) = following(approval.clone());
        assert_eq!(alerts(&steps)[0].kind, Kind::Approval);
        assert_eq!(alerts(&steps)[0].body, "recursive delete\n$ rm -rf x");
        // Come upon again, after a reconnect: not told twice.
        watcher.connected();
        compared(&mut watcher, vec![row("s", true, 3, 11.0, "")], vec![]);
        assert!(alerts(&watcher.reply(Purpose::Attach("s".into()), snapshot("s", true, approval))).is_empty());
        let steps = watcher.event(&event(4, "approval.settled", "s", json!({"prompt_id": "p"})));
        assert_eq!(steps, vec![Step::Cancel("s".into())]);
        // A question in an event, without its kind in the payload.
        let steps = watcher.event(&event(5, "clarify.request", "s", json!({"prompt_id": "q", "question": "どれ？", "choices": ["A", "B"]})));
        assert_eq!((alerts(&steps)[0].kind, alerts(&steps)[0].body.as_str()), (Kind::Question, "どれ？\nA / B"));
    }

    #[test]
    fn a_turn_that_came_and_went_unseen_is_found() {
        let mut watcher = ready(vec![row("s", false, 2, 10.0, "")]);
        watcher.reconcile();
        let steps = compared(&mut watcher, vec![row("s", false, 4, 20.0, "")], vec![]);
        let (_, params, purpose) = calls(&steps)[0].clone();
        assert!(params.get("replay_epoch").is_none(), "nothing seen yet");
        let steps = watcher.reply(purpose, Ok(json!({"replay_epoch": "e", "latest_seq": 9, "snapshot_required": true, "events": []})));
        let (_, params, purpose) = calls(&steps)[0].clone();
        assert_eq!((params["replay_epoch"].as_str(), params["last_sequence"].as_i64()), (Some("e"), Some(0)));
        let failed = json!({"type": "message.complete", "session_id": "s", "seq": 8, "replay_epoch": "e",
                            "payload": {"status": "error", "outcome": "failed", "admission_id": "a2", "text": "モデルに届きません"}});
        let steps = watcher.reply(purpose, Ok(json!({"replay_epoch": "e", "latest_seq": 9, "snapshot_required": false, "events": [failed]})));
        assert_eq!((alerts(&steps)[0].kind, alerts(&steps)[0].body.as_str()), (Kind::Failed, "モデルに届きません"));
        // Nothing changed since: nothing is read.
        watcher.reconcile();
        assert!(calls(&compared(&mut watcher, vec![row("s", false, 4, 20.0, "")], vec![])).is_empty());
    }

    fn frame(seq: i64, kind: &str, payload: Value) -> Value {
        json!({"type": kind, "session_id": "s", "seq": seq, "replay_epoch": "e", "payload": payload})
    }

    fn since(events: Vec<Value>) -> Result<Value, String> {
        Ok(json!({"replay_epoch": "e", "latest_seq": 40, "snapshot_required": false, "events": events}))
    }

    #[test]
    fn a_turn_missed_before_the_running_one_is_read_before_subscribing() {
        let (mut watcher, _) = following(json!([]));
        watcher.event(&event(4, "message.delta", "s", json!({"text": "a"})));
        watcher.connected();
        let steps = compared(&mut watcher, vec![row("s", true, 7, 30.0, "")], vec![]);
        let called = calls(&steps);
        assert_eq!((called[0].0, called[1].0), ("session.events.since", "session.resume"));
        assert_eq!(called[0].1["last_sequence"], 4);
        // The subscription answers first and moves the cursor: what was missed is still read
        // from where it was asked, and a stopped turn does not hide the one before it.
        watcher.reply(Purpose::Attach("s".into()), snapshot("s", true, json!([])));
        let done = json!({"status": "complete", "admission_id": "missed", "text": "できました"});
        let stopped = json!({"status": "interrupted", "admission_id": "after"});
        let events = vec![frame(2, "message.complete", json!({"status": "complete", "admission_id": "old"})), frame(6, "message.complete", done), frame(8, "message.complete", stopped)];
        let told = alerts(&watcher.reply(called[0].2.clone(), since(events)));
        assert_eq!((told.len(), told[0].body.as_str()), (1, "できました"));
    }

    #[test]
    fn a_replay_that_failed_is_asked_again_from_where_it_was() {
        let (mut watcher, _) = following(json!([]));
        watcher.event(&event(4, "message.delta", "s", json!({"text": "a"})));
        watcher.connected();
        let steps = compared(&mut watcher, vec![row("s", true, 7, 30.0, "")], vec![]);
        let replay = calls(&steps)[0].2.clone();
        watcher.reply(Purpose::Attach("s".into()), snapshot("s", true, json!([])));
        assert!(watcher.reply(replay, Err("timed out".into())).is_empty());
        // The subscription goes further meanwhile.
        watcher.event(&event(9, "message.delta", "s", json!({"text": "b"})));
        assert_eq!(Memory::from_json(&watcher.memory.to_json()), watcher.memory, "kept over a restart");
        watcher.reconcile();
        let steps = compared(&mut watcher, vec![row("s", true, 7, 30.0, "")], vec![]);
        let (method, params, replay) = calls(&steps)[0].clone();
        assert_eq!((method, params["last_sequence"].as_i64()), ("session.events.since", Some(4)));
        let done = frame(6, "message.complete", json!({"status": "complete", "admission_id": "missed", "text": "できました"}));
        assert_eq!(alerts(&watcher.reply(replay, since(vec![done])))[0].body, "できました");
        // Read now: not asked again.
        watcher.reconcile();
        assert!(calls(&compared(&mut watcher, vec![row("s", true, 7, 30.0, "")], vec![])).is_empty());
    }

    #[test]
    fn a_replay_cut_off_by_a_drop_is_asked_again_from_where_it_was() {
        let (mut watcher, _) = following(json!([]));
        watcher.event(&event(4, "message.delta", "s", json!({"text": "a"})));
        watcher.connected();
        compared(&mut watcher, vec![row("s", true, 7, 30.0, "")], vec![]);
        // The subscription answers and goes further; the connection drops before the replay does.
        watcher.reply(Purpose::Attach("s".into()), snapshot("s", true, json!([])));
        watcher.event(&event(9, "message.delta", "s", json!({"text": "b"})));
        watcher.connected();
        let steps = compared(&mut watcher, vec![row("s", true, 7, 30.0, "")], vec![]);
        assert_eq!(calls(&steps)[0].1["last_sequence"], 4);
    }

    #[test]
    fn a_prompt_still_waiting_keeps_its_alert() {
        let (mut watcher, _) = following(json!([]));
        let approval = json!({"prompt_id": "p", "description": "削除", "command": "rm a", "choices": ["once", "deny"]});
        watcher.event(&event(4, "approval.request", "s", approval));
        watcher.event(&event(5, "clarify.request", "s", json!({"prompt_id": "q", "question": "どれ？"})));
        let told = alerts(&watcher.event(&event(6, "clarify.settled", "s", json!({"prompt_id": "q"}))));
        assert_eq!(told[0].kind, Kind::Approval);
        let steps = watcher.event(&event(7, "approval.settled", "s", json!({"prompt_id": "p"})));
        assert_eq!(steps, vec![Step::Cancel("s".into())]);
    }

    #[test]
    fn a_stopped_turn_does_not_bring_back_what_came_before_reception() {
        let mut watcher = ready(vec![row("s", false, 2, 10.0, "")]);
        watcher.reconcile();
        let steps = compared(&mut watcher, vec![row("s", false, 4, 20.0, "")], vec![]);
        let replay = calls(&steps)[0].2.clone();
        let steps = watcher.reply(replay, Ok(json!({"replay_epoch": "e", "latest_seq": 9, "snapshot_required": true, "events": []})));
        let replay = calls(&steps)[0].2.clone();
        let old = vec![frame(1, "message.start", json!({})), frame(2, "message.complete", json!({"status": "complete", "admission_id": "old", "text": "前の返信"}))];
        let new = vec![frame(3, "message.start", json!({})), frame(4, "message.complete", json!({"status": "interrupted", "admission_id": "stopped"}))];
        assert!(alerts(&watcher.reply(replay, since([old, new].concat()))).is_empty());
    }

    #[test]
    fn a_gap_in_the_subscription_is_read_from_where_it_was_heard() {
        let (mut watcher, _) = following(json!([]));
        watcher.event(&event(4, "message.delta", "s", json!({"text": "a"})));
        let steps = watcher.event(&event(5, "session.replay_gap", "s", json!({})));
        let called: Vec<_> = calls(&steps).iter().map(|c| c.0).collect();
        assert_eq!(called, ["session.resume", "session.list"]);
        watcher.reply(Purpose::Attach("s".into()), snapshot("s", true, json!([])));
        let steps = compared(&mut watcher, vec![row("s", true, 7, 30.0, "")], vec![]);
        let (method, params, _) = calls(&steps)[0].clone();
        assert_eq!((method, params["last_sequence"].as_i64()), ("session.events.since", Some(4)));
    }

    #[test]
    fn only_the_last_turn_says_whether_a_conversation_failed() {
        let failed = vec![frame(1, "message.start", json!({})), frame(2, "message.complete", json!({"status": "error"}))];
        assert!(ended_in_failure(&since(failed.clone()).unwrap()));
        let stopped = vec![frame(3, "message.start", json!({})), frame(4, "message.complete", json!({"status": "interrupted"}))];
        assert!(!ended_in_failure(&since([failed, stopped].concat()).unwrap()));
    }

    fn a_failure_told_before_a_drop_is_not_told_again() {
        let (mut watcher, _) = following(json!([]));
        watcher.event(&event(4, "message.start", "s", json!({})));
        assert_eq!(alerts(&watcher.event(&event(5, "error", "s", json!({"message": "boom"})))).len(), 1);
        watcher.connected();
        let steps = compared(&mut watcher, vec![row("s", false, 4, 20.0, "")], vec![]);
        let replay = calls(&steps)[0].2.clone();
        let done = frame(6, "message.complete", json!({"status": "error", "admission_id": "a", "text": "boom"}));
        assert!(alerts(&watcher.reply(replay, since(vec![done]))).is_empty());
    }

    #[test]
    fn a_later_turns_failure_is_told_after_an_earlier_one_was_replayed() {
        let (mut watcher, _) = following(json!([]));
        watcher.event(&event(4, "message.start", "s", json!({})));
        assert_eq!(alerts(&watcher.event(&event(5, "error", "s", json!({"message": "boom"})))).len(), 1);
        watcher.connected();
        let steps = compared(&mut watcher, vec![row("s", false, 4, 20.0, "")], vec![]);
        let replay = calls(&steps)[0].2.clone();
        // The replay has the first failure again, then a second turn that failed too.
        let again = frame(5, "error", json!({"message": "boom"}));
        let begun = frame(8, "message.start", json!({}));
        let failed = frame(9, "message.complete", json!({"status": "error", "admission_id": "b", "text": "again"}));
        let told = alerts(&watcher.reply(replay, since(vec![again, begun, failed])));
        assert_eq!((told.len(), told[0].body.as_str()), (1, "again"));
    }

    #[test]
    fn a_late_replay_does_not_take_a_newer_alerts_place() {
        let (mut watcher, _) = following(json!([]));
        watcher.connected();
        let steps = compared(&mut watcher, vec![row("s", true, 7, 30.0, "")], vec![]);
        let called = calls(&steps);
        watcher.reply(Purpose::Attach("s".into()), snapshot("s", true, json!([])));
        let newer = event(9, "message.complete", "s", json!({"status": "complete", "admission_id": "new", "text": "新しい返信"}));
        assert_eq!(alerts(&watcher.event(&newer)).len(), 1);
        let older = frame(6, "message.complete", json!({"status": "complete", "admission_id": "old", "text": "前の返信"}));
        assert!(alerts(&watcher.reply(called[0].2.clone(), since(vec![older]))).is_empty());
    }

    #[test]
    fn a_failure_told_by_its_error_event_is_told_once() {
        let (mut watcher, _) = following(json!([]));
        let told = alerts(&watcher.event(&event(4, "error", "s", json!({"message": "モデルに届きません"}))));
        assert_eq!((told[0].kind, told[0].body.as_str()), (Kind::Failed, "モデルに届きません"));
        let complete = event(5, "message.complete", "s", json!({"status": "error", "admission_id": "a"}));
        assert!(alerts(&watcher.event(&complete)).is_empty());
        // Missed altogether, the error alone is enough.
        let mut watcher = ready(vec![row("s", false, 2, 10.0, "")]);
        let steps = compared(&mut watcher, vec![], vec![row("s", false, 3, 20.0, "")]);
        let (_, _, purpose) = calls(&steps)[0].clone();
        let lost = watcher.reply(purpose, Ok(json!({"replay_epoch": "e", "latest_seq": 9, "snapshot_required": true, "events": []})));
        let (_, _, purpose) = calls(&lost)[0].clone();
        let told = alerts(&watcher.reply(purpose, since(vec![frame(3, "error", json!({"message": "boom"}))])));
        assert_eq!((told[0].kind, told[0].body.as_str()), (Kind::Failed, "boom"));
    }

    #[test]
    fn a_question_answered_elsewhere_while_unheard_is_withdrawn() {
        let question = json!([{"kind": "clarify", "prompt_id": "q", "execution_generation": 1, "question": "？"}]);
        let (mut watcher, _) = following(question.clone());
        watcher.connected();
        compared(&mut watcher, vec![row("s", true, 3, 11.0, "")], vec![]);
        let steps = watcher.reply(Purpose::Attach("s".into()), snapshot("s", true, json!([])));
        assert!(steps.contains(&Step::Cancel("s".into())), "{steps:?}");
        // Or the turn is over altogether.
        let (mut watcher, _) = following(question);
        watcher.connected();
        let steps = compared(&mut watcher, vec![], vec![row("s", false, 3, 11.0, "")]);
        assert!(steps.contains(&Step::Cancel("s".into())), "{steps:?}");
    }

    #[test]
    fn an_old_conversation_coming_into_the_list_is_not_news() {
        let mut watcher = ready(vec![row("s", false, 2, 100.0, "")]);
        watcher.reconcile();
        let steps = compared(&mut watcher, vec![], vec![row("s", false, 2, 100.0, ""), row("old", false, 9, 5.0, "昔の返信")]);
        assert!(calls(&steps).is_empty() && alerts(&steps).is_empty(), "{steps:?}");
    }

    #[test]
    fn a_turn_the_reader_stopped_says_nothing() {
        let (mut watcher, _) = following(json!([]));
        let stopped = event(4, "message.complete", "s", json!({"status": "interrupted", "outcome": "interrupted", "admission_id": "a"}));
        assert!(alerts(&watcher.event(&stopped)).is_empty());
    }

    #[test]
    fn a_new_conversation_is_news_and_lost_events_fall_back_to_the_list() {
        let mut watcher = ready(vec![]);
        watcher.reconcile();
        let steps = compared(&mut watcher, vec![row("n", false, 2, 30.0, "# 見出し\n本文")], vec![]);
        let (_, _, purpose) = calls(&steps)[0].clone();
        let lost = || Ok(json!({"replay_epoch": "e", "latest_seq": 500, "snapshot_required": true, "events": []}));
        let steps = watcher.reply(purpose, lost());
        let (_, _, purpose) = calls(&steps)[0].clone();
        let steps = watcher.reply(purpose, lost());
        assert_eq!((alerts(&steps)[0].kind, alerts(&steps)[0].body.as_str()), (Kind::Reply, "見出し\n本文"));
    }

    #[test]
    fn memory_survives_a_restart_and_changes_wait_to_settle() {
        let (mut watcher, _) = following(json!([{"kind": "clarify", "prompt_id": "q", "execution_generation": 1, "question": "？"}]));
        assert!(watcher.take_dirty());
        let memory = Memory::from_json(&watcher.memory().to_json());
        assert_eq!(&memory, watcher.memory());
        assert_eq!(Memory::from_json("{}"), Memory::default());
        assert!(watcher.event(&event(0, "sessions.changed", "", json!({}))).is_empty());
        assert!(watcher.take_changed() && !watcher.take_changed());
        // One comparison at a time, and one more when asked meanwhile.
        assert_eq!(calls(&watcher.reconcile()).len(), 1);
        assert!(watcher.reconcile().is_empty());
        assert_eq!(calls(&compared(&mut watcher, vec![row("s", true, 3, 11.0, "")], vec![]))[0].0, "session.list");
    }

    #[test]
    fn another_account_starts_with_nothing_seen() {
        let mut watcher = ready(vec![row("s", false, 2, 10.0, "")]);
        watcher.for_account("https://a#u");
        watcher.connected();
        let steps = compared(&mut watcher, vec![row("s", false, 2, 10.0, ""), row("t", false, 4, 20.0, "x")], vec![]);
        assert!(calls(&steps).is_empty() && alerts(&steps).is_empty(), "what was there before is not news");
        watcher.for_account("https://a#u");
        assert_eq!(Memory::from_json(&watcher.memory().to_json()).account, "https://a#u");
        assert!(watcher.memory().ready, "the same account keeps what was seen");
    }

    #[test]
    fn notification_text_is_plain_and_short() {
        assert_eq!(plain("```sh\nls\n```\n| a | b |\n|---|---|\n\n\n~~old~~ `new`\nMEDIA:/x.png"), "ls\na | b\n\nold new\n[画像]");
        assert_eq!(plain("[未完"), "[未完");
        assert_eq!(plain("作りました。 MEDIA:C:\\Users\\a\\AppData\\Loc..."), "作りました。 [画像]");
        assert_eq!(plain("できました。  MEDIA:C:\\h\\a b.PNG 次へ"), "できました。  [画像] 次へ");
        assert_eq!(plain("MEDIA:/home/a.png/private/result.jpg 次へ"), "[画像] 次へ");
        let long = plain(&"あ".repeat(500));
        assert_eq!((long.chars().count(), long.ends_with('…')), (BODY_CHARS, true));
    }
}
