//! Talking in the attached conversation: the composer, sending, steering, queueing and stopping,
//! answering the turn's questions and approvals, and the reply as it streams in below the stored
//! rows.
//!
//! A prompt is never sent twice: one whose receipt did not arrive stays in the composer with a
//! notice, for the reader to check the conversation first.

use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasher, RandomState};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hermes_core::gateway::UNANSWERED;

use iced::keyboard::key::Named;
use iced::widget::text_editor::{self, Binding};
use iced::widget::{Column, column, container, markdown, row, sensor, text};

use hermes_core::live::{GatewayEvent, Live, Prompt, PromptKind};
use hermes_core::transcript::{self, Subagent};

use super::clipboard::ClipMsg;
use crate::access;
use super::*;

/// What a conversation is called until it has a title.
pub(super) const UNTITLED: &str = "新しい会話";
const UNCONFIRMED: &str = "受付未確認です。再送する前に会話を確認してください。";
const STEER_UNCONFIRMED: &str = "方針変更の受付は未確認です。会話を確認してください。";
const ANSWER_UNCONFIRMED: &str = "回答を受け付けたか確認できませんでした";
/// The longest wait between two tries to reconnect.
const RETRY_MAX: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(super) struct Chat {
    /// The conversation attached to, which the events are about.
    pub live: Option<Live>,
    /// Conversations left while a turn ran: still subscribed to, so their reply is whole on return.
    parked: HashMap<String, Live>,
    /// Where each parked conversation's running turn began: its `stream_after`.
    boundaries: HashMap<String, i64>,
    pub composer: text_editor::Content,
    /// Unsent text of the conversations left, by session.
    drafts: HashMap<String, String>,
    /// The session whose prompt is on its way to the Gateway.
    pub(super) sending: Option<String>,
    /// The receipt of the last prompt sent: it is shown as a row, not as queued too.
    sent: Option<String>,
    /// Conversations whose running turn is being steered.
    pub(super) steering: HashSet<String>,
    stopping: bool,
    /// Parked conversations whose turn the reader stopped.
    stopped: HashSet<String>,
    /// The selection a conversation is being made for.
    creating: Option<u64>,
    /// What the composer last has to say, such as why nothing was sent.
    pub notice: Option<String>,
    /// The streamed reply, parsed as it grows.
    stream: markdown::Content,
    /// The turn ended: the streamed reply goes once the stored rows are read.
    stream_done: bool,
    /// The newest stored row when the turn began: its reply comes after it.
    stream_after: i64,
    /// A turn ended since the last prompt was sent.
    ended_since_send: bool,
    /// The subscription the last prompt was sent on.
    sent_on: Option<String>,
    /// What to say under a conversation left before its request came back, once it is chosen again.
    notes: HashMap<String, String>,
    /// The connection the selected conversation's subscription belongs to.
    followed_on: u64,
    /// Turns seen to start and subscriptions taken up: what an earlier one was asked no longer applies.
    turns: u64,
    /// The keyboard is composing (Japanese before conversion): the text is not in the editor yet.
    pub composing: bool,
    /// The clarify question the composer answers, if it does.
    answering: Option<String>,
    /// The message being typed, put aside while the composer answers a question.
    set_aside: String,
    /// The choices picked for a question that takes several.
    picked: Vec<String>,
    /// The question whose answer is on its way.
    responding: Option<String>,
    /// The measured height of what is below the rows.
    tail_height: f32,
    /// Rows shown before the server's own arrive, and ids made so far.
    local_rows: i64,
    ids: u64,
    /// Pictures and files attached to the next message, oldest first.
    pub(super) attachments: Vec<super::images::Attachment>,
    /// Pictures and files chosen and not encoded yet.
    pub(super) attach_queue: VecDeque<super::images::Waiting>,
    /// The encode whose result is still wanted.
    pub(super) encoding: Option<u64>,
    /// The `image.attach_bytes` whose result is still wanted.
    pub(super) attaching: Option<u64>,
    /// The conversation, profile and account that opened the image picker.
    pub(super) pick_scope: Option<super::images::ImageScope>,
    /// The picker launch whose results are still wanted. An older dialog carries another id.
    pub(super) pick_id: Option<u64>,
    /// What that launch was for.
    pub(super) pick_kind: super::images::PickKind,
    /// Files still expected from the open picker launch.
    pub(super) pending_picks: u32,
    /// Files are held over the window.
    pub(super) hovered: bool,
    /// The files of one drop, which come one at a time, and how many ever came.
    pub(super) dropped: Vec<PathBuf>,
    pub(super) drops: u64,
    pub(super) picker: super::controls::Picker,
    pub(super) control_busy: Option<super::controls::Busy>,
    /// Folders from the list that is open, so a tap can name one.
    pub(super) pending_folders: Vec<hermes_core::controls::Folder>,
    /// The todo card is open.
    pub(super) todos_open: bool,
    /// The model, effort, folder and image controls are expanded. Collapsed by default, so the
    /// composer keeps the input and the send button in view on a phone.
    pub(super) controls_open: bool,
    /// Side questions and their answers, by conversation.
    pub(super) asides: HashMap<String, super::aside::Aside>,
    /// Subagents seen live, filed under the call that spawned them.
    delegated: HashMap<String, Vec<Subagent>>,
    delegated_order: VecDeque<String>,
}

impl Chat {
    /// Puts `text` after the message being typed, also while the composer answers a question.
    pub fn append(&mut self, text: &str) {
        let typed = if self.answering.is_some() { self.set_aside.clone() } else { self.composer.text() };
        let typed = typed.trim_end();
        let next = if typed.is_empty() { text.to_string() } else { format!("{typed}\n{text}") };
        if self.answering.is_some() {
            self.set_aside = next;
        } else {
            self.composer = text_editor::Content::with_text(&next);
            self.composer.perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        }
    }

    /// Puts back what was typed in `session` and not taken, unless something else is there by now.
    pub(super) fn untake(&mut self, session: &str, shown: bool, typed: &str) {
        if !shown {
            self.drafts.entry(session.to_string()).or_insert_with(|| typed.to_string());
        } else if self.answering() {
            if self.set_aside.trim().is_empty() {
                self.set_aside = typed.to_string();
            }
        } else if self.composer.text().trim().is_empty() {
            self.composer = text_editor::Content::with_text(typed);
        }
    }

    /// Whether the composer is answering a question rather than holding a prompt.
    pub(super) fn answering(&self) -> bool {
        self.answering.is_some()
    }

    /// Whether a prompt is on its way.
    pub(super) fn submitting(&self) -> bool {
        self.sending.is_some()
    }

    pub fn has_draft(&self, session: &str) -> bool {
        self.drafts.contains_key(session)
    }

    /// `live` is now followed, over the connection `connection`.
    fn follow(&mut self, live: Live, connection: u64) {
        self.live = Some(live);
        self.followed_on = connection;
        self.turns += 1;
    }

    pub fn drop_finished_stream(&mut self) {
        if self.stream_done {
            self.stream_done = false;
            self.stream = markdown::Content::new();
            if let Some(live) = &mut self.live {
                live.stream.clear();
                live.work = Default::default();
            }
        }
    }

    /// A conversation left while it ran, still subscribed to.
    pub(super) fn parked(&self, session: &str) -> Option<&Live> {
        self.parked.get(session)
    }

    /// What was typed and left behind, by conversation, to carry over what forgets the rest.
    /// A warning for a conversation, kept until it is chosen again.
    pub(super) fn keep_note(&mut self, session: &str, note: String) {
        self.notes.insert(session.to_string(), note);
    }

    pub(super) fn take_unsent(&mut self) -> (HashMap<String, String>, HashMap<String, String>) {
        (std::mem::take(&mut self.drafts), std::mem::take(&mut self.notes))
    }

    pub(super) fn restore_unsent(&mut self, (drafts, notes): (HashMap<String, String>, HashMap<String, String>)) {
        self.drafts = drafts;
        self.notes = notes;
    }

    /// The turn whose streamed reply waits for the stored rows, if one does.
    pub fn ended_turn(&self) -> Option<u64> {
        self.stream_done.then_some(self.turns)
    }

    /// What the stored rows already show of the running turn's work is not shown again below
    /// them: rows read while the turn runs can hold its finished calls.
    pub fn forget_stored_work(&mut self, entries: &[Entry]) {
        let Some(stored) = entries.last().filter(|e| e.key == i64::MIN).and_then(|e| e.work.as_ref()) else { return };
        let Some(live) = &mut self.live else { return };
        live.work.calls.retain(|call| {
            !(call.done && !call.id.is_empty() && stored.calls.iter().any(|kept| kept.done && kept.id == call.id))
        });
        if !live.work.thinking.is_empty() && stored.thinking.contains(live.work.thinking.as_str()) {
            live.work.thinking.clear();
        }
    }

    /// Whether these stored rows hold what the turn that ended said.
    pub fn holds_reply(&self, entries: &[Entry]) -> bool {
        entries.iter().any(|e| e.role != Role::User && !transcript::synthetic(e.key) && e.key > self.stream_after)
    }

    /// An id no other prompt or request has.
    pub(super) fn new_id(&mut self) -> String {
        self.ids += 1;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        // Each RandomState is seeded from the system's randomness.
        let part = || RandomState::new().hash_one((now, self.ids));
        format!("lite-{:016x}{:016x}", part(), part())
    }

    fn text(&self) -> Option<String> {
        Some(self.composer.text()).filter(|t| !t.trim().is_empty())
    }

    /// The references of the attached files, as the message names them.
    fn references(&self) -> String {
        let named = self.attachments.iter().filter(|a| !a.reference.is_empty());
        named.map(|a| a.reference.as_str()).collect::<Vec<_>>().join("\n")
    }

    /// Whether the composer has a picture or a file waiting to be sent.
    pub(super) fn has_attachments(&self) -> bool {
        !self.attachments.is_empty()
    }

    pub(super) fn image_busy(&self) -> bool {
        self.pending_picks > 0 || self.encoding.is_some() || self.attaching.is_some()
    }

    pub(super) fn is_steering(&self, session: &str) -> bool {
        self.steering.contains(session)
    }

    pub(super) fn remember_subagents(&mut self, filed: Vec<(String, Subagent)>) {
        const CAP: usize = 64;
        for (call, agent) in filed {
            if !self.delegated_order.iter().any(|id| id == &call) {
                self.delegated_order.push_back(call.clone());
            }
            let list = self.delegated.entry(call).or_default();
            if !list.contains(&agent) {
                list.push(agent);
            }
        }
        while self.delegated_order.len() > CAP {
            if let Some(old) = self.delegated_order.pop_front() {
                self.delegated.remove(&old);
            }
        }
    }

    pub(super) fn restore_into(&self, entries: &mut [hermes_core::transcript::Entry]) {
        if self.delegated.is_empty() {
            return;
        }
        for entry in entries {
            if let Some(work) = &mut entry.work {
                transcript::restore_subagents(work, &self.delegated);
            }
        }
    }

    pub(super) fn close_controls(&mut self) {
        self.picker = super::controls::Picker::Closed;
        self.control_busy = None;
        self.pending_folders.clear();
        self.attachments.clear();
        self.attach_queue.clear();
        self.attaching = None;
        self.encoding = None;
        self.pick_scope = None;
        self.pick_id = None;
        self.pending_picks = 0;
        self.todos_open = false;
    }
}

/// A message with the files it names after it.
fn with_files(text: &str, files: &str) -> String {
    match (text.trim().is_empty(), files.is_empty()) {
        (_, true) => text.to_string(),
        (true, false) => files.to_string(),
        (false, false) => format!("{}\n\n{files}", text.trim_end()),
    }
}

/// The newest row the server has, of those shown.
fn last_stored(thread: &Option<Thread>) -> i64 {
    thread.iter().flat_map(|t| &t.entries).map(|e| e.key).filter(|k| *k > 0).max().unwrap_or(0)
}

pub(super) fn composer_id() -> iced::widget::Id {
    iced::widget::Id::new("composer")
}

fn value_text<'a>(value: &'a serde_json::Value, key: &str) -> &'a str {
    value.get(key).and_then(serde_json::Value::as_str).unwrap_or_default()
}

impl App {
    /// Subscribes to the conversation, for its state and events.
    pub(super) fn attach(&mut self, session: &str) {
        let call = Call::Attach { session: session.to_string(), visit: self.open_seq };
        // The rows are read page by page with session.transcript.
        self.call("session.resume", json!({"session_id": session, "omit_messages": true}), Decode::Value, call);
    }

    pub(super) fn detach(&mut self, live: &Live) {
        let params = json!({"session_id": live.session_id, "subscription_id": live.subscription_id});
        self.call("session.detach", params, Decode::Value, Call::Ignore);
    }

    /// Ends the subscriptions of the conversations left while a turn ran.
    pub(super) fn detach_parked(&mut self) {
        self.chat.stopped.clear();
        for live in std::mem::take(&mut self.chat.parked).into_values() {
            self.chat.drop_unanswered(&live.session_id);
            self.detach(&live);
        }
    }

    /// Follows a conversation left no longer.
    pub(super) fn unpark(&mut self, session: &str) {
        if let Some(live) = self.chat.parked.remove(session) {
            self.detach(&live);
        }
    }

    /// The selected conversation is being left: its draft is kept and its events end.
    pub(super) fn leave_conversation(&mut self) {
        if let Some(id) = self.selected.clone() {
            // An answer half typed is not the conversation's draft.
            let draft = match self.chat.answering.take() {
                Some(_) => Some(std::mem::take(&mut self.chat.set_aside)).filter(|t| !t.trim().is_empty()),
                None => self.chat.text(),
            };
            match draft {
                Some(draft) => self.chat.drafts.insert(id, draft),
                None => self.chat.drafts.remove(&id),
            };
        }
        self.chat.picked.clear();
        self.leave_voice();
        self.tasks.close();
        self.detach_staged_images();
        // What was dropped a moment ago was meant for the conversation left.
        self.chat.dropped.clear();
        self.chat.drops += 1;
        self.chat.close_controls();
        if let Some(mut live) = self.chat.live.take() {
            // One from a lost connection says nothing any more: it is attached anew on return.
            // The answer to a side question comes over the subscription too.
            if (live.running || self.aside_pending(&live.session_id)) && self.gateway.is_some() && self.chat.followed_on == self.generation {
                self.chat.boundaries.insert(live.session_id.clone(), self.chat.stream_after);
                if self.chat.stopping {
                    self.chat.stopped.insert(live.session_id.clone());
                }
                if !live.running {
                    // What it streamed is stored by now.
                    (live.stream, live.work) = Default::default();
                }
                self.chat.parked.insert(live.session_id.clone(), live);
            } else {
                self.detach(&live);
            }
        }
        self.chat.composer = text_editor::Content::new();
        self.commands = Default::default();
        self.clip = Default::default();
        self.chat.stream = markdown::Content::new();
        self.chat.stream_done = false;
        self.chat.tail_height = 0.0;
        self.chat.stopping = false;
        self.chat.composing = false;
        self.chat.notice = None;
    }

    /// The conversation is no more: its draft and its subscription go.
    pub(super) fn forget_chat(&mut self, session: &str) {
        self.chat.drafts.remove(session);
        self.chat.asides.remove(session);
        self.chat.stopped.remove(session);
        if let Some(live) = self.chat.parked.remove(session) {
            self.detach(&live);
        }
    }

    /// `session` is chosen: its draft comes back and it is attached.
    pub(super) fn enter_conversation(&mut self, session: &str) {
        if let Some(draft) = self.chat.drafts.get(session) {
            self.chat.composer = text_editor::Content::with_text(draft);
        }
        if let Some(note) = self.chat.notes.remove(session) {
            self.chat.notice = Some(note);
        }
        match self.chat.parked.remove(session) {
            Some(live) => {
                self.chat.stream = markdown::Content::parse(&live.stream);
                // Not the boundary of whatever was shown meanwhile.
                self.chat.stream_after = self.chat.boundaries.remove(session).unwrap_or_else(|| last_stored(&self.thread));
                self.chat.stopping = self.chat.stopped.remove(session);
                self.chat.follow(live, self.generation);
                self.follow_question();
            }
            None => self.attach(session),
        }
    }

    /// The composer answers the question asked now, and goes back to the message put aside when
    /// none is left.
    fn follow_question(&mut self) {
        let asked = self
            .chat
            .live
            .as_ref()
            .and_then(|l| l.prompts.first())
            .filter(|p| p.kind == PromptKind::Clarify)
            .map(|p| p.id.clone());
        if asked == self.chat.answering {
            return;
        }
        match (&self.chat.answering, &asked) {
            (None, Some(_)) => {
                self.chat.set_aside = self.chat.composer.text();
                self.chat.composer = text_editor::Content::new();
            }
            (Some(_), None) => {
                let draft = std::mem::take(&mut self.chat.set_aside);
                self.chat.composer = text_editor::Content::with_text(&draft);
            }
            _ => self.chat.composer = text_editor::Content::new(),
        }
        self.chat.answering = asked;
        self.chat.picked.clear();
    }

    pub(super) fn respond(&mut self, prompt_id: &str, value: String, typed: Option<String>) {
        if self.chat.responding.is_some() {
            return;
        }
        let Some(live) = &self.chat.live else { return };
        let Some(prompt) = live.prompts.iter().find(|p| p.id == prompt_id) else { return };
        let session = live.session_id.clone();
        let (method, field) = match prompt.kind {
            PromptKind::Approval => ("approval.respond", "choice"),
            PromptKind::Clarify => ("clarify.respond", "answer"),
        };
        let mut params = json!({"session_id": session, "execution_generation": prompt.generation, "prompt_id": prompt_id});
        params[field] = json!(value);
        let call = Call::Respond { session, prompt: prompt_id.to_string(), typed };
        if self.call(method, params, Decode::Value, call) {
            self.chat.responding = Some(prompt_id.to_string());
            self.chat.notice = None;
        }
    }

    pub(super) fn toggle_pick(&mut self, prompt_id: &str, choice: String) {
        // A choice tapped for a question that has ended is not a choice for the one shown now.
        if self.chat.live.as_ref().and_then(|l| l.prompts.first()).is_none_or(|p| p.id != prompt_id) {
            return;
        }
        match self.chat.picked.iter().position(|c| *c == choice) {
            Some(at) => {
                self.chat.picked.remove(at);
            }
            None => self.chat.picked.push(choice),
        }
    }

    /// Sends the picked choices, in the order offered. As a JSON list, so that a choice with a
    /// comma in it stays one.
    pub(super) fn send_picked(&mut self) {
        let Some(prompt) = self.chat.live.as_ref().and_then(|l| l.prompts.first()) else { return };
        let picked: Vec<&String> = prompt.choices.iter().filter(|c| self.chat.picked.contains(c)).collect();
        if picked.is_empty() {
            return;
        }
        let (id, value) = (prompt.id.clone(), json!(picked).to_string());
        self.respond(&id, value, None);
    }

    pub(super) fn on_responded(&mut self, session: &str, prompt: &str, typed: Option<String>, reply: Reply) {
        if self.chat.responding.as_deref() == Some(prompt) {
            self.chat.responding = None;
        }
        if self.selected.as_deref() != Some(session) {
            // Refused or unknown: said when the conversation is chosen again.
            match reply {
                Reply::Value(ack) if matches!(value_text(&ack, "status"), "resolved" | "already_resolved") => {}
                Reply::Failed(reason) if reason != UNANSWERED => self.note(session, format!("回答できませんでした（{}）", say(&reason))),
                _ => self.note(session, ANSWER_UNCONFIRMED.into()),
            }
            return;
        }
        match reply {
            Reply::Value(ack) if matches!(value_text(&ack, "status"), "resolved" | "already_resolved") => {
                if value_text(&ack, "status") == "already_resolved" {
                    self.chat.notice = Some("この質問はすでに回答されていました".into());
                }
                // Only while it still answers this one: a question settled first has already
                // given the composer back.
                if self.chat.answering.as_deref() == Some(prompt) && typed.is_some_and(|t| t == self.chat.composer.text()) {
                    self.chat.composer = text_editor::Content::new();
                }
                if let Some(live) = &mut self.chat.live {
                    live.prompts.retain(|p| p.id != prompt);
                }
                self.follow_question();
            }
            Reply::Failed(reason) if reason == UNANSWERED => {
                self.chat.notice = Some(ANSWER_UNCONFIRMED.into());
                self.attach(session);
            }
            Reply::Failed(reason) => self.chat.notice = Some(format!("回答できませんでした（{}）", say(&reason))),
            _ => {
                self.chat.notice = Some(ANSWER_UNCONFIRMED.into());
                self.attach(session);
            }
        }
    }

    pub(super) fn on_attached(&mut self, session: String, visit: u64, reply: Reply) -> Task<Msg> {
        let current = visit == self.open_seq && self.selected.as_deref() == Some(session.as_str());
        match reply {
            Reply::Value(snapshot) => {
                let Some(mut live) = Live::from_snapshot(&snapshot) else {
                    if current {
                        self.chat.notice = Some("会話の状態を読み取れませんでした".into());
                    }
                    return Task::none();
                };
                if !current {
                    self.detach(&live);
                    return Task::none();
                }
                // A reply that ended and still waits for the stored rows, with a turn queued after
                // it: carried over, it goes on waiting.
                let mut ended = None;
                if let Some(earlier) = self.chat.live.take() {
                    if earlier.subscription_id != live.subscription_id {
                        self.detach(&earlier);
                    }
                    ended = (self.chat.stream_done && !earlier.stream.is_empty()).then(|| earlier.stream.clone());
                    live.keep_turn(earlier);
                }
                let waits = ended.is_some_and(|ended| live.stream == ended);
                self.chat.stream = markdown::Content::parse(&live.stream);
                self.chat.stream_done = waits;
                if !waits {
                    self.chat.stream_after = last_stored(&self.thread);
                }
                self.chat.stopping = false;
                self.chat.follow(live, self.generation);
                self.follow_question();
                // The rows read before this subscription can no longer settle it: read again.
                if waits {
                    self.read_latest(&session, Fetch::Refresh);
                }
            }
            Reply::Failed(reason) if current => {
                self.chat.notice = Some(format!("会話に接続できないため、送信できません（{}）", say(&reason)));
            }
            _ => {}
        }
        Task::none()
    }

    /// An event for a conversation left while it ran.
    fn on_parked(&mut self, event: &GatewayEvent) {
        let answered = event.kind == "btw.complete";
        let pending = self.aside_pending(&event.session_id);
        let mut news = None;
        // One the reader stopped is no news, wherever they went since.
        let stopped = self.chat.stopped.contains(&event.session_id);
        let outcome = {
            let Some(live) = self.chat.parked.get_mut(&event.session_id) else { return };
            let before = announce::Before::of(live);
            let change = live.apply(event);
            if change == Change::Started {
                self.chat.stopped.remove(&event.session_id);
            }
            if change != Change::Resync {
                news = before.news(live);
            }
            let idle = !live.running && (change != Change::Ignored || answered);
            // One whose side question is not answered yet is followed on for that alone.
            let done = change == Change::Resync || (idle && !pending);
            let filed = if done || idle { transcript::file_subagents(&live.work) } else { Vec::new() };
            if idle {
                (live.stream, live.work) = Default::default();
            }
            (done, filed, event.session_id.clone())
        };
        self.chat.remember_subagents(outcome.1);
        match news {
            Some(news) if stopped => self.known(&event.session_id, news),
            Some(news) => self.announce(&event.session_id, news),
            None => {}
        }
        // Its turn over (or events missed), nothing is left to follow: it is attached anew on return.
        if outcome.0 {
            self.chat.stopped.remove(&outcome.2);
            // Still without its answer: events were missed, and it may have been among them.
            self.aside_lost(&outcome.2);
            if let Some(live) = self.chat.parked.remove(&outcome.2) {
                self.detach(&live);
                self.read_list();
            }
        }
    }

    pub(super) fn on_notify(&mut self, event: &GatewayEvent) -> Task<Msg> {
        if event.kind == "btw.complete" {
            self.aside_answered(event);
        }
        if self.chat.parked.contains_key(&event.session_id) {
            self.on_parked(event);
            return Task::none();
        }
        // One the reader stopped is no news.
        let stopped = self.chat.stopping;
        let Some((change, news, filed)) = self.chat.live.as_mut().map(|live| {
            let before = announce::Before::of(live);
            let change = live.apply(event);
            let news = before.news(live).filter(|_| change != Change::Resync);
            let filed = if matches!(change, Change::Finished) { transcript::file_subagents(&live.work) } else { Vec::new() };
            (change, news, filed)
        }) else {
            return Task::none();
        };
        self.chat.remember_subagents(filed);
        match news {
            Some(news) if stopped => self.known(&event.session_id, news),
            Some(news) => self.announce(&event.session_id, news),
            None => {}
        }
        let Some(live) = &mut self.chat.live else { return Task::none() };
        match change {
            Change::Ignored => {}
            Change::Updated => {
                if let (Some(thread), Some(title)) = (&mut self.thread, &live.title) {
                    thread.title = title.clone();
                }
            }
            Change::Started => {
                self.chat.turns += 1;
                self.chat.stream = markdown::Content::new();
                self.chat.stream_done = false;
                self.chat.stream_after = last_stored(&self.thread);
                self.chat.stopping = false;
                self.chat.notice = None;
            }
            Change::Streamed(added) => self.chat.stream.push_str(&added),
            Change::Finished => {
                let session = live.session_id.clone();
                self.chat.stream_done = true;
                self.chat.ended_since_send = true;
                self.chat.stopping = false;
                self.chat.sent = None;
                self.read_latest(&session, Fetch::Refresh);
                self.read_list();
            }
            Change::Resync => {
                let session = live.session_id.clone();
                // An answer may be among what was missed, and nothing brings it back.
                self.aside_lost(&session);
                self.attach(&session);
                self.read_latest(&session, Fetch::Refresh);
            }
        }
        self.follow_question();
        Task::none()
    }

    /// The composer's main button: it answers the question asked, steers a running turn, and
    /// sends otherwise.
    /// The answer button, for the question `prompt` that it was pressed for.
    pub(super) fn answer(&mut self, prompt: &str) {
        if self.chat.answering.as_deref() == Some(prompt) {
            self.submit_primary();
        }
    }

    pub(super) fn submit_primary(&mut self) {
        if let Some(prompt) = self.chat.answering.clone() {
            if let Some(answer) = self.chat.text() {
                self.respond(&prompt, answer.trim().to_string(), Some(answer));
            }
        } else if self.run_typed_command() {
        } else if self.chat.live.as_ref().is_some_and(|l| l.running) {
            // A picture still being read or attached cannot steer the running turn.
            if self.chat.image_busy() {
                return;
            }
            if self.chat.has_attachments() { self.submit(true) } else { self.steer() }
        } else {
            self.submit(false);
        }
    }

    /// Sends the composer's text as a turn: now, or (`queued`) after the running one.
    pub(super) fn submit(&mut self, queued: bool) {
        let text = self.chat.text().unwrap_or_default();
        if text.trim().is_empty() && !self.chat.has_attachments() {
            return;
        }
        self.send_text(text, queued, true);
    }

    /// `composed`: the text is the composer's, not a message sent again.
    pub(super) fn send_text(&mut self, text: String, queued: bool, composed: bool) {
        let Some(live) = self.chat.live.as_ref().filter(|l| !l.waiting() && (queued || !l.running)) else { return };
        if self.chat.sending.is_some() || self.chat.steering.contains(&live.session_id) || self.chat.image_busy() {
            return;
        }
        if text.trim().is_empty() && !self.chat.has_attachments() {
            return;
        }
        let session = live.session_id.clone();
        let subscription = live.subscription_id.clone();
        let files = if composed { self.chat.references() } else { String::new() };
        let mut params = json!({"session_id": session, "input_id": self.chat.new_id(), "text": with_files(&text, &files)});
        if queued {
            params["queued"] = json!(true);
        }
        let call = Call::Submit { session: session.clone(), text, files, queued, composed, locks: true };
        if self.call("prompt.submit", params, Decode::Value, call) {
            self.chat.sending = Some(session);
            self.chat.sent_on = Some(subscription);
            self.chat.ended_since_send = false;
            self.chat.notice = None;
        }
    }

    fn steer(&mut self) {
        let Some(live) = self.chat.live.as_ref().filter(|l| l.running && !l.waiting()) else { return };
        if self.chat.image_busy() || self.chat.sending.is_some() || self.chat.steering.contains(&live.session_id) {
            return;
        }
        let Some(text) = self.chat.text() else { return };
        let session = live.session_id.clone();
        let params = json!({"session_id": session, "execution_generation": live.execution_generation, "text": text});
        if self.call("session.steer", params, Decode::Value, Call::Steer { session: session.clone(), text }) {
            self.chat.steering.insert(session);
            self.chat.notice = None;
        }
    }

    pub(super) fn stop_turn(&mut self) {
        let Some(live) = self.chat.live.as_ref().filter(|l| l.running && !self.chat.stopping) else { return };
        let session = live.session_id.clone();
        let params = json!({"session_id": session, "execution_generation": live.execution_generation});
        if self.call("session.interrupt", params, Decode::Value, Call::Interrupt { session, turn: self.chat.turns }) {
            self.chat.stopping = true;
        }
    }

    /// Empties the composer (or the draft) of `session` if it still holds just what was sent.
    fn clear_sent(&mut self, session: &str, sent: &str) {
        if self.selected.as_deref() == Some(session) {
            // While the composer answers a question, the message is the one put aside.
            if self.chat.answering.is_some() {
                if self.chat.set_aside == sent {
                    self.chat.set_aside.clear();
                }
            } else if self.chat.composer.text() == sent {
                self.chat.composer = text_editor::Content::new();
            }
        } else if self.chat.drafts.get(session).is_some_and(|d| d == sent) {
            self.chat.drafts.remove(session);
        }
    }

    pub(super) fn on_submitted(&mut self, session: String, text: String, files: String, queued: bool, composed: bool, reply: Reply) -> Task<Msg> {
        let current = self.selected.as_deref() == Some(session.as_str());
        match reply {
            Reply::Value(receipt) => {
                let admission = value_text(&receipt, "admission_id");
                let status = value_text(&receipt, "status");
                if admission.is_empty() || !matches!(status, "started" | "queued" | "terminal") {
                    self.note(&session, UNCONFIRMED.into());
                    if current {
                        self.attach(&session);
                    }
                    return Task::none();
                }
                // What is typed stays when the message was sent again, even if it says the same.
                if composed {
                    self.clear_sent(&session, &text);
                    if current {
                        self.chat.attachments.clear();
                    }
                }
                self.read_list();
                if !current {
                    return Task::none();
                }
                // Over already: nothing is queued or running, and the rows have what it did.
                if status == "terminal" {
                    self.read_latest(&session, Fetch::Refresh);
                    return Task::none();
                }
                if queued && status == "queued" {
                    self.chat.notice = Some("次のターンに予約しました".into());
                    return Task::none();
                }
                // The turn was seen to end, or the conversation was subscribed to anew since (its
                // snapshot says what runs): the stored rows have what happened.
                let sent_on = self.chat.sent_on.as_deref();
                let followed = self.chat.live.as_ref().is_some_and(|l| sent_on == Some(l.subscription_id.as_str()));
                if self.chat.ended_since_send || !followed {
                    self.read_latest(&session, Fetch::Refresh);
                    return Task::none();
                }
                self.chat.sent = Some(admission.to_string());
                if let Some(live) = &mut self.chat.live {
                    live.running = true;
                    live.error = None;
                }
                if let Some(thread) = &mut self.thread {
                    self.chat.local_rows += 1;
                    let key = i64::MIN + self.chat.local_rows;
                    thread.entries.push(Entry { key, role: Role::User, text: with_files(&text, &files), work: None, at: clock::now() });
                }
                self.window.from_bottom = 0.0;
                return operation::snap_to(scroller_id(), scrollable::RelativeOffset::START);
            }
            // No answer is not a refusal: the Gateway may have it, so it is not sent again unasked.
            Reply::Failed(reason) if reason == UNANSWERED => {
                self.note(&session, UNCONFIRMED.into());
                if current {
                    self.attach(&session);
                    self.read_latest(&session, Fetch::Refresh);
                }
            }
            Reply::Failed(reason) => self.note(&session, format!("送信できませんでした（{}）", say(&reason))),
            _ => {}
        }
        Task::none()
    }

    pub(super) fn on_steered(&mut self, session: &str, text: &str, reply: Reply) {
        self.chat.steering.remove(session);
        let notice = match reply {
            Reply::Value(ack) if value_text(&ack, "status") != "rejected" => {
                self.clear_sent(session, text);
                // Nothing to act on: it is only said to whoever is still there.
                if self.selected.as_deref() == Some(session) {
                    self.chat.notice = Some("方針変更を送信しました".into());
                }
                return;
            }
            Reply::Failed(reason) if reason == UNANSWERED => STEER_UNCONFIRMED.to_string(),
            Reply::Failed(reason) => format!("方針変更を送信できませんでした（{}）", say(&reason)),
            _ => "方針変更を送信できませんでした".to_string(),
        };
        self.note(session, notice);
    }

    /// Says `notice` under the conversation it is about: now, or when it is next chosen.
    pub(super) fn note(&mut self, session: &str, notice: String) {
        if self.selected.as_deref() == Some(session) {
            self.chat.notice = Some(notice);
        } else {
            self.chat.notes.insert(session.to_string(), notice);
        }
    }

    pub(super) fn on_interrupted(&mut self, session: &str, turn: u64, reply: Reply) {
        if matches!(reply, Reply::Failed(_)) {
            self.chat.stopped.remove(session);
        }
        // Its turn may be over and the next one running.
        if self.selected.as_deref() != Some(session) || turn != self.chat.turns {
            return;
        }
        match reply {
            Reply::Value(handle) if value_text(&handle, "execution_state") == "idle" => {
                self.chat.stopping = false;
                if let Some(live) = &mut self.chat.live {
                    live.running = !live.queued.is_empty();
                }
                self.chat.stream_done = true;
                self.read_latest(session, Fetch::Refresh);
            }
            Reply::Failed(reason) => {
                self.chat.stopping = false;
                self.chat.notice = Some(format!("停止できませんでした（{}）", say(&reason)));
            }
            // The turn's end comes as an event.
            _ => {}
        }
    }

    /// Makes a conversation and opens it.
    pub(super) fn new_chat(&mut self) -> Task<Msg> {
        if self.chat.creating.is_some() || self.gateway.is_none() {
            return Task::none();
        }
        let request_id = self.chat.new_id();
        let kind = if self.opts.touch { "mobile" } else { "desktop" };
        let params = json!({"source": "gui", "request_id": request_id, "client": {"name": "hermes-lite", "kind": kind}});
        self.close_actions();
        self.show_chats();
        self.leave_conversation();
        if let Some(previous) = self.thread.take() {
            self.history.put(previous);
        }
        self.selected = None;
        self.expanded.clear();
        self.open_error = None;
        self.older_pending = false;
        self.awaiting_draw = false;
        self.timing = None;
        self.open_seq += 1;
        self.thread_epoch += 1;
        self.pane = Pane::Thread;
        if self.call("session.create", params, Decode::Value, Call::Create { visit: self.open_seq }) {
            self.chat.creating = Some(self.open_seq);
            self.opening = true;
            self.thread = Some(Thread { title: UNTITLED.into(), ..Thread::default() });
        }
        Task::none()
    }

    pub(super) fn on_created(&mut self, visit: u64, reply: Reply) -> Task<Msg> {
        self.chat.creating = None;
        match reply {
            Reply::Value(snapshot) => {
                let Some(live) = Live::from_snapshot(&snapshot) else {
                    return self.create_failed(visit, "応答を読み取れませんでした");
                };
                if visit != self.open_seq {
                    self.detach(&live);
                    return Task::none();
                }
                let id = live.session_id.clone();
                self.selected = Some(id.clone());
                self.thread = Some(Thread { session_id: id.clone(), loaded: true, ..Thread::default() });
                self.opening = false;
                self.thread_epoch += 1;
                self.chat.follow(live, self.generation);
                let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
                self.list.fresh = Some(id.clone());
                let row = SessionRow { id, last_active: now, ..SessionRow::default() };
                self.sessions.insert(0, row);
                self.place_shared();
                Task::none()
            }
            Reply::Failed(reason) => self.create_failed(visit, &reason),
            _ => Task::none(),
        }
    }

    fn create_failed(&mut self, visit: u64, reason: &str) -> Task<Msg> {
        if visit == self.open_seq {
            self.opening = false;
            self.open_error = Some(format!("新しい会話を作れませんでした（{}）", say(&reason)));
        }
        Task::none()
    }

    /// The connection is gone: nothing on its way will answer.
    pub(super) fn chat_disconnected(&mut self) {
        if let Some(session) = self.chat.sending.take() {
            self.note(&session, UNCONFIRMED.into());
        }
        for session in std::mem::take(&mut self.chat.steering) {
            self.note(&session, STEER_UNCONFIRMED.into());
        }
        self.chat.responding = None;
        self.asides_disconnected();
        self.tasks.close();
        let in_flight = self.chat.encoding.is_some() || self.chat.attaching.is_some();
        self.chat.attaching = None;
        self.chat.encoding = None;
        let dropped_images = in_flight || self.chat.has_attachments() || !self.chat.attach_queue.is_empty() || self.chat.pending_picks > 0;
        self.chat.attachments.clear();
        self.chat.attach_queue.clear();
        self.chat.pending_picks = 0;
        self.chat.pick_id = None;
        self.chat.pick_scope = None;
        if dropped_images {
            let message = "接続が切れたため、添付は外れました。もう一度選んでください";
            match self.chat.notice.as_mut() {
                Some(notice) => {
                    notice.push(' ');
                    notice.push_str(message);
                }
                None => self.chat.notice = Some(message.into()),
            }
        }
        self.chat.control_busy = None;
        self.chat.picker = super::controls::Picker::Closed;
        if self.chat.creating.take() == Some(self.open_seq) {
            self.open_error = Some("接続が切れたため、新しい会話を作れませんでした".into());
        }
        self.chat.stopping = false;
        // Their subscriptions went with the connection.
        self.chat.parked.clear();
        self.chat.stopped.clear();
    }

    pub(super) fn reconnect(&mut self) -> Task<Msg> {
        if self.opts.token_file.is_some() {
            if self.connect_with_token() {
                return self.retry_later();
            }
        } else if !self.resume_login() {
            self.connection = None;
            self.phase = Phase::SignIn(None);
        }
        Task::none()
    }

    /// After a lost connection, tries again by itself, waiting longer each time.
    pub(super) fn retry_later(&mut self) -> Task<Msg> {
        let can = self.opts.token_file.is_some() || self.login.as_ref().is_some_and(|l| !l.cookies.is_empty());
        // One waiting try per connection: a reconnect by hand makes the earlier timer moot.
        if !can || self.retry_pending == Some(self.generation) {
            return Task::none();
        }
        self.retry_pending = Some(self.generation);
        let delay = Duration::from_secs(1 << self.retries.min(5)).min(RETRY_MAX);
        self.retries += 1;
        let generation = self.generation;
        // Made when polled: the timer needs the runtime, which tests do not have.
        let timer = async move { tokio::time::sleep(delay).await };
        Task::perform(timer, move |()| Msg::AutoReconnect(generation))
    }

    /// Whether anything is shown below the stored rows.
    pub(super) fn has_tail(&self) -> bool {
        self.chat.live.as_ref().is_some_and(|l| !l.stream.is_empty() || self.shows_work(l) || l.running || !l.queued.is_empty() || l.error.is_some())
    }

    /// The turn's work is below the rows until they show it: a turn that ended without a
    /// reply leaves its work as the rows' trailing entry.
    fn shows_work(&self, live: &Live) -> bool {
        let trailing = self.thread.as_ref().and_then(|t| t.entries.last()).is_some_and(|e| e.key == i64::MIN);
        !live.work.is_empty() && !(self.chat.stream_done && trailing)
    }

    pub(super) fn tail_height(&self) -> f32 {
        if self.has_tail() { self.chat.tail_height } else { 0.0 }
    }

    /// The tail grew. Scrolled up, the rows being read stay where they are.
    pub(super) fn stream_measured(&mut self, height: f32) -> Task<Msg> {
        let grew = height - self.chat.tail_height;
        self.chat.tail_height = height;
        if grew > 0.5 && self.window.from_bottom > 40.0 {
            return operation::scroll_by(scroller_id(), scrollable::AbsoluteOffset { x: 0.0, y: grew });
        }
        Task::none()
    }

    /// The reply being streamed, what the turn is doing, and the prompts waiting after it.
    pub(super) fn tail_view(&self) -> Option<Element<'_, Msg>> {
        let live = self.chat.live.as_ref().filter(|_| self.has_tail())?;
        let mut parts = Column::new().spacing(6).width(Fill);
        if self.shows_work(live) {
            parts = parts.push(self.work_view(reply::LIVE_WORK, &live.work));
        }
        if live.partial && !live.stream.is_empty() {
            parts = parts.push(text("…（一部が抜けています。返信が終わると全文を読み込みます）").size(13).style(text::secondary));
        }
        if !live.stream.is_empty() {
            parts = parts.push(self.markdown_view(self.chat.stream.items()));
            for path in transcript::media(&live.stream) {
                parts = parts.push(self.preview_view(path));
            }
        }
        if live.running && !self.chat.stream_done {
            let doing = match (&live.tool, live.status.as_str()) {
                _ if live.waiting() => "回答を待っています".to_string(),
                (Some(tool), _) => {
                    let done = live.work.calls.iter().filter(|c| !c.output.is_empty() || c.failed).count();
                    let done = if done == 0 { String::new() } else { format!(" · {done} 件完了") };
                    format!("ツールを実行中: {}{done}", transcript::truncate(tool, 120))
                }
                (None, "") => "応答中…".to_string(),
                (None, status) => status.to_string(),
            };
            parts = parts.push(text(doing).size(13).style(text::secondary));
        }
        for queued in live.queued.iter().filter(|q| Some(&q.admission_id) != self.chat.sent.as_ref()) {
            let label = format!("予約: {}", transcript::truncate(&queued.text, 200));
            let bubble = container(text(label).size(13).style(text::secondary)).padding([6, 10]).style(container::bordered_box);
            parts = parts.push(container(bubble).align_right(Fill));
        }
        if let Some(error) = &live.error {
            parts = parts.push(text(error.as_str()).size(14).style(text::danger));
        }
        let tail = sensor(container(parts).padding([8, 16]).width(Fill))
            .on_show(Msg::StreamMeasured)
            .on_resize(Msg::StreamMeasured);
        Some(tail.into())
    }

    /// The question or approval waiting for an answer, above the composer: the oldest one.
    pub(super) fn prompt_view<'a>(&'a self) -> Element<'a, Msg> {
        // Nothing, in a place of its own (see `composer_view`).
        let live = self.chat.live.as_ref().filter(|_| self.selected.is_some());
        let Some((live, prompt)) = live.and_then(|l| Some((l, l.prompts.first()?))) else { return Column::new().into() };
        let free = self.gateway.is_some() && self.chat.responding.is_none();
        let title = match prompt.kind {
            PromptKind::Approval => "承認待ち",
            PromptKind::Clarify => "追加の質問",
        };
        let title = match live.prompts.len() {
            1 => title.to_string(),
            count => format!("{title}（1/{count} 件）"),
        };
        let card = column![text(title).size(13).style(text::warning)].spacing(8);
        let card = match prompt.kind {
            PromptKind::Approval => self.approval(card, live, prompt, free),
            PromptKind::Clarify => self.clarify(card, prompt, free),
        };
        let card = container(card).padding(10).width(Fill).style(container::bordered_box);
        // Never more than half of what is in view; the rest scrolls.
        let visible = self.height - self.insets.top - self.insets.bottom;
        let card = scrollable(container(card).padding([4, 10])).id(prompt_scroller_id());
        let card: Element<'a, Msg> = container(card).max_height((visible * 0.5).max(120.0)).width(Fill).into();
        if self.opts.touch { crate::touch::on_hold(card, Msg::PromptTouched) } else { card }
    }

    fn approval<'a>(&'a self, mut card: Column<'a, Msg>, live: &'a Live, prompt: &'a Prompt, free: bool) -> Column<'a, Msg> {
        if !prompt.description.is_empty() {
            card = card.push(text(prompt.description.as_str()).size(14));
        }
        if let Some((endpoint, _)) = &self.account {
            card = card.push(text(format!("接続先: {}", endpoint.origin())).size(13).style(text::secondary));
        }
        if !live.cwd.is_empty() {
            card = card.push(text(format!("作業場所: {}", live.cwd)).size(13).style(text::secondary));
        }
        let detail = if prompt.diff.is_empty() {
            prompt.command.clone()
        } else if prompt.path.is_empty() {
            prompt.diff.clone()
        } else {
            format!("{}\n\n{}", prompt.path, prompt.diff)
        };
        if !detail.is_empty() {
            // Whole: every character of what is being allowed is on the card.
            let code = text(detail).size(13).font(Font::MONOSPACE).wrapping(text::Wrapping::WordOrGlyph);
            card = card.push(container(code).padding(8).width(Fill).style(container::rounded_box));
        }
        if !prompt.reviewable() {
            let note = "このアプリでは内容を確認できないため、許可できません。PC で確認してください。";
            card = card.push(text(note).size(13).style(text::danger));
        }
        let answer = |choice: &str| Msg::Respond { prompt: prompt.id.clone(), value: choice.to_string() };
        let allow = self.command("今回のみ許可", (free && prompt.reviewable()).then(|| answer("once")), true);
        let deny = self.command("拒否", (free && prompt.offers("deny")).then(|| answer("deny")), false);
        card.push(row![allow, deny].spacing(12))
    }

    fn clarify<'a>(&'a self, mut card: Column<'a, Msg>, prompt: &'a Prompt, free: bool) -> Column<'a, Msg> {
        card = card.push(text(prompt.question.as_str()).size(15));
        for choice in &prompt.choices {
            let picked = prompt.multi_select && self.chat.picked.contains(choice);
            let mark = match (prompt.multi_select, picked) {
                (false, _) => "▸",
                (true, false) => "☐",
                (true, true) => "☑",
            };
            let label = text(format!("{mark} {choice}")).size(14);
            let msg = if prompt.multi_select {
                Msg::Pick(prompt.id.clone(), choice.clone())
            } else {
                Msg::Respond { prompt: prompt.id.clone(), value: choice.clone() }
            };
            let padding = self.target([6, 10], [13, 12]);
            card = card.push(if free {
                container(self.tappable(label, msg, true, Fill, padding)).width(Fill).into()
            } else {
                Element::from(container(label).padding(padding).width(Fill))
            });
        }
        if prompt.multi_select {
            let count = self.chat.picked.len();
            let label = if count == 0 { "選択を送信".to_string() } else { format!("選択を送信（{count} 件）") };
            card = card.push(self.command(label, (free && count > 0).then_some(Msg::SendPicked), true));
        }
        let hint = if prompt.choices.is_empty() {
            "下の欄に入力して「回答」を押してください"
        } else {
            "ほかの答えは、下の欄に入力して「回答」を押してください"
        };
        card.push(text(hint).size(13).style(text::secondary))
    }

    /// A button, greyed and dead without a message.
    pub(super) fn command<'a>(&self, label: impl text::IntoFragment<'a>, msg: Option<Msg>, primary: bool) -> Element<'a, Msg> {
        let label = text(label).size(14);
        if !self.opts.touch {
            let style = if primary { button::primary } else { button::secondary };
            return button(label).style(style).padding([8, 14]).on_press_maybe(msg).into();
        }
        let enabled = msg.is_some();
        let style = move |theme: &iced::Theme| {
            let palette = theme.extended_palette();
            let pair = match (enabled, primary) {
                (false, _) => palette.background.weak,
                (true, true) => palette.primary.base,
                (true, false) => palette.background.strong,
            };
            container::Style {
                background: Some(pair.color.into()),
                // A dead button reads as one: its words are faded.
                text_color: Some(if enabled { pair.text } else { pair.text.scale_alpha(0.4) }),
                border: iced::border::rounded(4),
                ..container::Style::default()
            }
        };
        let face = container(label).padding([13, 16]).style(style);
        match msg {
            Some(msg) => access::pressable(mouse_area(face).on_release(Msg::Tap(Box::new(msg)))),
            None => access::pressable_as(face, access::Button { disabled: true, ..Default::default() }),
        }
    }

    fn editor(&self, placeholder: &'static str) -> Element<'_, Msg> {
        let touch = self.opts.touch;
        let (offering, marked) = self.offering();
        let editor = text_editor::TextEditor::new(&self.chat.composer)
            .id(composer_id())
            .placeholder(placeholder)
            .size(15)
            .padding(if touch { 12 } else { 9 })
            // One line to begin with; it grows with what is typed.
            .min_height(20.0)
            .max_height(140.0_f32.min((self.visible_height() - 24.0).max(40.0)))
            .on_action(Msg::Compose)
            .key_binding(move |press| {
                // On a keyboard of its own, Enter sends and Shift+Enter breaks the line; the
                // on-screen keyboard's Enter breaks the line, and the button sends.
                let focused = matches!(press.status, text_editor::Status::Focused { .. });
                // Pasting looks for a picture where there is no text.
                let v = press.key.to_latin(press.physical_key).is_some_and(|c| c.eq_ignore_ascii_case(&'v'));
                if !touch && focused && v && press.modifiers.command() && !press.modifiers.alt() {
                    return Some(Binding::Custom(Msg::Paste));
                }
                // Completions are chosen from here too; Enter still sends until one is marked.
                if !touch && focused && offering && press.modifiers.is_empty() {
                    let chosen = match press.key {
                        keyboard::Key::Named(Named::ArrowUp) => Some(command::CommandMsg::Step(-1)),
                        keyboard::Key::Named(Named::ArrowDown) => Some(command::CommandMsg::Step(1)),
                        keyboard::Key::Named(Named::Tab) => Some(command::CommandMsg::ChooseMarked),
                        keyboard::Key::Named(Named::Enter) if marked => Some(command::CommandMsg::ChooseMarked),
                        _ => None,
                    };
                    if let Some(msg) = chosen {
                        return Some(Binding::Custom(Msg::Command(msg)));
                    }
                }
                if !touch && focused && press.key == keyboard::Key::Named(Named::Enter) && !press.modifiers.shift() {
                    Some(Binding::Custom(Msg::Submit))
                } else {
                    Binding::from_key_press(press)
                }
            });
        // iced's editor answers only the mouse; by touch a long press offers to paste.
        if touch {
            let offer = Msg::Hold(Box::new(Msg::Clip(ClipMsg::Offer)));
            let editor = crate::touch::on_hold(crate::touch::tap_as_click(editor), offer);
            access::editable(editor, format!("{placeholder} {}", self.chat.composer.text()).trim().to_string())
        } else {
            editor.into()
        }
    }

    /// How tall what stands above the composer may be. On a phone on its side with the keyboard up
    /// it is all there is beside the composer, which stays in view; but not while a picker is
    /// open, which is where the text goes then.
    fn room_above_composer(&self) -> f32 {
        if !self.opts.touch || !matches!(self.chat.picker, super::controls::Picker::Closed) {
            return f32::INFINITY;
        }
        let header = if self.short() { 0.0 } else { 44.0 };
        (self.visible_height() - header - COMPOSER_LINE).max(46.0)
    }

    pub(super) fn composer_view(&self) -> Element<'_, Msg> {
        if self.selected.is_none() {
            return space::horizontal().into();
        }
        let live = self.chat.live.as_ref();
        let online = self.gateway.is_some() && live.is_some();
        let running = live.is_some_and(|l| l.running);
        let waiting = live.is_some_and(|l| l.waiting());
        let has_text = self.chat.text().is_some();
        let steering = self.selected.as_ref().is_some_and(|s| self.chat.steering.contains(s));
        let files = self.chat.has_attachments();
        let busy_image = self.chat.image_busy();
        let idle = online && self.chat.sending.is_none() && !steering && !waiting && !busy_image;
        let answering = self.chat.answering.is_some();

        let placeholder = match (live, running) {
            // The editor draws its placeholder under text still being composed.
            _ if self.chat.composing => "",
            _ if self.gateway.is_none() => "接続していません",
            (None, _) => "会話の状態を確認中…",
            _ if answering => "回答を入力",
            _ if waiting => "承認か拒否を選んでください",
            (_, true) => "方針変更か次の依頼",
            _ => "メッセージ",
        };
        let stop_label = if self.chat.stopping { "停止中…" } else { "■ 停止" };
        let stop = (online && !self.chat.stopping).then_some(Msg::Stop);
        let primary = if answering {
            let ready = online && self.chat.responding.is_none() && has_text;
            // Sent for the question pressed for: one that ended while the finger was down sends nothing.
            let asked = self.chat.answering.clone().filter(|_| ready).map(Msg::Answer);
            self.command("回答", asked, true)
        } else if running && !has_text && !files {
            self.command(stop_label, stop.clone(), true)
        } else if running && files {
            self.command(if busy_image { "送信中…" } else { "予約" }, (idle && !self.chat.stopping).then_some(Msg::Queue), true)
        } else {
            let label = match (self.chat.sending.is_some() || steering, running) {
                (true, _) => "送信中…",
                (false, true) => "方針変更",
                (false, false) => "送信",
            };
            self.command(label, (idle && (has_text || files)).then_some(Msg::Submit), true)
        };
        // The controls sit in their own collapsible panel, collapsed by default, so the composer
        // keeps the input and the send button in view. The picker and attached pictures stay above
        // the editor.
        let picking = !matches!(self.chat.picker, super::controls::Picker::Closed);
        let panel = if self.chat.controls_open && !(picking && self.short()) {
            self.controls_panel()
        } else {
            column![].into()
        };
        // The picker is only drawn with the panel; a response that landed while the
        // controls were collapsed must not float over the collapsed composer.
        let picker = if self.chat.controls_open {
            self.picker_view()
        } else {
            column![].into()
        };
        let above: Vec<Element<'_, Msg>> = std::iter::once(panel)
            .chain([self.drop_hint(), picker, self.attachment_bar()])
            .chain([self.recording_view(), self.aside_view(), self.tasks_view()].into_iter().flatten())
            .chain([self.clip_view(), self.command_view()].into_iter().flatten())
            .collect();
        // Most of them are empty, with the spacing around them all the same.
        let gap = if self.short() { 0.0 } else { 6.0 };
        let commands = container(Column::with_children(above).spacing(gap)).max_height(self.room_above_composer());
        // Four places whatever they hold: the editor keeps its focus (and the keyboard) only
        // while it stays at the same place. An empty column, not a space of no height, which iced
        // would leave out of the column.
        let note: Element<'_, Msg> = match (&self.phase, &self.chat.notice) {
            // A narrow window shows no list: a lost connection is said here too.
            (Phase::Offline(reason), notice) => {
                let lost = text(format!("{reason}（自動で再接続します）")).size(13).style(text::danger);
                let now = self.tappable(text("再接続").size(13), Msg::Reconnect, true, Length::Shrink, self.target([2, 8], [8, 12]));
                let line = row![lost.width(Fill), now].spacing(8).align_y(iced::Alignment::Center);
                match notice {
                    Some(notice) => column![text(notice.as_str()).size(13).style(text::secondary), line].spacing(4).into(),
                    None => line.into(),
                }
            }
            (_, Some(note)) => text(note.as_str()).size(13).style(text::secondary).into(),
            (_, None) => Column::new().into(),
        };
        // The toggle stays beside the input: "+" while the controls are collapsed, "−" while they
        // are expanded. It shows only that sign, so the composer does not grow just to reach it.
        let toggle = self.command(
            if self.chat.controls_open { "−" } else { "+" },
            Some(Msg::ToggleControls),
            false,
        );
        let line = row![toggle, self.editor(placeholder), primary].spacing(8).align_y(iced::Alignment::Center);
        let more: Element<Msg> = if answering && running {
            container(self.command(stop_label, stop, false)).align_right(Fill).into()
        } else if running && has_text && !files {
            let queue = self.command("予約", idle.then_some(Msg::Queue), false);
            let stop = self.command(stop_label, stop, false);
            let aside = self.command("ついでに質問", (idle && !answering).then_some(Msg::Aside(aside::AsideMsg::Ask)), false);
            container(row![aside, queue, stop].spacing(8).wrap()).align_right(Fill).into()
        } else if running && files {
            container(self.command(stop_label, stop, false)).align_right(Fill).into()
        } else {
            // Idle: the image button lives in the controls panel, so this row stays empty.
            container(column![]).into()
        };
        container(column![commands, note, line, more].spacing(4)).padding([6, 10]).width(Fill).into()
    }
}

/// The composer with one line in it, on a phone.
const COMPOSER_LINE: f32 = 75.0;

#[cfg(test)]
mod tests {
    use super::*;
    use hermes_core::gateway::Command;
    use tokio::sync::mpsc::UnboundedReceiver;

    use super::super::images::ImageMsg;
    use super::super::message::MessageOp;

    struct Bench {
        app: App,
        sent: UnboundedReceiver<Command>,
    }

    #[test]
    fn a_phone_on_its_side_with_the_keyboard_up_keeps_the_composer_in_view() {
        let (mut app, _) = App::new(Options { touch: true, ..Options::default() }, Instant::now());
        (app.width, app.height) = (880.0, 392.0);
        (app.insets.top, app.insets.bottom) = (24.0, 246.0);
        assert!(app.short(), "the title makes way");
        assert!(app.room_above_composer() + COMPOSER_LINE <= app.visible_height());
        assert!(app.room_above_composer() >= app.offer_height(), "one completion shows");
        app.insets.bottom = 24.0;
        assert!(!app.short() && app.room_above_composer() > 200.0);
        app.opts.touch = false;
        assert!(app.room_above_composer().is_infinite());
    }

    impl Bench {
        /// A connected app with nothing open.
        fn new() -> Self {
            let (mut app, _) = App::new(Options::default(), Instant::now());
            let (handle, sent) = Handle::detached();
            let _ = app.on_gateway(Event::Connected { handle, cookies: None });
            let mut bench = Self { app, sent };
            bench.drain();
            bench.app.calls.clear();
            bench
        }

        /// The calls made since the last look, as (id, method, params).
        fn drain(&mut self) -> Vec<(u64, &'static str, serde_json::Value)> {
            std::iter::from_fn(|| self.sent.try_recv().ok())
                .map(|c| {
                    let (id, method, params) = c.call();
                    (id, method, params.clone())
                })
                .collect()
        }

        fn call(&mut self, method: &str) -> (u64, serde_json::Value) {
            let calls = self.drain();
            let found = calls.iter().find(|c| c.1 == method).unwrap_or_else(|| panic!("no {method} in {calls:?}"));
            (found.0, found.2.clone())
        }

        fn answer(&mut self, id: u64, reply: Reply) {
            let at = Instant::now();
            let _ = self.app.on_gateway(Event::Reply { id, reply, received: at, decoded: at });
        }

        fn event(&mut self, seq: i64, kind: &str, payload: serde_json::Value) {
            let event = GatewayEvent { kind: kind.into(), session_id: "s".into(), payload, seq: Some(seq), replay_epoch: "e".into(), execution_generation: Some(1) };
            let _ = self.app.on_gateway(Event::Notify(Box::new(event)));
        }

        /// Opens conversation "s" and attaches it, idle.
        fn open(&mut self) {
            let _ = self.app.select("s".into());
            let (id, _) = self.call("session.resume");
            self.answer(id, Reply::Value(snapshot("s", "sub")));
        }

        /// The subscription asked for is there, idle.
        fn answer_attach(&mut self, session: &str) {
            let (id, _) = self.call("session.resume");
            self.answer(id, Reply::Value(snapshot(session, "sub3")));
        }

        fn type_text(&mut self, text: &str) {
            self.app.chat.composer = text_editor::Content::with_text(text);
        }

        fn typed(&self) -> String {
            self.app.chat.composer.text()
        }

        fn rows(&self) -> Vec<String> {
            self.app.thread.as_ref().unwrap().entries.iter().map(|e| e.text.clone()).collect()
        }
    }

    fn snapshot(session: &str, subscription: &str) -> serde_json::Value {
        json!({"session_id": session, "subscription_id": subscription, "replay_epoch": "e", "last_sequence": 0,
               "execution_generation": 1, "running": false, "pending": [], "prompts": []})
    }

    fn receipt(status: &str) -> Reply {
        Reply::Value(json!({"admission_id": "a", "status": status}))
    }

    #[test]
    fn pasting_takes_the_text_and_without_any_the_picture() {
        static ASKED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let mut t = Bench::new();
        t.open();
        t.app.opts.paste_images = Some(|id| ASKED.store(id, std::sync::atomic::Ordering::Relaxed));
        let _ = t.app.update(Msg::ImageOp(ImageMsg::Pasted(t.app.image_scope(), Some("二行\nの文".into()))));
        assert_eq!(t.app.chat.composer.text().trim_end(), "二行\nの文");
        assert_eq!(ASKED.load(std::sync::atomic::Ordering::Relaxed), 0);
        let asked = t.app.image_scope();
        let _ = t.app.update(Msg::ImageOp(ImageMsg::Pasted(asked.clone(), None)));
        assert_eq!(Some(ASKED.load(std::sync::atomic::Ordering::Relaxed)), t.app.chat.pick_id);
        // Another conversation was opened before the clipboard was read.
        let _ = t.app.select("t".into());
        let _ = t.app.update(Msg::ImageOp(ImageMsg::Pasted(asked, Some("前の会話の文".into()))));
        assert_eq!(t.app.chat.composer.text().trim_end(), "");
    }

    #[test]
    fn files_dropped_together_are_read_together() {
        static READ: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
        let mut t = Bench::new();
        t.open();
        t.app.opts.drop_images = Some(|_, paths| READ.lock().unwrap().extend(paths));
        let _ = t.app.update(Msg::ImageOp(ImageMsg::Hovered(true)));
        let _ = t.app.update(Msg::ImageOp(ImageMsg::Dropped("a.png".into())));
        let first = t.app.chat.drops;
        let _ = t.app.update(Msg::ImageOp(ImageMsg::Dropped("b.png".into())));
        let _ = t.app.update(Msg::ImageOp(ImageMsg::DropSettled(first)));
        assert!(READ.lock().unwrap().is_empty() && !t.app.chat.hovered);
        let _ = t.app.update(Msg::ImageOp(ImageMsg::DropSettled(t.app.chat.drops)));
        assert_eq!(*READ.lock().unwrap(), [PathBuf::from("a.png"), PathBuf::from("b.png")]);
        // Left before they settled: they are not the next conversation's.
        let _ = t.app.update(Msg::ImageOp(ImageMsg::Dropped("c.png".into())));
        let last = t.app.chat.drops;
        t.app.leave_conversation();
        t.open();
        let _ = t.app.update(Msg::ImageOp(ImageMsg::DropSettled(last)));
        assert_eq!(READ.lock().unwrap().len(), 2);
    }

    #[test]
    fn the_composer_controls_start_collapsed_and_the_toggle_opens_them() {
        let mut t = Bench::new();
        t.open();
        assert!(!t.app.chat.controls_open, "the controls start collapsed");

        let _ = t.app.update(Msg::ToggleControls);
        assert!(t.app.chat.controls_open);

        // A picker left open would float over the now-empty controls row, so collapsing closes it.
        t.app.chat.picker = super::controls::Picker::Models(controls::ModelPicker::new(vec![]));
        let _ = t.app.update(Msg::ToggleControls);
        assert!(!t.app.chat.controls_open);
        assert!(matches!(t.app.chat.picker, super::controls::Picker::Closed));

        let _ = t.app.update(Msg::ToggleControls);
        assert!(t.app.chat.controls_open);
    }

    #[test]
    fn a_pending_picker_response_does_not_reopen_collapsed_controls() {
        let mut t = Bench::new();
        t.open();
        t.app.opening = false;
        let _ = t.app.update(Msg::ToggleControls);
        assert!(t.app.chat.controls_open);
        let _ = t.app.update(Msg::Control(controls::ControlMsg::Models));
        let (id, _) = t.call("model.options");
        let _ = t.app.update(Msg::ToggleControls);
        assert!(!t.app.chat.controls_open, "the controls collapse before the answer");

        t.answer(id, Reply::Value(json!({
            "model": "anthropic/claude-opus-4-6",
            "providers": [{"name": "Anthropic", "authenticated": true, "models": ["claude-opus-4-6"]}]
        })));
        assert!(!t.app.chat.controls_open);
        assert!(
            matches!(t.app.chat.picker, super::controls::Picker::Closed),
            "a late answer must not reopen the list"
        );
        assert_eq!(
            t.app.chat.live.as_ref().unwrap().model,
            "anthropic/claude-opus-4-6",
            "the active model still applies"
        );
    }

    #[test]
    fn a_prompt_leaves_the_composer_when_it_is_received() {
        let mut t = Bench::new();
        t.open();
        t.type_text("やって\nください");
        let _ = t.app.update(Msg::Submit);
        let (id, params) = t.call("prompt.submit");
        assert_eq!(params["text"], "やって\nください");
        assert_eq!(params["session_id"], "s");
        assert!(params.get("queued").is_none());
        assert_eq!(t.typed(), "やって\nください", "kept until the Gateway says it has it");
        let _ = t.app.update(Msg::Submit);
        assert!(t.drain().is_empty(), "not sent twice");
        t.answer(id, receipt("queued"));
        assert_eq!(t.typed(), "");
        assert_eq!(t.rows(), vec!["やって\nください".to_string()]);
        assert!(t.app.chat.live.as_ref().unwrap().running);
    }

    #[test]
    fn a_prompt_not_known_to_be_received_stays_and_is_not_sent_again() {
        let mut t = Bench::new();
        t.open();
        t.type_text("once");
        let _ = t.app.update(Msg::Submit);
        t.drain();
        let _ = t.app.on_gateway(Event::Disconnected { reason: "r".into(), sign_in: false });
        assert_eq!(t.typed(), "once");
        assert_eq!(t.app.chat.notice.as_deref(), Some(UNCONFIRMED));
        assert!(t.app.chat.sending.is_none());
        let (handle, sent) = Handle::detached();
        t.sent = sent;
        let _ = t.app.on_gateway(Event::Connected { handle, cookies: None });
        let methods: Vec<_> = t.drain().iter().map(|c| c.1).collect();
        assert!(methods.contains(&"session.resume") && !methods.contains(&"prompt.submit"), "{methods:?}");
    }

    #[test]
    fn a_running_turn_takes_steering_queueing_and_stopping() {
        let mut t = Bench::new();
        t.open();
        t.event(1, "message.start", json!({}));
        t.type_text("別の案で");
        let _ = t.app.update(Msg::Submit);
        let (id, params) = t.call("session.steer");
        assert_eq!((params["text"].as_str(), params["execution_generation"].as_i64()), (Some("別の案で"), Some(1)));
        t.answer(id, Reply::Value(json!({"status": "queued"})));
        assert_eq!(t.typed(), "");

        t.type_text("次はこれ");
        let _ = t.app.update(Msg::Queue);
        let (id, params) = t.call("prompt.submit");
        assert_eq!(params["queued"], true);
        t.answer(id, receipt("queued"));
        assert!(t.rows().is_empty(), "a queued prompt is not a row yet");

        let _ = t.app.update(Msg::Stop);
        let (_, params) = t.call("session.interrupt");
        assert_eq!(params["session_id"], "s");
        assert!(t.app.chat.stopping);
        let _ = t.app.update(Msg::Stop);
        assert!(t.drain().is_empty());
    }

    #[test]
    fn a_streamed_reply_gives_way_to_the_stored_rows() {
        let mut t = Bench::new();
        t.open();
        t.event(1, "message.start", json!({}));
        t.event(2, "message.delta", json!({"text": "**途中"}));
        assert_eq!(t.app.chat.live.as_ref().unwrap().stream, "**途中");
        assert!(t.app.has_tail());
        t.drain();
        t.event(3, "message.complete", json!({"status": "complete"}));
        let (id, _) = t.call("session.transcript");
        assert!(t.app.has_tail(), "shown until the rows are read");
        let rows = vec![Entry { key: 7, role: Role::Assistant, text: "**途中**".into(), work: None, at: 0.0 }];
        let page = Page { session_id: "s".into(), rows: 1, entries: rows, trailing: Work::default(), next_cursor: None, reset: false, frame_bytes: 0, markdown: Vec::new() };
        t.answer(id, Reply::Transcript(Box::new(page)));
        assert_eq!(t.rows(), vec!["**途中**".to_string()]);
        assert!(!t.app.has_tail());
    }

    #[test]
    fn the_running_turn_shows_its_work_until_the_rows_hold_it() {
        let mut t = Bench::new();
        t.open();
        t.event(1, "message.start", json!({}));
        t.event(2, "reasoning.delta", json!({"text": "考える"}));
        t.event(3, "tool.start", json!({"tool_id": "c", "name": "terminal", "context": "ls"}));
        assert!(t.app.has_tail());
        assert_eq!(t.app.chat.live.as_ref().unwrap().work.calls.len(), 1);
        t.drain();
        t.event(4, "message.complete", json!({"status": "complete"}));
        let (id, _) = t.call("session.transcript");
        let work = t.app.chat.live.as_ref().unwrap().work.clone();
        let rows = vec![Entry { key: 2, role: Role::Assistant, text: "done".into(), work: Some(work), at: 0.0 }];
        let page = Page { session_id: "s".into(), rows: 1, entries: rows, trailing: Work::default(), next_cursor: None, reset: false, frame_bytes: 0, markdown: Vec::new() };
        t.answer(id, Reply::Transcript(Box::new(page)));
        assert!(!t.app.has_tail());
    }

    #[test]
    fn a_turn_stopped_during_a_tool_shows_its_work_once() {
        let mut t = Bench::new();
        t.open();
        t.event(1, "message.start", json!({}));
        t.event(2, "tool.start", json!({"tool_id": "c", "name": "terminal", "context": "ls"}));
        t.drain();
        t.event(3, "message.complete", json!({"status": "interrupted"}));
        let (id, _) = t.call("session.transcript");
        assert!(t.app.has_tail(), "shown until the rows are read");
        let work = t.app.chat.live.as_ref().unwrap().work.clone();
        let page = Page { session_id: "s".into(), rows: 1, entries: Vec::new(), trailing: work, next_cursor: None, reset: false, frame_bytes: 0, markdown: Vec::new() };
        t.answer(id, Reply::Transcript(Box::new(page)));
        assert!(!t.app.has_tail() && t.app.thread.as_ref().unwrap().entries.last().is_some_and(|e| e.work.is_some()));
    }

    #[test]
    fn a_receipt_of_a_turn_already_over_starts_and_queues_nothing() {
        let mut t = Bench::new();
        t.open();
        for queued in [false, true] {
            t.type_text("x");
            let _ = t.app.update(if queued { Msg::Queue } else { Msg::Submit });
            let (id, _) = t.call("prompt.submit");
            t.answer(id, receipt("terminal"));
            assert!(!t.app.chat.live.as_ref().unwrap().running && t.app.chat.notice.is_none());
            t.call("session.transcript");
        }
    }

    #[test]
    fn an_unanswered_prompt_is_still_unconfirmed_on_return() {
        let mut t = Bench::new();
        t.open();
        t.type_text("once");
        let _ = t.app.update(Msg::Submit);
        let (id, _) = t.call("prompt.submit");
        let _ = t.app.select("t".into());
        t.answer(id, Reply::Failed(UNANSWERED.into()));
        assert_eq!(t.app.chat.notice, None, "not about the conversation in front");
        let _ = t.app.select("s".into());
        assert_eq!((t.app.chat.notice.as_deref(), t.typed().as_str()), (Some(UNCONFIRMED), "once"));
    }

    #[test]
    fn a_receipt_for_a_turn_that_ended_while_away_does_not_start_it_again() {
        let mut t = Bench::new();
        t.open();
        t.type_text("x");
        let _ = t.app.update(Msg::Submit);
        let (id, _) = t.call("prompt.submit");
        t.event(1, "message.start", json!({}));
        let _ = t.app.select("t".into());
        t.event(2, "message.complete", json!({"status": "complete"}));
        t.drain();
        let _ = t.app.select("s".into());
        let (attach, _) = t.call("session.resume");
        t.answer(attach, Reply::Value(snapshot("s", "again")));
        t.drain();
        let rows = t.rows();
        t.answer(id, receipt("started"));
        assert!(!t.app.chat.live.as_ref().unwrap().running);
        assert_eq!(t.rows(), rows, "no row of its own beside the stored ones");
        t.call("session.transcript");
    }

    #[test]
    fn a_message_is_edited_asked_again_or_branched_from() {
        let mut t = Bench::new();
        t.open();
        let user = Entry { key: 1, role: Role::User, text: "q".into(), work: None, at: 0.0 };
        let reply = Entry { key: 2, role: Role::Assistant, text: "a".into(), work: None, at: 0.0 };
        t.app.thread.as_mut().unwrap().entries = vec![user, reply];
        t.type_text("下書き");
        let _ = t.app.update(Msg::Message(MessageOp::Edit, 1));
        assert_eq!(t.typed(), "下書き\nq");
        t.drain();
        let _ = t.app.update(Msg::Message(MessageOp::Regenerate, 2));
        let (id, params) = t.call("prompt.submit");
        assert_eq!(params["text"], "q");
        assert_eq!(t.typed(), "下書き\nq", "what is typed stays");
        t.answer(id, receipt("terminal"));
        t.drain();
        // A draft that says just what is asked again stays.
        t.type_text("q");
        let _ = t.app.update(Msg::Message(MessageOp::Regenerate, 2));
        let (id, _) = t.call("prompt.submit");
        t.answer(id, receipt("started"));
        assert_eq!(t.typed(), "q");
        t.drain();
        let _ = t.app.update(Msg::Message(MessageOp::Branch, 2));
        let (id, params) = t.call("session.mutate");
        assert_eq!((params["operation"].as_str(), params["payload"]["through_message_id"].as_i64()), (Some("branch"), Some(2)));
        let _ = t.app.update(Msg::Message(MessageOp::Branch, 2));
        assert!(t.drain().is_empty(), "one branch at a time");
        t.answer(id, Reply::Value(json!({"branched_session_id": "b"})));
        assert_eq!(t.app.selected.as_deref(), Some("b"));
    }

    #[test]
    fn a_stop_answered_late_leaves_the_next_turn_alone() {
        let mut t = Bench::new();
        t.open();
        t.event(1, "message.start", json!({}));
        t.drain();
        let _ = t.app.update(Msg::Stop);
        let (stop, _) = t.call("session.interrupt");
        t.event(2, "message.complete", json!({"status": "interrupted"}));
        t.event(3, "message.start", json!({}));
        t.answer(stop, Reply::Value(json!({"execution_state": "idle"})));
        assert!(t.app.chat.live.as_ref().unwrap().running);
    }

    #[test]
    fn a_subscription_of_a_lost_connection_is_not_kept() {
        let mut t = Bench::new();
        t.open();
        t.event(1, "message.start", json!({}));
        let _ = t.app.on_gateway(Event::Disconnected { reason: "r".into(), sign_in: false });
        let _ = t.app.select("t".into());
        let (handle, sent) = Handle::detached();
        let _ = t.app.on_gateway(Event::Connected { handle, cookies: None });
        t.sent = sent;
        t.drain();
        let _ = t.app.select("s".into());
        t.call("session.resume");
    }

    #[test]
    fn an_unsent_new_conversation_stays_listed_while_another_is_open() {
        let mut t = Bench::new();
        let _ = t.app.update(Msg::NewChat);
        let (created, _) = t.call("session.create");
        t.answer(created, Reply::Value(snapshot("new", "sub")));
        t.type_text("下書き");
        let _ = t.app.select("t".into());
        t.app.show_list(Vec::new(), Vec::new(), None);
        assert!(t.app.sessions.iter().any(|s| s.id == "new"));
    }

    #[test]
    fn a_command_is_run_and_never_sent_as_a_prompt() {
        let mut t = Bench::new();
        t.open();
        t.type_text("/usage");
        let _ = t.app.update(Msg::Submit);
        let (id, _) = t.call("session.stats");
        assert_eq!(t.typed(), "");
        t.answer(id, Reply::Value(json!({"input_tokens": 1})));
        assert!(t.app.close_panel(), "the usage is shown");

        // Refused by one way of running it, then an alias of the other, then its output.
        t.type_text("/h");
        let _ = t.app.update(Msg::Submit);
        let (id, _) = t.call("slash.exec");
        t.answer(id, Reply::Failed("unsupported_command".into()));
        let (id, params) = t.call("command.dispatch");
        assert_eq!(params["name"], "h");
        t.answer(id, Reply::Value(json!({"type": "alias", "target": "help"})));
        let (id, params) = t.call("slash.exec");
        assert_eq!(params["command"], "/help");
        t.answer(id, Reply::Value(json!({"type": "exec", "output": "commands"})));
        assert!(t.app.close_panel());

        // A command that asks for a prompt sends it.
        t.drain();
        t.type_text("/skill");
        let _ = t.app.update(Msg::Submit);
        let (id, _) = t.call("slash.exec");
        t.answer(id, Reply::Value(json!({"type": "send", "message": "do it"})));
        let (_, params) = t.call("prompt.submit");
        assert_eq!((params["text"].as_str(), params["queued"].as_bool()), (Some("do it"), Some(true)));
    }

    #[test]
    fn a_command_goes_on_for_its_conversation_after_another_is_chosen() {
        let mut t = Bench::new();
        t.open();
        t.type_text("/skill");
        let _ = t.app.update(Msg::Submit);
        let (id, _) = t.call("slash.exec");
        let _ = t.app.select("t".into());
        t.drain();
        t.answer(id, Reply::Value(json!({"type": "send", "message": "do it", "output": "started"})));
        let (_, params) = t.call("prompt.submit");
        assert_eq!((params["session_id"].as_str(), params["text"].as_str()), (Some("s"), Some("do it")));
        assert!(!t.app.close_panel(), "nothing of it over the other conversation");
        assert_eq!(t.app.chat.notice, None);
    }

    #[test]
    fn a_commands_prompt_is_kept_while_another_is_on_its_way() {
        let mut t = Bench::new();
        t.open();
        t.type_text("/skill");
        let _ = t.app.update(Msg::Submit);
        let (command, _) = t.call("slash.exec");
        t.type_text("普通の依頼");
        let _ = t.app.update(Msg::Submit);
        t.call("prompt.submit");
        t.answer(command, Reply::Value(json!({"type": "send", "message": "do it"})));
        assert_eq!(t.call("prompt.submit").1["text"], "do it");
    }

    #[test]
    fn completions_go_on_after_a_late_reply_for_another_conversation() {
        let mut t = Bench::new();
        t.open();
        t.type_text("/u");
        t.app.complete();
        let (first, _) = t.call("complete.slash");
        let _ = t.app.select("t".into());
        let (attach, _) = t.call("session.resume");
        t.answer(attach, Reply::Value(snapshot("t", "sub2")));
        t.type_text("/c");
        t.app.complete();
        assert!(t.drain().iter().all(|c| c.1 != "complete.slash"), "one question at a time");
        t.answer(first, Reply::Value(json!({"items": []})));
        assert_eq!(t.call("complete.slash").1["session_id"], "t");
    }

    #[test]
    fn a_completion_waits_for_the_composed_word_to_be_entered() {
        let mut t = Bench::new();
        t.open();
        t.type_text("@");
        t.app.chat.composer.perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        let _ = t.app.update(Msg::Composing("src".into()));
        let (id, _) = t.call("complete.path");
        t.answer(id, Reply::Value(json!({"items": [{"text": "@src/"}]})));
        let choose = t.app.offered(0).unwrap();
        let _ = t.app.update(Msg::Command(choose));
        assert_eq!(t.typed(), "@", "not put into text that lacks what is composed");
    }

    #[test]
    fn shared_text_follows_the_draft_of_the_conversation_chosen_next() {
        let mut t = Bench::new();
        t.open();
        t.type_text("下書き");
        t.app.width = 400.0;
        let _ = t.app.update(Msg::Shared("https://example.com".into()));
        assert_eq!((t.app.pane, t.typed().as_str()), (Pane::List, "下書き"), "waits to be placed");
        let _ = t.app.update(Msg::Select("s".into()));
        assert_eq!((t.typed().as_str(), t.app.shared.as_deref()), ("下書き\nhttps://example.com", None));
        // Dropped, it goes nowhere; a new conversation takes it like any other.
        let _ = t.app.update(Msg::Shared("x".into()));
        let _ = t.app.update(Msg::DropShared);
        let _ = t.app.update(Msg::Shared("共有".into()));
        let _ = t.app.update(Msg::NewChat);
        let (id, _) = t.call("session.create");
        t.answer(id, Reply::Value(snapshot("n", "sub2")));
        assert_eq!(t.typed(), "共有");
    }

    #[test]
    fn a_held_composer_offers_to_paste_at_the_cursor() {
        let mut t = Bench::new();
        t.open();
        t.app.opts.paste = Some(|| Some("貼る".into()));
        t.type_text("前後");
        t.app.chat.composer.perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        t.app.chat.composer.perform(text_editor::Action::Move(text_editor::Motion::Left));
        let _ = t.app.update(Msg::Clip(ClipMsg::Offer));
        assert!(t.app.clip_view().is_some());
        let _ = t.app.update(Msg::Clip(ClipMsg::Paste));
        assert_eq!(t.typed(), "前貼る後");
        assert!(t.app.clip_view().is_none(), "offered once");
    }

    #[test]
    fn a_message_is_selected_from_without_being_changed() {
        let mut t = Bench::new();
        t.open();
        let row = Entry { key: 1, role: Role::Assistant, text: "返信".into(), work: None, at: 0.0 };
        t.app.thread.as_mut().unwrap().entries = vec![row];
        let _ = t.app.update(Msg::Message(MessageOp::Select, 1));
        let edit = text_editor::Action::Edit(text_editor::Edit::Insert('x'));
        let _ = t.app.update(Msg::Clip(ClipMsg::Selection(edit)));
        assert!(t.app.close_selection(), "a panel where the platform has no screen for it");
    }

    #[test]
    fn a_path_is_a_prompt_and_a_command_waits_for_the_turn_to_end() {
        let mut t = Bench::new();
        t.open();
        t.type_text("/etc/hosts");
        let _ = t.app.update(Msg::Submit);
        let (_, params) = t.call("prompt.submit");
        assert_eq!(params["text"], "/etc/hosts");
        let mut t = Bench::new();
        t.open();
        t.event(1, "message.start", json!({}));
        t.drain();
        t.type_text("/compact");
        let _ = t.app.update(Msg::Submit);
        assert!(t.drain().is_empty(), "neither run nor steered with");
        assert_eq!(t.typed(), "/compact");
    }

    #[test]
    fn a_reference_is_completed_where_the_cursor_is() {
        let mut t = Bench::new();
        t.open();
        t.type_text("見て @sr");
        t.app.chat.composer.perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        t.app.complete();
        let (id, params) = t.call("complete.path");
        assert_eq!(params["word"], "@sr");
        t.answer(id, Reply::Value(json!({"items": [{"text": "@src/"}]})));
        t.drain();
        // The touch on the button enters what was composed and asks anew before the finger lifts.
        let choose = t.app.offered(0).unwrap();
        let _ = t.app.update(Msg::Composing(String::new()));
        let _ = t.app.update(Msg::Command(choose));
        assert_eq!(t.typed(), "見て @src/");
        // A folder goes on being completed.
        let (_, params) = t.call("complete.path");
        assert_eq!(params["word"], "@src/");
    }

    #[test]
    fn completing_a_reference_keeps_the_blank_lines_after_it() {
        let mut t = Bench::new();
        t.open();
        t.app.chat.composer = text_editor::Content::with_text("@sr\n\n");
        t.app.chat.composer.move_to(text_editor::Cursor { position: text_editor::Position { line: 0, column: 3 }, selection: None });
        t.app.complete();
        let (id, _) = t.call("complete.path");
        t.answer(id, Reply::Value(json!({"items": [{"text": "@src/"}]})));
        t.drain();
        let choose = t.app.offered(0).unwrap();
        let _ = t.app.update(Msg::Command(choose));
        assert_eq!(t.app.chat.composer.text(), "@src/\n\n");
    }

    #[test]
    fn a_command_cut_off_says_it_is_unconfirmed() {
        let mut t = Bench::new();
        t.open();
        t.type_text("/review");
        let _ = t.app.update(Msg::Submit);
        t.call("slash.exec");
        let _ = t.app.on_gateway(Event::Disconnected { reason: "reset".into(), sign_in: false });
        assert_eq!(t.app.chat.notice.as_deref(), Some("結果を確認できませんでした。会話を確かめてください"));
    }

    #[test]
    fn a_commands_prompt_leaves_the_composers_send_waiting() {
        let mut t = Bench::new();
        t.open();
        t.type_text("/review");
        let _ = t.app.update(Msg::Submit);
        let (command, _) = t.call("slash.exec");
        t.type_text("ふつうの文");
        let _ = t.app.update(Msg::Submit);
        let (ordinary, _) = t.call("prompt.submit");
        t.answer(command, Reply::Value(json!({"type": "send", "message": "do it"})));
        let (generated, _) = t.call("prompt.submit");
        // The command's prompt is accepted first: the composer's is still on its way.
        t.answer(generated, Reply::Value(json!({"admission_id": "a2", "status": "queued"})));
        assert!(t.app.chat.sending.is_some());
        t.answer(ordinary, Reply::Value(json!({"admission_id": "a1", "status": "started"})));
        assert!(t.app.chat.sending.is_none());
    }

    #[test]
    fn an_earlier_turns_page_leaves_the_next_streamed_reply() {
        let mut t = Bench::new();
        t.open();
        t.event(1, "message.start", json!({}));
        t.event(2, "message.delta", json!({"text": "一"}));
        t.drain();
        t.event(3, "message.complete", json!({"status": "complete"}));
        let (first, _) = t.call("session.transcript");
        t.event(4, "message.start", json!({}));
        t.event(5, "message.delta", json!({"text": "二"}));
        t.event(6, "message.complete", json!({"status": "complete"}));
        let entries = vec![Entry { key: 2, role: Role::Assistant, text: "一".into(), work: None, at: 0.0 }];
        let page = Page { session_id: "s".into(), rows: 1, entries, trailing: Work::default(), next_cursor: None, reset: false, frame_bytes: 0, markdown: Vec::new() };
        t.answer(first, Reply::Transcript(Box::new(page)));
        assert!(t.app.has_tail(), "the second reply is not in it");
    }

    #[test]
    fn a_finished_reply_carried_over_a_new_subscription_still_gives_way_to_its_row() {
        let mut t = Bench::new();
        t.open();
        t.event(1, "message.start", json!({}));
        t.event(2, "message.delta", json!({"text": "返信"}));
        t.app.chat.live.as_mut().unwrap().queued.push(hermes_core::live::Queued { admission_id: "q".into(), text: "次".into() });
        t.event(3, "message.complete", json!({"status": "complete"}));
        t.drain();
        t.app.attach("s");
        let (attach, _) = t.call("session.resume");
        let mut again = snapshot("s", "again");
        again["running"] = json!(true);
        t.answer(attach, Reply::Value(again));
        let (read, _) = t.call("session.transcript");
        let entries = vec![Entry { key: 2, role: Role::Assistant, text: "返信".into(), work: None, at: 0.0 }];
        let page = Page { session_id: "s".into(), rows: 1, entries, trailing: Work::default(), next_cursor: None, reset: false, frame_bytes: 0, markdown: Vec::new() };
        t.answer(read, Reply::Transcript(Box::new(page)));
        assert_eq!(t.app.chat.live.as_ref().unwrap().stream, "");
    }

    #[test]
    fn a_page_asked_for_before_one_already_shown_is_dropped() {
        let mut t = Bench::new();
        t.open();
        t.drain();
        let _ = t.app.read_latest("s", Fetch::Refresh);
        let (older, _) = t.call("session.transcript");
        let _ = t.app.read_latest("s", Fetch::Refresh);
        let (newer, _) = t.call("session.transcript");
        let page = |text: &str| {
            let entries = vec![Entry { key: 5, role: Role::Assistant, text: text.into(), work: None, at: 0.0 }];
            Reply::Transcript(Box::new(Page { session_id: "s".into(), rows: 1, entries, trailing: Work::default(), next_cursor: None, reset: false, frame_bytes: 0, markdown: Vec::new() }))
        };
        t.answer(newer, page("新しい"));
        t.answer(older, page("古い"));
        assert_eq!(t.rows(), ["新しい"]);
    }

    #[test]
    fn a_finished_call_the_rows_hold_is_not_shown_again_below_them() {
        let mut t = Bench::new();
        t.open();
        t.event(1, "message.start", json!({}));
        t.event(2, "tool.start", json!({"tool_id": "c", "name": "terminal", "context": "ls"}));
        t.event(3, "tool.complete", json!({"tool_id": "c", "name": "terminal", "summary": "a"}));
        t.event(4, "tool.start", json!({"tool_id": "d", "name": "terminal", "context": "pwd"}));
        t.drain();
        let work = t.app.chat.live.as_ref().unwrap().work.clone();
        let _ = t.app.read_latest("s", Fetch::Refresh);
        let (id, _) = t.call("session.transcript");
        let page = Page { session_id: "s".into(), rows: 1, entries: Vec::new(), trailing: work, next_cursor: None, reset: false, frame_bytes: 0, markdown: Vec::new() };
        t.answer(id, Reply::Transcript(Box::new(page)));
        let left: Vec<_> = t.app.chat.live.as_ref().unwrap().work.calls.iter().map(|c| c.id.clone()).collect();
        assert_eq!(left, ["d"], "the one still running stays below");
    }

    #[test]
    fn a_receipt_after_the_turns_end_does_not_start_it_again() {
        let mut t = Bench::new();
        t.open();
        t.type_text("x");
        let _ = t.app.update(Msg::Submit);
        let (id, _) = t.call("prompt.submit");
        t.event(1, "message.start", json!({}));
        t.event(2, "message.complete", json!({"status": "complete"}));
        let rows = t.rows();
        t.answer(id, receipt("started"));
        assert!(!t.app.chat.live.as_ref().unwrap().running);
        assert_eq!(t.rows(), rows, "the stored rows have it already");
    }

    #[test]
    fn a_prompt_given_no_answer_is_unconfirmed_not_refused() {
        let mut t = Bench::new();
        t.open();
        t.type_text("once");
        let _ = t.app.update(Msg::Submit);
        let (id, _) = t.call("prompt.submit");
        t.answer(id, Reply::Failed(UNANSWERED.into()));
        assert_eq!((t.app.chat.notice.as_deref(), t.typed().as_str()), (Some(UNCONFIRMED), "once"));
        t.call("session.resume");
    }

    #[test]
    fn a_page_asked_for_before_the_end_leaves_the_streamed_reply() {
        let mut t = Bench::new();
        t.open();
        t.event(1, "message.start", json!({}));
        t.event(2, "message.delta", json!({"text": "返信"}));
        t.drain();
        let _ = t.app.read_latest("s", Fetch::Refresh);
        let (early, _) = t.call("session.transcript");
        t.event(3, "message.complete", json!({"status": "complete"}));
        let (late, _) = t.call("session.transcript");
        let page = |entries: Vec<Entry>| {
            Reply::Transcript(Box::new(Page { session_id: "s".into(), rows: entries.len(), entries, trailing: Work::default(), next_cursor: None, reset: false, frame_bytes: 0, markdown: Vec::new() }))
        };
        let user = Entry { key: 1, role: Role::User, text: "q".into(), work: None, at: 0.0 };
        t.answer(early, page(vec![user.clone()]));
        assert!(t.app.has_tail(), "read before the end");
        t.answer(late, page(vec![user.clone()]));
        assert!(t.app.has_tail(), "the reply is not in it yet");
        let _ = t.app.read_latest("s", Fetch::Refresh);
        let (next, _) = t.call("session.transcript");
        t.answer(next, page(vec![user, Entry { key: 2, role: Role::Assistant, text: "返信".into(), work: None, at: 0.0 }]));
        assert!(!t.app.has_tail());
    }

    #[test]
    fn a_code_block_is_copied_and_the_newest_message_is_one_tap_away() {
        let mut t = Bench::new();
        t.open();
        assert!(t.app.update(Msg::CopyText("fn main() {}".into())).units() > 0, "the desktop's own clipboard");
        t.app.window.from_bottom = 900.0;
        let _ = t.app.update(Msg::JumpToLatest);
        assert_eq!(t.app.window.from_bottom, 0.0);
    }

    #[test]
    fn steering_one_conversation_does_not_unlock_another() {
        let mut t = Bench::new();
        t.open();
        t.event(1, "message.start", json!({}));
        t.type_text("a");
        let _ = t.app.update(Msg::Submit);
        let (first, _) = t.call("session.steer");
        let _ = t.app.select("t".into());
        let (attach, _) = t.call("session.resume");
        let mut other = snapshot("t", "sub2");
        other["running"] = json!(true);
        t.answer(attach, Reply::Value(other));
        t.type_text("b");
        let _ = t.app.update(Msg::Submit);
        t.call("session.steer");
        t.answer(first, Reply::Value(json!({"status": "queued"})));
        t.drain();
        let _ = t.app.update(Msg::Submit);
        assert!(t.drain().is_empty(), "t's own steering is still on its way");
    }

    #[test]
    fn choosing_a_conversation_again_retries_a_subscription_that_failed() {
        let mut t = Bench::new();
        let _ = t.app.select("s".into());
        let (attach, _) = t.call("session.resume");
        t.app.thread.as_mut().unwrap().loaded = true;
        let _ = t.app.select("s".into());
        assert!(t.drain().iter().all(|c| c.1 != "session.resume"), "not while one is on its way");
        t.answer(attach, Reply::Failed(UNANSWERED.into()));
        t.type_text("下書き");
        let _ = t.app.select("s".into());
        t.call("session.resume");
        assert_eq!(t.typed(), "下書き");
    }

    #[test]
    fn drafts_stay_with_their_conversation_and_old_subscriptions_end() {
        let mut t = Bench::new();
        t.open();
        t.type_text("下書き");
        let _ = t.app.select("t".into());
        let calls = t.drain();
        assert!(calls.iter().any(|c| c.1 == "session.detach" && c.2["subscription_id"] == "sub"), "{calls:?}");
        assert_eq!(t.typed(), "");
        let resume = calls.iter().find(|c| c.1 == "session.resume").unwrap().0;
        let _ = t.app.select("s".into());
        assert_eq!(t.typed(), "下書き");
        // The attach of the conversation left since is dropped at once.
        t.drain();
        t.answer(resume, Reply::Value(snapshot("t", "late")));
        let (_, params) = t.call("session.detach");
        assert_eq!(params["subscription_id"], "late");
        assert!(t.app.chat.live.is_none());
    }

    #[test]
    fn the_editor_keeps_its_place_whatever_is_around_it() {
        let mut t = Bench::new();
        t.open();
        // Moved, it would be a new widget without its focus, and the keyboard would go.
        let places = |t: &Bench| t.app.composer_view().as_widget().children().len();
        assert_eq!(places(&t), 4);
        t.app.chat.notice = Some("次のターンに予約しました".into());
        assert_eq!(places(&t), 4);
        t.event(1, "message.start", json!({}));
        t.type_text("x");
        assert_eq!(places(&t), 4);
    }

    #[test]
    fn a_running_conversation_left_keeps_its_reply() {
        let mut t = Bench::new();
        t.open();
        t.event(1, "message.start", json!({}));
        t.event(2, "message.delta", json!({"text": "前半"}));
        let _ = t.app.select("t".into());
        assert!(t.drain().iter().all(|c| c.1 != "session.detach"), "still subscribed");
        t.event(3, "message.delta", json!({"text": "後半"}));
        let _ = t.app.select("s".into());
        assert_eq!(t.app.chat.live.as_ref().unwrap().stream, "前半後半");
        assert!(t.drain().iter().all(|c| c.1 != "session.resume" || c.2["session_id"] != "s"), "not attached again");
        // Left again, its turn ends: the subscription goes.
        let _ = t.app.select("t".into());
        t.drain();
        t.event(4, "message.complete", json!({"status": "complete"}));
        let (_, params) = t.call("session.detach");
        assert_eq!(params["session_id"], "s");
    }

    fn approval() -> serde_json::Value {
        json!({"kind": "approval", "prompt_id": "p1", "execution_generation": 1, "command": "rm -rf x",
               "description": "recursive delete", "choices": ["once", "deny", "always"]})
    }

    fn clarify(id: &str, multi: bool) -> serde_json::Value {
        json!({"kind": "clarify", "prompt_id": id, "execution_generation": 1, "question": "どれ？",
               "choices": ["開発", "本番, 予備"], "multi_select": multi})
    }

    #[test]
    fn an_approval_is_answered_once_and_messages_wait() {
        let mut t = Bench::new();
        t.open();
        t.event(1, "approval.request", approval());
        t.type_text("別の依頼");
        let _ = t.app.update(Msg::Submit);
        assert!(t.drain().is_empty(), "nothing is sent while the turn waits");
        let _ = t.app.update(Msg::Respond { prompt: "gone".into(), value: "once".into() });
        assert!(t.drain().is_empty(), "a card from before answers nothing");
        let _ = t.app.update(Msg::Respond { prompt: "p1".into(), value: "once".into() });
        let (id, params) = t.call("approval.respond");
        assert_eq!(params, json!({"session_id": "s", "execution_generation": 1, "prompt_id": "p1", "choice": "once"}));
        let _ = t.app.update(Msg::Respond { prompt: "p1".into(), value: "deny".into() });
        assert!(t.drain().is_empty(), "one answer at a time");
        t.answer(id, Reply::Value(json!({"status": "resolved", "prompt_id": "p1"})));
        assert!(!t.app.chat.live.as_ref().unwrap().waiting());
        assert_eq!(t.typed(), "別の依頼");
    }

    #[test]
    fn a_question_borrows_the_composer_and_gives_it_back() {
        let mut t = Bench::new();
        t.open();
        t.type_text("書きかけ");
        t.event(1, "clarify.request", clarify("q1", false));
        assert_eq!(t.typed(), "", "the composer answers now");
        t.type_text(" どちらでも ");
        let _ = t.app.update(Msg::Submit);
        let (id, params) = t.call("clarify.respond");
        assert_eq!(params["answer"], "どちらでも");
        t.answer(id, Reply::Value(json!({"status": "resolved", "prompt_id": "q1"})));
        assert_eq!(t.typed(), "書きかけ");

        // Answered elsewhere: the message comes back too.
        t.event(2, "clarify.request", clarify("q2", false));
        t.event(3, "clarify.settled", json!({"prompt_id": "q2"}));
        assert_eq!(t.typed(), "書きかけ");

        // Left while answering: the draft kept is the message, not the half answer.
        t.event(4, "clarify.request", clarify("q3", false));
        t.type_text("回答の途中");
        let _ = t.app.select("t".into());
        let _ = t.app.select("s".into());
        assert_eq!(t.app.chat.drafts.get("s").map(String::as_str), Some("書きかけ"));
    }

    #[test]
    fn an_answer_acknowledged_after_its_question_settled_leaves_the_draft() {
        let mut t = Bench::new();
        t.open();
        t.type_text("yes");
        t.event(1, "clarify.request", clarify("q1", false));
        t.type_text("yes");
        let _ = t.app.update(Msg::Submit);
        let (id, _) = t.call("clarify.respond");
        t.event(2, "clarify.settled", json!({"prompt_id": "q1"}));
        t.answer(id, Reply::Value(json!({"status": "resolved", "prompt_id": "q1"})));
        assert_eq!(t.typed(), "yes", "the message typed before the question");
    }

    #[test]
    fn a_message_accepted_while_put_aside_does_not_come_back() {
        let mut t = Bench::new();
        t.open();
        t.type_text("go");
        let _ = t.app.update(Msg::Submit);
        let (id, _) = t.call("prompt.submit");
        t.event(1, "clarify.request", clarify("q1", false));
        t.answer(id, receipt("started"));
        t.event(2, "clarify.settled", json!({"prompt_id": "q1"}));
        assert_eq!(t.typed(), "");
    }

    #[test]
    fn several_choices_go_as_a_list_in_the_order_offered() {
        let mut t = Bench::new();
        t.open();
        t.event(1, "clarify.request", clarify("q1", true));
        let _ = t.app.update(Msg::SendPicked);
        assert!(t.drain().is_empty());
        for choice in ["本番, 予備", "開発", "本番, 予備", "本番, 予備"] {
            let _ = t.app.update(Msg::Pick("q1".into(), choice.into()));
        }
        let _ = t.app.update(Msg::SendPicked);
        let (_, params) = t.call("clarify.respond");
        assert_eq!(params["answer"], r#"["開発","本番, 予備"]"#);
    }

    #[test]
    fn a_turn_the_reader_stopped_and_left_is_no_news_when_it_ends() {
        static TOLD: Mutex<Vec<String>> = Mutex::new(Vec::new());
        for (stop, fails, told) in [(true, false, 0), (true, true, 1), (false, false, 2)] {
            let mut t = Bench::new();
            t.app.opts.announce = Some(|_, _, session| TOLD.lock().unwrap().push(session));
            t.open();
            t.event(1, "message.start", json!({}));
            t.drain();
            let status = |status: &str| Reply::Value(json!({"sessions": [{"id": "s", "status": status}]}));
            t.app.sessions = vec![SessionRow { id: "s".into(), messages: 2, ..SessionRow::default() }];
            t.app.on_activities(status("working"));
            if stop {
                let _ = t.app.update(Msg::Stop);
            }
            let _ = t.app.select("t".into());
            if fails {
                let (id, _) = t.call("session.interrupt");
                t.answer(id, Reply::Failed("x".into()));
            }
            t.event(2, "message.complete", json!({"text": "済み"}));
            assert!(t.app.chat.parked("s").is_none() && t.app.sessions.iter().any(|s| s.id == "s"));
            // Nor is it when the activities are read next.
            t.app.on_activities(status("idle"));
            assert_eq!(TOLD.lock().unwrap().len(), told, "stop {stop} fails {fails}");
        }
    }

    #[test]
    fn a_notification_opens_its_conversation_in_the_profile_it_came_from() {
        static TOLD: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let mut t = Bench::new();
        t.app.opts.announce = Some(|_, _, origin| TOLD.lock().unwrap().push(origin));
        let _ = t.app.switch_profile(Some("work".into()));
        t.open();
        t.event(1, "message.start", json!({}));
        let _ = t.app.select("t".into());
        t.event(2, "message.complete", json!({"text": "済み"}));
        let origin = TOLD.lock().unwrap().pop().expect("told");
        let _ = t.app.switch_profile(None);
        t.drain();
        let _ = t.app.update(Msg::Announced(origin.clone()));
        assert_eq!((t.app.profiles.chosen.as_deref(), t.app.selected.as_deref()), (Some("work"), Some("s")));
        assert_eq!(t.call("session.transcript").1["profile"], "work");
        // Signed in as someone else since: it is not theirs.
        let _ = t.app.switch_profile(None);
        t.app.context = Some("someone else".into());
        let _ = t.app.update(Msg::Announced(origin));
        assert_eq!((t.app.profiles.chosen.as_deref(), t.app.selected.as_deref()), (None, None));
    }

    #[test]
    fn a_stop_is_still_on_its_way_on_return() {
        let mut t = Bench::new();
        t.open();
        t.event(1, "message.start", json!({}));
        let _ = t.app.update(Msg::Stop);
        let _ = t.app.select("t".into());
        assert!(!t.app.chat.stopping);
        let _ = t.app.select("s".into());
        assert!(t.app.chat.stopping);
    }

    #[test]
    fn a_parked_conversation_keeps_where_its_turn_began() {
        let mut t = Bench::new();
        t.open();
        t.app.chat.stream_after = 7;
        t.event(1, "message.start", json!({}));
        t.app.chat.stream_after = 7;
        let _ = t.app.select("t".into());
        t.app.chat.stream_after = 0;
        let _ = t.app.select("s".into());
        assert_eq!(t.app.chat.stream_after, 7);
    }

    #[test]
    fn a_new_conversation_opens_attached() {
        let mut t = Bench::new();
        let _ = t.app.update(Msg::NewChat);
        let (id, params) = t.call("session.create");
        assert_eq!(params["source"], "gui");
        t.answer(id, Reply::Value(snapshot("s", "sub")));
        assert_eq!(t.app.selected.as_deref(), Some("s"));
        assert_eq!(t.app.sessions.first().map(|r| r.id.as_str()), Some("s"));
        assert!(t.app.chat.live.is_some() && !t.app.opening);
        t.type_text("はじめまして");
        let _ = t.app.update(Msg::Submit);
        assert_eq!(t.call("prompt.submit").1["session_id"], "s");
    }

    fn picture() -> hermes_core::images::Encoded {
        let png: &[u8] = &[
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0, 144, 119, 83, 222, 0, 0, 0, 12, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 0, 0, 3, 1, 1, 0, 201, 254, 146, 239, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
        ];
        hermes_core::images::encode_for_upload(png).expect("png")
    }

    #[test]
    fn an_attached_picture_is_sent_with_the_message_and_can_be_removed() {
        let mut t = Bench::new();
        t.open();
        let encoded = picture();
        let thumb = encoded.thumb.clone();
        t.app.chat.encoding = Some(1);
        let _ = t.app.update(Msg::ImageOp(images::ImageMsg::Encoded { id: 1, session: "s".into(), name: "写真.png".into(), result: Ok(encoded) }));
        let (id, params) = t.call("image.attach_bytes");
        assert_eq!(params["session_id"], "s");
        assert_eq!(params["filename"], "写真.png");
        assert!(params["content_base64"].as_str().unwrap().len() > 16);
        t.answer(id, Reply::Value(json!({"attached": true, "path": "/tmp/写真.png", "name": "写真.png"})));
        assert_eq!(t.app.chat.attachments.len(), 1);
        assert_eq!(t.app.chat.attachments[0].path, "/tmp/写真.png");
        assert_eq!(t.app.chat.attachments[0].thumb.as_ref().unwrap().width, thumb.width);
        let _ = t.app.update(Msg::Submit);
        let (id, params) = t.call("prompt.submit");
        assert_eq!(params["text"], "");
        t.answer(id, receipt("started"));
        assert!(t.app.chat.attachments.is_empty(), "accepted, so the chips go");

        let encoded = picture();
        t.app.chat.encoding = Some(2);
        let _ = t.app.update(Msg::ImageOp(images::ImageMsg::Encoded { id: 2, session: "s".into(), name: "a.png".into(), result: Ok(encoded) }));
        let (id, _) = t.call("image.attach_bytes");
        t.answer(id, Reply::Value(json!({"attached": true, "path": "/tmp/a.png", "name": "a.png"})));
        t.app.thread.as_mut().unwrap().entries.push(Entry { key: 1, role: Role::User, text: "もう一度".into(), work: None, at: 0.0 });
        t.app.thread.as_mut().unwrap().entries.push(Entry { key: 2, role: Role::Assistant, text: "ok".into(), work: None, at: 0.0 });
        let _ = t.app.update(Msg::Message(MessageOp::Regenerate, 2));
        assert_eq!(t.app.chat.notice.as_deref(), Some("再生成する前に添付を外してください。"));
        assert!(t.drain().iter().all(|call| call.1 != "prompt.submit"));
        let _ = t.app.update(Msg::ImageOp(images::ImageMsg::Remove("/tmp/a.png".into())));
        let (id, params) = t.call("image.detach");
        assert_eq!(params["path"], "/tmp/a.png");
        t.answer(id, Reply::Value(json!({"detached": true})));
        assert!(t.app.chat.attachments.is_empty());
    }

    #[test]
    fn model_effort_and_folder_follow_the_gateway() {
        let mut t = Bench::new();
        t.open();
        t.app.opening = false;
        t.event(1, "session.info", json!({"model": "anthropic/claude-sonnet-4-6", "reasoning_effort": "medium", "cwd": "/work/alpha", "branch": "main"}));
        assert_eq!(t.app.chat.live.as_ref().unwrap().model, "anthropic/claude-sonnet-4-6");
        let _ = t.app.update(Msg::ToggleControls);
        let _ = t.app.update(Msg::Control(controls::ControlMsg::Models));
        let (id, params) = t.call("model.options");
        assert_eq!(params["session_id"], "s");
        let _ = t.app.update(Msg::Control(controls::ControlMsg::Models));
        assert!(t.drain().iter().all(|call| call.1 != "model.options"), "one options call at a time");
        t.answer(id, Reply::Value(json!({"model": "anthropic/claude-sonnet-4-6", "providers": [
            {"slug": "anthropic", "name": "Anthropic", "authenticated": true, "models": ["claude-opus-4-6", "anthropic/claude-sonnet-4-6"]},
            {"name": "Off", "authenticated": false, "models": ["hidden"]}
        ]})));
        let controls::Picker::Models(picker) = &t.app.chat.picker else { panic!("picker") };
        assert!(picker.choices.iter().any(|c| c.value == "claude-opus-4-6"));
        assert!(picker.choices.iter().all(|c| c.value != "hidden"));
        // Typing narrows the list, and Enter takes the one marked.
        let _ = t.app.update(Msg::Control(controls::ControlMsg::ModelQuery("opus".into())));
        let _ = t.app.update(Msg::Control(controls::ControlMsg::ChooseMarked));
        let (id, params) = t.call("session.mutate");
        assert_eq!((params["operation"].as_str(), params["expected_revision"].as_u64()), (Some("model"), Some(0)));
        assert_eq!(params["payload"], json!({"model": "claude-opus-4-6", "provider": "anthropic"}));
        assert!(params["expected_generation"].is_u64());
        // The first try learns the fences from the refusal.
        t.answer(id, Reply::Stale { revision: 7, generation: 3 });
        let (id, params) = t.call("session.mutate");
        assert_eq!((params["expected_revision"].as_u64(), params["expected_generation"].as_u64()), (Some(7), Some(3)));
        t.answer(id, Reply::Value(json!({"status": "confirmation_required", "confirm_required": true, "confirm": "yes-1", "confirm_message": "高いモデルです"})));
        assert_eq!(t.app.chat.live.as_ref().unwrap().model, "anthropic/claude-sonnet-4-6", "nothing changed yet");
        let _ = t.app.update(Msg::Control(controls::ControlMsg::ConfirmModel));
        let (id, params) = t.call("session.mutate");
        assert_eq!(params["payload"]["confirm"], "yes-1");
        t.answer(id, Reply::Value(json!({"revision": 8})));
        assert_eq!(t.app.chat.live.as_ref().unwrap().model, "claude-opus-4-6");
        assert!(t.app.chat.control_busy.is_none());

        let _ = t.app.update(Msg::Control(controls::ControlMsg::ChooseEffort("high".into())));
        let (id, params) = t.call("config.set");
        assert_eq!((params["key"].as_str(), params["value"].as_str(), params["scope"].as_str()), (Some("reasoning"), Some("high"), Some("session")));
        t.answer(id, Reply::Value(json!({"value": "high"})));
        assert_eq!(t.app.chat.live.as_ref().unwrap().effort, "high");

        let _ = t.app.update(Msg::Control(controls::ControlMsg::Folder));
        let (id, _) = t.call("projects.list");
        t.answer(id, Reply::Value(json!({"projects": [{"name": "beta", "primary_path": "/work/beta", "folders": [{"path": "/work/other"}]}]})));
        let _ = t.app.update(Msg::Control(controls::ControlMsg::ChooseFolder(1)));
        let (id, params) = t.call("session.cwd.set");
        assert_eq!(params["cwd"], "/work/other");
        t.answer(id, Reply::Value(json!({"ok": true})));
        let live = t.app.chat.live.as_ref().unwrap();
        assert_eq!((live.cwd.as_str(), live.project.as_str(), live.branch.as_str()), ("/work/other", "beta", ""));
    }

    #[test]
    fn subagents_and_todos_are_kept_for_the_turn() {
        let mut t = Bench::new();
        t.open();
        t.event(1, "message.start", json!({}));
        t.event(2, "tool.start", json!({"tool_id": "d", "name": "delegate_task"}));
        t.event(3, "subagent.start", json!({"subagent_id": "s", "goal": "Run tests"}));
        t.event(4, "subagent.tool", json!({"subagent_id": "s", "tool": "terminal"}));
        t.event(5, "todo.updated", json!({"todos": [{"content": "Build APK", "status": "completed"}, {"content": "Write tests", "status": "in_progress"}]}));
        let live = t.app.chat.live.as_ref().unwrap();
        assert_eq!(live.work.subagents.len(), 1);
        assert_eq!(live.work.subagents[0].detail, "terminal");
        assert_eq!(transcript::todo_title(&live.todos, false), "TODO // 1/2 完了 ▾");
        assert!(!t.app.chat.todos_open);
        let _ = t.app.update(Msg::Control(controls::ControlMsg::ToggleTodos));
        assert!(t.app.chat.todos_open);
        t.event(6, "message.complete", json!({"status": "complete"}));
        assert!(t.app.chat.delegated.contains_key("d"), "the subagent stays with its call");
    }

    #[test]
    fn a_reply_picture_is_previewed_once_and_a_failure_can_be_retried() {
        let mut t = Bench::new();
        t.open();
        let png = vec![
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0, 144, 119, 83, 222, 0, 0, 0, 12, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 0, 0, 3, 1, 1, 0, 201, 254, 146, 239, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
        ];
        let path = "/home/a/x.png";
        let _ = t.app.update(Msg::ImageOp(images::ImageMsg::Preview { path: path.into(), result: Ok(png), epoch: t.app.image_epoch }));
        assert_eq!(t.app.preview_state(path), hermes_core::images::MediaState::Ready);
        let _ = t.app.update(Msg::ImageOp(images::ImageMsg::Preview { path: "/home/a/y.png".into(), result: Err("no".into()), epoch: t.app.image_epoch }));
        assert_eq!(t.app.preview_state("/home/a/y.png"), hermes_core::images::MediaState::Failed);
        let token = std::env::temp_dir().join(format!("hermes-media-token-{}", std::process::id()));
        std::fs::write(&token, "secret").unwrap();
        t.app.opts.token_file = Some(token);
        t.app.connection = Some(crate::link::Connection {
            generation: 1,
            endpoint: hermes_core::net::Endpoint::parse("http://127.0.0.1:9").unwrap(),
            auth: std::sync::Arc::new(std::sync::Mutex::new(None)),
        });
        let _ = t.app.update(Msg::ImageOp(images::ImageMsg::Retry("/home/a/y.png".into())));
        assert_eq!(t.app.preview_state("/home/a/y.png"), hermes_core::images::MediaState::Loading);
    }

    #[test]
    fn a_picture_picked_for_another_conversation_is_not_attached() {
        let mut t = Bench::new();
        t.open();
        t.app.opening = false;
        t.app.chat.pick_id = Some(1);
        t.app.chat.pick_scope = Some(images::ImageScope { session: "s".into(), profile: None, account: t.app.context.clone() });
        t.app.selected = Some("other".into());
        let _ = t.app.update(Msg::Picked(Picked::File { id: 1, name: "a.png".into(), bytes: vec![1, 2, 3] }));
        assert!(t.drain().is_empty());
        assert!(t.app.chat.attach_queue.is_empty());
    }

    #[test]
    fn a_picture_from_an_earlier_picker_is_not_attached() {
        let mut t = Bench::new();
        t.open();
        t.app.opening = false;
        t.app.chat.pick_id = Some(2);
        t.app.chat.pick_scope = Some(images::ImageScope { session: "s".into(), profile: t.app.profiles.chosen.clone(), account: t.app.context.clone() });
        let _ = t.app.update(Msg::Picked(Picked::File { id: 1, name: "old.png".into(), bytes: vec![1, 2, 3] }));
        assert!(t.app.chat.encoding.is_none());
        assert!(t.app.chat.attach_queue.is_empty());
        let _ = t.app.update(Msg::Picked(Picked::File { id: 2, name: "new.png".into(), bytes: vec![4, 5, 6] }));
        assert!(t.app.chat.encoding.is_some(), "the launch still open is encoded");
    }

    #[test]
    fn an_encode_from_before_sign_out_does_not_replace_the_new_one() {
        let mut t = Bench::new();
        t.open();
        t.app.image_seq = 4;
        t.app.chat.encoding = Some(4);
        t.app.forget_conversations();
        assert_eq!(t.app.image_seq, 4);
        assert!(t.app.chat.encoding.is_none());
        t.app.image_seq += 1;
        t.app.chat.encoding = Some(t.app.image_seq);
        t.app.selected = Some("s".into());
        let encoded = picture();
        let _ = t.app.update(Msg::ImageOp(images::ImageMsg::Encoded { id: 4, session: "s".into(), name: "old.png".into(), result: Ok(encoded) }));
        assert_eq!(t.app.chat.encoding, Some(5));
        assert!(t.drain().iter().all(|call| call.1 != "image.attach_bytes"));
    }

    #[test]
    fn a_stale_encode_does_not_clear_the_picture_now_attaching() {
        let mut t = Bench::new();
        t.open();
        t.app.opening = false;
        t.app.chat.encoding = Some(2);
        let encoded = picture();
        let _ = t.app.update(Msg::ImageOp(images::ImageMsg::Encoded { id: 1, session: "s".into(), name: "old.png".into(), result: Ok(encoded) }));
        assert_eq!(t.app.chat.encoding, Some(2));
        assert!(t.drain().iter().all(|call| call.1 != "image.attach_bytes"));
    }

    #[test]
    fn leaving_detaches_a_staged_picture() {
        let mut t = Bench::new();
        t.open();
        let encoded = picture();
        t.app.chat.attachments.push(images::Attachment { path: "/tmp/a.png".into(), name: "a.png".into(), thumb: Some(encoded.thumb), reference: String::new() });
        let _ = t.app.select("t".into());
        let calls = t.drain();
        let detach = calls.iter().find(|call| call.1 == "image.detach").expect("detach");
        assert_eq!(detach.2["session_id"], "s");
        assert_eq!(detach.2["path"], "/tmp/a.png");
        assert!(t.app.chat.attachments.is_empty());
    }

    #[test]
    fn an_attach_that_finishes_after_a_profile_change_is_removed() {
        let mut t = Bench::new();
        t.open();
        t.app.opening = false;
        let encoded = picture();
        t.app.calls.insert(9, Call::AttachImage { id: 1, session: "s".into(), name: "a.png".into(), thumb: encoded.thumb, profile: Some("old".into()), account: t.app.context.clone() });
        t.app.profiles.chosen = Some("new".into());
        t.answer(9, Reply::Value(json!({"attached": true, "path": "/tmp/a.png", "name": "a.png"})));
        let calls = t.drain();
        let detach = calls.iter().find(|call| call.1 == "image.detach").expect("detach");
        assert_eq!(detach.2["profile"], "old");
        assert_eq!(detach.2["session_id"], "s");
        assert_eq!(detach.2["path"], "/tmp/a.png");
        assert!(t.app.chat.attachments.is_empty());
    }

    #[test]
    fn only_the_newest_pictures_are_prefetched() {
        let mut t = Bench::new();
        t.open();
        let entries: Vec<Entry> = (0..20)
            .map(|i| Entry { key: i, role: Role::Assistant, text: format!("MEDIA:/img/{i}.png"), work: None, at: 0.0 })
            .collect();
        t.app.thread.as_mut().unwrap().entries = entries;
        let paths = t.app.preview_candidates();
        assert_eq!(paths.len(), 16);
        assert!(paths.iter().any(|path| path == "/img/19.png"));
        assert!(paths.iter().all(|path| path != "/img/0.png"));
    }

    #[test]
    fn a_preview_without_a_source_is_not_left_loading() {
        let mut t = Bench::new();
        t.open();
        let _ = t.app.update(Msg::ImageOp(images::ImageMsg::Preview { path: "/home/a/z.png".into(), result: Err("no".into()), epoch: t.app.image_epoch }));
        t.app.account = None;
        t.app.opts.token_file = None;
        let _ = t.app.update(Msg::ImageOp(images::ImageMsg::Retry("/home/a/z.png".into())));
        assert_eq!(t.app.preview_state("/home/a/z.png"), hermes_core::images::MediaState::Failed);
    }

    #[test]
    fn an_image_only_message_is_not_regenerated_from_an_older_one() {
        let mut t = Bench::new();
        t.open();
        t.app.opening = false;
        t.app.thread.as_mut().unwrap().entries = vec![
            Entry { key: 1, role: Role::User, text: "古い発言".into(), work: None, at: 0.0 },
            Entry { key: 2, role: Role::Assistant, text: "ok".into(), work: None, at: 0.0 },
            Entry { key: 3, role: Role::User, text: String::new(), work: None, at: 0.0 },
            Entry { key: 4, role: Role::Assistant, text: "画像です".into(), work: None, at: 0.0 },
        ];
        let _ = t.app.update(Msg::Message(MessageOp::Regenerate, 4));
        assert_eq!(t.app.chat.notice.as_deref(), Some("画像だけの発言は再生成できません"));
        assert!(t.drain().iter().all(|call| call.1 != "prompt.submit"));
    }

    #[test]
    fn a_second_picture_still_on_its_way_blocks_sending() {
        let mut t = Bench::new();
        t.open();
        t.app.opening = false;
        t.app.chat.pick_id = Some(3);
        t.app.chat.pick_scope = Some(images::ImageScope { session: "s".into(), profile: t.app.profiles.chosen.clone(), account: t.app.context.clone() });
        let _ = t.app.update(Msg::Picked(Picked::Expect { id: 3, count: 2 }));
        let _ = t.app.update(Msg::Picked(Picked::File { id: 3, name: "a.png".into(), bytes: vec![1, 2, 3] }));
        t.app.chat.encoding = None;
        t.app.chat.attaching = None;
        assert!(t.app.chat.image_busy());
        t.type_text("hello");
        let _ = t.app.update(Msg::Submit);
        assert!(t.drain().iter().all(|call| call.1 != "prompt.submit"));
        let _ = t.app.update(Msg::Picked(Picked::File { id: 3, name: "b.png".into(), bytes: vec![4, 5, 6] }));
        assert_eq!(t.app.chat.pending_picks, 0);
    }

    #[test]
    fn a_failed_last_read_still_encodes_the_picture_already_read() {
        let mut t = Bench::new();
        t.open();
        t.app.opening = false;
        t.app.chat.pick_id = Some(4);
        t.app.chat.pick_scope = Some(images::ImageScope { session: "s".into(), profile: t.app.profiles.chosen.clone(), account: t.app.context.clone() });
        let _ = t.app.update(Msg::Picked(Picked::Expect { id: 4, count: 2 }));
        let _ = t.app.update(Msg::Picked(Picked::File { id: 4, name: "a.png".into(), bytes: vec![1, 2, 3] }));
        assert!(t.app.chat.encoding.is_none(), "the second read has not arrived");
        let _ = t.app.update(Msg::Picked(Picked::Failed { id: 4 }));
        assert!(t.app.chat.encoding.is_some(), "the picture already read is encoded");
        assert!(t.app.chat.attach_queue.is_empty());
    }

    #[test]
    fn enter_does_not_steer_while_a_picture_is_encoding() {
        let mut t = Bench::new();
        t.open();
        t.event(1, "message.start", json!({}));
        t.type_text("方針");
        t.app.chat.encoding = Some(1);
        let _ = t.app.update(Msg::Submit);
        assert!(t.drain().iter().all(|call| call.1 != "session.steer"));
        t.app.chat.encoding = None;
        t.app.chat.attachments.push(images::Attachment { path: "/tmp/a.png".into(), name: "a.png".into(), thumb: Some(picture().thumb), reference: String::new() });
        let _ = t.app.update(Msg::Submit);
        let calls = t.drain();
        let submit = calls.iter().find(|call| call.1 == "prompt.submit").expect("queued with the picture");
        assert_eq!(submit.2["queued"], true);
    }

    #[test]
    fn a_dropped_connection_clears_staged_pictures() {
        let mut t = Bench::new();
        t.open();
        t.app.chat.attachments.push(images::Attachment { path: "/tmp/a.png".into(), name: "a.png".into(), thumb: Some(picture().thumb), reference: String::new() });
        t.app.chat_disconnected();
        assert!(t.app.chat.attachments.is_empty());
        assert_eq!(t.app.chat.notice.as_deref(), Some("接続が切れたため、添付は外れました。もう一度選んでください"));
        t.app.chat.notice = None;
        t.app.chat.encoding = Some(1);
        t.app.chat_disconnected();
        assert_eq!(t.app.chat.notice.as_deref(), Some("接続が切れたため、添付は外れました。もう一度選んでください"));
    }

    /// The rows of a conversation: said, answered, said, answered.
    fn talk() -> Vec<Entry> {
        let row = |key, role, text: &str| Entry { key, role, text: text.into(), work: None, at: 0.0 };
        vec![row(1, Role::User, "一つ目"), row(2, Role::Assistant, "答え1"), row(3, Role::User, "二つ目"), row(4, Role::Assistant, "答え2")]
    }

    fn talking() -> Bench {
        let mut t = Bench::new();
        t.open();
        t.app.opening = false;
        let thread = t.app.thread.as_mut().unwrap();
        (thread.entries, thread.loaded) = (talk(), true);
        t.drain();
        t
    }

    #[test]
    fn a_message_is_taken_back_once_agreed_to_and_can_be_said_again() {
        let mut t = talking();
        let _ = t.app.update(Msg::Message(MessageOp::Rewind, 3));
        assert!(t.drain().iter().all(|c| c.1 != "session.mutate"), "asked first");
        let _ = t.app.update(Msg::Command(command::CommandMsg::Rewind));
        let (id, params) = t.call("session.mutate");
        assert_eq!((&params["operation"], &params["payload"]), (&json!("rewind"), &json!({"target_message_id": 3})));
        assert_eq!(params["expected_generation"], 1);
        t.answer(id, Reply::Stale { revision: 7, generation: 1 });
        let (id, params) = t.call("session.mutate");
        assert_eq!((&params["expected_revision"], &params["expected_generation"]), (&json!(7), &json!(1)));
        t.answer(id, Reply::Value(json!({"rewound_count": 2})));
        assert_eq!(t.rows(), ["一つ目", "答え1"]);
        assert_eq!(t.typed().trim_end(), "二つ目");
        assert!(t.drain().iter().any(|c| c.1 == "session.transcript"), "read again");
    }

    #[test]
    fn a_message_is_not_taken_back_from_a_conversation_that_went_on() {
        let mut t = talking();
        t.type_text("/undo");
        let _ = t.app.update(Msg::Submit);
        assert_eq!(t.typed().trim_end(), "");
        let _ = t.app.update(Msg::Command(command::CommandMsg::Rewind));
        let (id, params) = t.call("session.mutate");
        assert_eq!(params["payload"]["target_message_id"], 3, "the last one said");
        t.answer(id, Reply::Stale { revision: 7, generation: 2 });
        // What ran while the reader was asked is not part of what is agreed to.
        let _ = t.app.update(Msg::Message(MessageOp::Rewind, 3));
        t.app.chat.live.as_mut().unwrap().execution_generation = 3;
        let _ = t.app.update(Msg::Command(command::CommandMsg::Rewind));
        assert!(t.drain().iter().all(|c| c.1 != "session.mutate"), "more would go than was agreed to");
        assert_eq!(t.rows().len(), 4);
        assert!(t.app.chat.notice.as_deref().unwrap().contains("会話が進んでいました"));
        // Running, there is nothing to agree to.
        t.event(1, "message.start", json!({}));
        let _ = t.app.update(Msg::Message(MessageOp::Rewind, 3));
        let _ = t.app.update(Msg::Command(command::CommandMsg::Rewind));
        assert!(t.drain().iter().all(|c| c.1 != "session.mutate"));
    }

    #[test]
    fn a_side_question_is_asked_while_a_turn_runs_and_stays_out_of_the_conversation() {
        let mut t = talking();
        t.event(1, "message.start", json!({}));
        t.type_text("/btw 今どこ？");
        let _ = t.app.update(Msg::Submit);
        let (id, params) = t.call("prompt.btw");
        assert_eq!((&params["session_id"], &params["text"]), (&json!("s"), &json!("今どこ？")));
        assert_eq!(t.typed().trim_end(), "");
        t.answer(id, Reply::Value(json!({"task_id": "b1"})));
        t.event(2, "btw.complete", json!({"task_id": "other", "question": "?", "text": "別の回答"}));
        assert!(t.app.aside_pending("s"), "someone else's");
        t.event(3, "btw.complete", json!({"task_id": "b1", "question": "今どこ？", "text": "半分です"}));
        assert!(!t.app.aside_pending("s") && t.app.aside_view().is_some());
        assert_eq!(t.rows().len(), 4);
        assert!(t.app.chat.live.as_ref().unwrap().running, "the turn goes on");
        let _ = t.app.update(Msg::Aside(aside::AsideMsg::Close));
        assert!(t.app.aside_view().is_none());
    }

    #[test]
    fn the_answer_to_a_side_question_waits_in_the_conversation_left() {
        let mut t = talking();
        t.type_text("/btw 今どこ？");
        let _ = t.app.update(Msg::Submit);
        let (id, _) = t.call("prompt.btw");
        t.answer(id, Reply::Value(json!({"task_id": "b1"})));
        let _ = t.app.select("t".into());
        assert!(t.drain().iter().all(|c| c.1 != "session.detach"), "still followed");
        assert!(t.app.chat.parked("s").is_some());
        t.event(1, "btw.complete", json!({"task_id": "b1", "question": "今どこ？", "text": "半分です"}));
        assert!(t.app.chat.parked("s").is_none(), "nothing left to follow");
        assert!(t.app.aside_view().is_none(), "not over this one");
        let _ = t.app.select("s".into());
        assert!(t.app.aside_view().is_some());
        // One still to come when the connection goes is not waited for.
        t.answer_attach("s");
        let _ = t.app.update(Msg::Aside(aside::AsideMsg::Close));
        t.type_text("/btw まだ？");
        let _ = t.app.update(Msg::Submit);
        t.app.chat_disconnected();
        assert!(!t.app.aside_pending("s"));
        assert!(t.app.chat.notice.as_deref().unwrap().contains("受け取れませんでした"));
    }

    #[test]
    fn a_side_question_closed_does_not_answer_for_the_next() {
        let mut t = talking();
        let ask = |t: &mut Bench| {
            t.type_text("/btw 今どこ？");
            let _ = t.app.update(Msg::Submit);
            t.call("prompt.btw").0
        };
        let first = ask(&mut t);
        let _ = t.app.update(Msg::Aside(aside::AsideMsg::Close));
        let second = ask(&mut t);
        t.answer(first, Reply::Failed("no_agent".into()));
        assert!(t.app.aside_pending("s"), "the first one's refusal");
        // The same words: only the name tells them apart, also for an answer ahead of the reply.
        for seq in 0..20 {
            t.event(seq + 1, "btw.complete", json!({"task_id": "b1", "question": "今どこ？", "text": "古い"}));
        }
        t.event(21, "btw.complete", json!({"task_id": "b2", "question": "今どこ？", "text": "新しい"}));
        assert!(t.app.aside_pending("s"));
        t.answer(second, Reply::Value(json!({"task_id": "b2"})));
        assert_eq!(t.app.chat.asides["s"].said(), Some("新しい"));
    }

    #[test]
    fn a_side_question_is_not_waited_for_once_events_were_missed() {
        let mut t = talking();
        t.type_text("/btw 今どこ？");
        let _ = t.app.update(Msg::Submit);
        let _ = t.app.select("t".into());
        t.event(1, "session.replay_gap", json!({}));
        assert!(t.app.chat.parked("s").is_none() && !t.app.aside_pending("s"));
        // Nor in the conversation shown.
        let mut t = talking();
        t.type_text("/btw 今どこ？");
        let _ = t.app.update(Msg::Submit);
        t.event(1, "session.replay_gap", json!({}));
        assert!(!t.app.aside_pending("s"));
        assert!(t.app.chat.notice.as_deref().unwrap().contains("受け取れませんでした"));
    }

    #[test]
    fn a_refused_side_question_is_typed_again() {
        let mut t = talking();
        t.type_text("今どこ？");
        let _ = t.app.update(Msg::Aside(aside::AsideMsg::Ask));
        let (id, _) = t.call("prompt.btw");
        assert_eq!(t.typed().trim_end(), "");
        t.answer(id, Reply::Failed("no_agent".into()));
        assert_eq!(t.typed().trim_end(), "今どこ？");
        assert!(!t.app.aside_pending("s"));
        // As it was typed: sent again, it is not said in the conversation.
        t.type_text("/btw 今どこ？");
        let _ = t.app.update(Msg::Submit);
        let (id, _) = t.call("prompt.btw");
        t.answer(id, Reply::Failed("no_agent".into()));
        assert_eq!(t.typed().trim_end(), "/btw 今どこ？");
        // To the letter, and also when events were missed before the refusal.
        t.type_text("/btw 今どこ？  ");
        let typed = t.typed();
        let _ = t.app.update(Msg::Submit);
        let (id, _) = t.call("prompt.btw");
        t.event(1, "session.replay_gap", json!({}));
        t.answer(id, Reply::Failed("no_agent".into()));
        assert_eq!(t.typed(), typed);
        // In the conversation it was asked in, also when that was left meanwhile.
        t.answer_attach("s");
        let _ = t.app.update(Msg::Submit);
        let (id, _) = t.call("prompt.btw");
        let _ = t.app.select("t".into());
        t.answer(id, Reply::Failed("no_agent".into()));
        assert_eq!(t.typed().trim_end(), "");
        let _ = t.app.select("s".into());
        assert_eq!(t.typed(), typed);
    }

    #[test]
    fn background_work_is_listed_and_stopped() {
        let mut t = talking();
        t.event(1, "message.start", json!({}));
        t.type_text("/tasks");
        let _ = t.app.update(Msg::Submit);
        let calls = t.drain();
        let id = |method: &str| calls.iter().find(|c| c.1 == method).unwrap_or_else(|| panic!("no {method}")).0;
        let _ = t.app.update(Msg::Tasks(tasks::TaskMsg::Read));
        assert!(t.drain().is_empty(), "one read at a time");
        t.answer(id("process.list"), Reply::Value(json!({"processes": [{"session_id": "p1", "command": "npm run dev", "status": "running"}]})));
        t.answer(id("subagent.list"), Reply::Value(json!({"subagents": [{"subagent_id": "a1", "goal": "調べる", "status": "running"}], "delegations": []})));
        assert!(t.app.tasks_view().is_some());
        let _ = t.app.update(Msg::Tasks(tasks::TaskMsg::Toggle(tasks::Kind::Agent, "a1".into())));
        let (tail, params) = t.call("subagent.tail");
        assert_eq!(params["subagent_id"], "a1");
        t.answer(tail, Reply::Value(json!({"subagent_id": "a1", "available": true, "text": "読んでいます"})));
        let _ = t.app.update(Msg::Tasks(tasks::TaskMsg::Stop(tasks::Kind::Process, "p1".into())));
        let _ = t.app.update(Msg::Tasks(tasks::TaskMsg::Stop(tasks::Kind::Process, "p1".into())));
        let kills: Vec<_> = t.drain().into_iter().filter(|c| c.1 == "process.kill").collect();
        assert_eq!(kills.len(), 1, "once");
        assert_eq!((&kills[0].2["session_id"], &kills[0].2["process_id"]), (&json!("s"), &json!("p1")));
        t.answer(kills[0].0, Reply::Value(json!({"status": "killed"})));
        t.call("process.list");
        let _ = t.app.update(Msg::Tasks(tasks::TaskMsg::Stop(tasks::Kind::Agent, "a1".into())));
        let (_, params) = t.call("subagent.interrupt");
        assert_eq!(params["subagent_id"], "a1");
        let _ = t.app.select("t".into());
        assert!(!t.app.tasks.shown());
    }

    /// Picks one file of this kind for the conversation shown.
    fn pick(t: &mut Bench, kind: images::PickKind, name: &str, bytes: &[u8]) {
        t.app.chat.pick_id = Some(3);
        t.app.chat.pick_kind = kind;
        t.app.chat.pick_scope = t.app.image_scope();
        let _ = t.app.update(Msg::Picked(Picked::Expect { id: 3, count: 1 }));
        let _ = t.app.update(Msg::Picked(Picked::File { id: 3, name: name.into(), bytes: bytes.to_vec() }));
    }

    #[test]
    fn a_file_goes_with_the_message_by_its_reference() {
        let mut t = talking();
        pick(&mut t, images::PickKind::Any, "資料.pdf", b"%PDF-1.7");
        let id = t.app.chat.encoding.expect("on its way");
        let wrapped = images::ImageMsg::Wrapped { id, session: "s".into(), name: "資料.pdf".into(), data_url: "data:application/octet-stream;base64,JVBERg==".into() };
        let _ = t.app.update(Msg::ImageOp(wrapped));
        let (id, params) = t.call("file.attach");
        assert_eq!(params, json!({"session_id": "s", "data_url": "data:application/octet-stream;base64,JVBERg==", "name": "資料.pdf"}));
        t.type_text("要約して");
        let _ = t.app.update(Msg::Submit);
        assert!(t.drain().iter().all(|c| c.1 != "prompt.submit"), "not before it is there");
        t.answer(id, Reply::Value(json!({"attached": true, "name": "資料.pdf", "path": "/s/資料.pdf", "ref_path": "/s/資料.pdf", "ref_text": "@file:/s/資料.pdf", "uploaded": true})));
        let _ = t.app.update(Msg::Submit);
        let (id, params) = t.call("prompt.submit");
        assert_eq!(params["text"], "要約して\n\n@file:/s/資料.pdf");
        t.answer(id, receipt("started"));
        assert_eq!((t.typed().trim_end(), t.app.chat.attachments.len()), ("", 0));
        assert_eq!(t.rows().last().unwrap(), "要約して\n\n@file:/s/資料.pdf");
    }

    #[test]
    fn a_file_is_left_out_without_asking_the_server() {
        let mut t = talking();
        let item = |path: &str| images::Attachment { path: path.into(), name: path.into(), thumb: None, reference: format!("@file:{path}") };
        t.app.chat.attachments = vec![item("a.pdf"), item("b.txt")];
        let _ = t.app.update(Msg::ImageOp(images::ImageMsg::Remove("a.pdf".into())));
        assert_eq!(t.app.chat.attachments.len(), 1);
        let _ = t.app.update(Msg::Submit);
        let (_, params) = t.call("prompt.submit");
        assert_eq!(params["text"], "@file:b.txt", "a file alone is a message");
        let _ = t.app.select("t".into());
        assert!(t.drain().iter().all(|c| c.1 != "image.detach"));
    }

    #[test]
    fn what_was_dropped_is_a_picture_or_a_file_by_what_is_in_it() {
        let png = b"\x89PNG\r\n\x1a\n rest";
        for (kind, bytes, file) in [
            (images::PickKind::Any, &png[..], false),
            (images::PickKind::Any, &b"text"[..], true),
            (images::PickKind::Files, &png[..], true),
            (images::PickKind::Pictures, &b"text"[..], false),
        ] {
            let mut t = talking();
            pick(&mut t, kind, "x", bytes);
            let says = if file { "ファイルを添付中…" } else { "画像を添付中…" };
            assert_eq!(t.app.chat.notice.as_deref(), Some(says), "{kind:?}");
        }
    }

    /// Notes what it is asked for.
    #[derive(Debug, Default)]
    struct Deck(Mutex<Vec<String>>);

    impl super::super::Voice for Deck {
        fn record(&self, id: u64) {
            self.0.lock().unwrap().push(format!("record {id}"));
        }
        fn finish(&self) {
            self.0.lock().unwrap().push("finish".into());
        }
        fn cancel(&self) {
            self.0.lock().unwrap().push("cancel".into());
        }
        fn play(&self, id: u64, mime: String, sound: Vec<u8>) {
            self.0.lock().unwrap().push(format!("play {id} {mime} {}", sound.len()));
        }
        fn silence(&self) {
            self.0.lock().unwrap().push("silence".into());
        }
        fn events(&self) -> BoxStream<'static, super::super::VoiceEvent> {
            Box::pin(iced::futures::stream::pending())
        }
    }

    fn with_voice() -> (Bench, Arc<Deck>) {
        let mut t = talking();
        let deck = Arc::new(Deck::default());
        t.app.opts.voice = Some(deck.clone());
        let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
        let cookies = hermes_core::net::Cookies::from_pairs(vec![("at".into(), "1".into())]);
        t.app.login = Some(SavedLogin { origin: endpoint.origin(), user: "u".into(), cookies });
        t.app.account = Some((endpoint, "u".into()));
        (t, deck)
    }

    fn say_voice(t: &mut Bench, msg: voice::VoiceMsg) {
        let _ = t.app.update(Msg::Voice(msg));
    }

    #[test]
    fn what_was_said_goes_after_what_was_typed() {
        use super::super::VoiceEvent;
        use voice::VoiceMsg;
        let (mut t, deck) = with_voice();
        t.type_text("メモ:");
        say_voice(&mut t, VoiceMsg::Record);
        assert!(!t.app.voice.recording(), "the microphone is not on yet");
        say_voice(&mut t, VoiceMsg::Event(VoiceEvent::Started { id: 1 }));
        assert!(t.app.voice.recording() && t.app.recording_view().is_some());
        say_voice(&mut t, VoiceMsg::Finish);
        say_voice(&mut t, VoiceMsg::Event(VoiceEvent::Recorded { id: 1, mime: "audio/wav".into(), sound: vec![0; 8] }));
        say_voice(&mut t, VoiceMsg::Heard { id: 9, result: Ok("別の録音".into()) });
        say_voice(&mut t, VoiceMsg::Heard { id: 1, result: Ok("牛乳を買う".into()) });
        assert_eq!(t.typed().trim_end(), "メモ:\n牛乳を買う");
        assert!(t.app.recording_view().is_none());
        assert_eq!(*deck.0.lock().unwrap(), ["record 1", "finish"]);
        assert!(t.drain().iter().all(|c| c.1 != "prompt.submit"), "read before it is sent");
    }

    #[test]
    fn a_recording_is_dropped_with_the_conversation_it_was_for() {
        use super::super::VoiceEvent;
        use voice::VoiceMsg;
        let (mut t, deck) = with_voice();
        say_voice(&mut t, VoiceMsg::Record);
        say_voice(&mut t, VoiceMsg::Event(VoiceEvent::Started { id: 1 }));
        let _ = t.app.select("t".into());
        assert_eq!(*deck.0.lock().unwrap(), ["record 1", "cancel"]);
        say_voice(&mut t, VoiceMsg::Event(VoiceEvent::Recorded { id: 1, mime: "audio/wav".into(), sound: vec![0; 8] }));
        say_voice(&mut t, VoiceMsg::Heard { id: 1, result: Ok("前の会話".into()) });
        assert_eq!(t.typed().trim_end(), "");
    }

    #[test]
    fn a_reply_is_read_aloud_until_it_ends_or_is_stopped() {
        use super::super::VoiceEvent;
        use voice::VoiceMsg;
        let (mut t, deck) = with_voice();
        assert_eq!(t.app.speak_label(4), Some("読み上げ"));
        say_voice(&mut t, VoiceMsg::Speak(4));
        assert_eq!((t.app.speak_label(4), t.app.speak_label(2)), (Some("読み上げを停止"), Some("読み上げ")));
        say_voice(&mut t, VoiceMsg::Spoken { id: 1, result: Ok(("audio/mpeg".into(), vec![0; 3])) });
        // Another is read instead; the end of the first says nothing about it.
        say_voice(&mut t, VoiceMsg::Speak(2));
        say_voice(&mut t, VoiceMsg::Event(VoiceEvent::Played { id: 1 }));
        assert_eq!(t.app.speak_label(2), Some("読み上げを停止"));
        say_voice(&mut t, VoiceMsg::Speak(2));
        say_voice(&mut t, VoiceMsg::Spoken { id: 2, result: Ok(("audio/mpeg".into(), vec![0; 3])) });
        assert_eq!(*deck.0.lock().unwrap(), ["play 1 audio/mpeg 3", "silence"], "stopped before its sound came");
        say_voice(&mut t, VoiceMsg::Speak(4));
        say_voice(&mut t, VoiceMsg::Spoken { id: 3, result: Err("No TTS provider".into()) });
        assert!(t.app.chat.notice.as_deref().unwrap().contains("No TTS provider"));
        assert_eq!(t.app.speak_label(4), Some("読み上げ"));
    }
}
