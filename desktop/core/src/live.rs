//! The conversation the client is attached to: what `session.resume` or `session.create` said
//! about it, kept current by the events that follow.
//!
//! Only the turn in progress is held here (the reply being streamed, the running tool, the queued
//! prompts, the questions waiting for an answer). Finished rows come from `session.transcript`
//! ([`crate::transcript`]).

use serde_json::Value;

use crate::transcript::{self, TodoItem, ToolCall, Work};

/// A Gateway event, as `gateway::serve` passes it on.
#[derive(Debug, Clone, Default)]
pub struct GatewayEvent {
    pub kind: String,
    pub session_id: String,
    pub payload: Value,
    pub seq: Option<i64>,
    pub replay_epoch: String,
    pub execution_generation: Option<i64>,
}

impl GatewayEvent {
    /// From a `{"method": "event", "params": …}` packet's params.
    pub fn from_params(params: &Value) -> Option<Self> {
        let text = |key: &str| {
            params
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let kind = text("type");
        if kind.is_empty() {
            return None;
        }
        Some(Self {
            kind,
            session_id: text("session_id"),
            payload: params.get("payload").cloned().unwrap_or(Value::Null),
            seq: params.get("seq").and_then(Value::as_i64),
            replay_epoch: text("replay_epoch"),
            execution_generation: params.get("execution_generation").and_then(Value::as_i64),
        })
    }
}

/// A prompt waiting behind the running turn.
#[derive(Debug, Clone, PartialEq)]
pub struct Queued {
    pub admission_id: String,
    pub text: String,
}

/// A question the turn waits on.
#[derive(Debug, Clone, PartialEq)]
pub struct Prompt {
    pub kind: PromptKind,
    pub id: String,
    /// The turn it belongs to: an answer names it, so a later turn is never answered by mistake.
    pub generation: i64,
    /// Approval: the choices offered (`once`, `deny`, …). Clarify: the answers offered.
    pub choices: Vec<String>,
    /// The command an approval is for.
    pub command: String,
    pub description: String,
    /// The change an approval of an edit is for, and the file it is in.
    pub diff: String,
    pub path: String,
    pub question: String,
    /// Several of the choices may be picked.
    pub multi_select: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    Approval,
    Clarify,
}

/// A file edit as lines marked `-` and `+`, from whichever fields it came in.
fn edit_diff(edit: &Value) -> String {
    for key in ["diff", "patch", "preview"] {
        let value = text(edit, key).trim();
        if !value.is_empty() {
            return value.to_string();
        }
    }
    let marked =
        |key: &str, mark: char| text(edit, key).lines().map(move |l| format!("{mark} {l}"));
    marked("old_text", '-')
        .chain(marked("new_text", '+'))
        .collect::<Vec<_>>()
        .join("\n")
}

impl Prompt {
    /// From a snapshot's `prompts` entry, or an `approval.request` / `clarify.request` payload.
    pub fn from_value(value: &Value) -> Option<Self> {
        let kind = match text(value, "kind") {
            "approval" => PromptKind::Approval,
            "clarify" => PromptKind::Clarify,
            _ => return None,
        };
        let id = text(value, "prompt_id");
        let generation = value.get("execution_generation").and_then(Value::as_i64)?;
        if id.is_empty() || generation < 0 {
            return None;
        }
        let choices = value.get("choices").and_then(Value::as_array);
        let edit = value.get("edit").unwrap_or(&Value::Null);
        Some(Self {
            kind,
            id: id.into(),
            generation,
            choices: choices
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
            command: text(value, "command").into(),
            description: text(value, "description").into(),
            diff: edit_diff(edit),
            path: text(edit, "path").into(),
            question: text(value, "question").into(),
            multi_select: value
                .get("multi_select")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }

    /// Whether what is being allowed can be shown in full: nothing is allowed unseen.
    pub fn reviewable(&self) -> bool {
        self.offers("once") && !(self.command.trim().is_empty() && self.diff.is_empty())
    }

    pub fn offers(&self, choice: &str) -> bool {
        self.choices.iter().any(|c| c == choice)
    }
}

/// Bytes of a live tool call's arguments and result kept to show.
const ARGS_SHOWN: usize = 512;
const OUTPUT_SHOWN: usize = 2048;

/// What an event changed.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// Not for this conversation, or already applied.
    Ignored,
    Updated,
    /// A turn began: the stream starts over.
    Started,
    /// This was added to the reply being streamed.
    Streamed(String),
    /// The turn ended: the newest rows are to be read.
    Finished,
    /// Events were missed, or a question came or went: the conversation is to be attached again.
    Resync,
}

#[derive(Debug, Clone, Default)]
pub struct Live {
    pub session_id: String,
    pub subscription_id: String,
    replay_epoch: String,
    last_sequence: i64,
    pub execution_generation: i64,
    pub running: bool,
    /// The questions and approvals waiting for an answer, oldest first.
    pub prompts: Vec<Prompt>,
    /// The directory the turn works in, where an approved command runs.
    pub cwd: String,
    /// The branch of that directory, when the Gateway named one.
    pub branch: String,
    /// The project that directory belongs to, when it named one.
    pub project: String,
    /// The model this conversation uses.
    pub model: String,
    /// The reasoning effort. Empty means the Gateway's own default.
    pub effort: String,
    effort_known: bool,
    /// The todo list of the conversation, newest event or snapshot.
    pub todos: Vec<TodoItem>,
    todo_seq: i64,
    todos_known: bool,
    /// Oldest first.
    pub queued: Vec<Queued>,
    /// The reply being streamed. Segments (commentary between tool calls) are a blank line apart.
    pub stream: String,
    /// The stream began before this attach: what came before it is not here.
    pub partial: bool,
    segment: Option<i64>,
    /// The model response being received has given its reasoning.
    reasoned: bool,
    /// The tool running now.
    pub tool: Option<String>,
    /// The turn's reasoning and tool calls so far.
    pub work: Work,
    /// The turn's status line, such as "formulating…".
    pub status: String,
    /// Why the last turn failed.
    pub error: Option<String>,
    /// The title, when a later event renamed the conversation.
    pub title: Option<String>,
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn queued(rows: &Value) -> Vec<Queued> {
    rows.as_array()
        .into_iter()
        .flatten()
        .filter(|row| text(row, "status") == "queued" && text(row, "display_kind") != "hidden")
        .map(|row| Queued {
            admission_id: text(row, "admission_id").into(),
            text: text(row, "text").into(),
        })
        .collect()
}

/// Stands for the part of a streamed reply that was not received.
const GAP: &str = "\n\n…\n\n";

impl Live {
    /// From a `session.resume` or `session.create` result. `None` when it is not one.
    pub fn from_snapshot(snapshot: &Value) -> Option<Self> {
        let session_id = text(snapshot, "session_id");
        let subscription_id = text(snapshot, "subscription_id");
        if session_id.is_empty() || subscription_id.is_empty() {
            return None;
        }
        let number = |key: &str| snapshot.get(key).and_then(Value::as_i64).unwrap_or(-1);
        let queued = queued(snapshot.get("pending").unwrap_or(&Value::Null));
        let running = snapshot
            .get("running")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let info = snapshot.get("info").unwrap_or(&Value::Null);
        let todo_state = snapshot.get("todo_state");
        Some(Self {
            session_id: session_id.into(),
            subscription_id: subscription_id.into(),
            replay_epoch: text(snapshot, "replay_epoch").into(),
            last_sequence: number("last_sequence"),
            execution_generation: number("execution_generation").max(0),
            running: running || !queued.is_empty(),
            prompts: snapshot
                .get("prompts")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Prompt::from_value)
                .collect(),
            cwd: text(info, "cwd").into(),
            branch: text(info, "branch").into(),
            project: info
                .get("project")
                .map(|project| text(project, "name").to_string())
                .unwrap_or_default(),
            model: text(info, "model").into(),
            effort: text(info, "reasoning_effort").into(),
            effort_known: info.get("reasoning_effort").is_some(),
            todos: transcript::parse_todos(todo_state.and_then(|state| state.get("todos"))),
            todo_seq: -1,
            todos_known: todo_state.is_some(),
            queued,
            ..Self::default()
        })
    }

    /// Whether the turn waits for the reader.
    pub fn waiting(&self) -> bool {
        !self.prompts.is_empty()
    }

    fn settle(&mut self, id: &str) -> Change {
        let before = self.prompts.len();
        self.prompts.retain(|p| p.id != id);
        if self.prompts.len() == before {
            Change::Ignored
        } else {
            Change::Updated
        }
    }

    /// Takes the turn in progress over from an earlier attach of the same conversation, which may
    /// have streamed text a new snapshot does not carry. When the server went on in between, what
    /// was missed is marked: it comes with the stored reply.
    pub fn keep_turn(&mut self, earlier: Live) {
        if self.running
            && earlier.running
            && earlier.execution_generation == self.execution_generation
        {
            let missed = earlier.replay_epoch != self.replay_epoch
                || earlier.last_sequence < self.last_sequence;
            self.stream = earlier.stream;
            self.segment = earlier.segment;
            self.tool = earlier.tool;
            self.work = earlier.work;
            self.reasoned = earlier.reasoned;
            self.status = earlier.status;
            self.partial = earlier.partial || missed;
            if missed && !self.stream.is_empty() && !self.stream.ends_with(GAP) {
                self.stream.push_str(GAP);
            }
        }
        if self.title.is_none() {
            self.title = earlier.title;
        }
        // A todo event that arrived after this snapshot's cursor is newer than the snapshot.
        let newer_todos = earlier.todos_known
            && earlier.todo_seq > self.last_sequence
            && earlier.replay_epoch == self.replay_epoch;
        if newer_todos || (!self.todos_known && earlier.todos_known) {
            self.todos = earlier.todos;
            self.todo_seq = earlier.todo_seq;
            self.todos_known = true;
        }
        let fill = |dest: &mut String, src: String| {
            if dest.is_empty() && !src.is_empty() {
                *dest = src;
            }
        };
        // An empty directory is an incomplete snapshot of the same place. A different directory
        // does not keep the previous branch or project name.
        let same_place = self.cwd.is_empty() || self.cwd == earlier.cwd;
        fill(&mut self.model, earlier.model);
        fill(&mut self.cwd, earlier.cwd);
        if same_place {
            fill(&mut self.branch, earlier.branch);
            fill(&mut self.project, earlier.project);
        }
        if !self.effort_known && earlier.effort_known {
            self.effort = earlier.effort;
            self.effort_known = true;
        }
    }

    pub fn apply(&mut self, event: &GatewayEvent) -> Change {
        if event.session_id != self.session_id {
            return Change::Ignored;
        }
        if event.kind == "session.replay_gap" || event.kind == "session.reclaimed" {
            return Change::Resync;
        }
        if let Some(seq) = event.seq {
            if event.replay_epoch == self.replay_epoch {
                if seq <= self.last_sequence {
                    return Change::Ignored;
                }
                self.last_sequence = seq;
            } else {
                // Another epoch counts from its own start: follow it, and read the state again.
                // A todo sequence from the old epoch must not outrank the new snapshot.
                self.replay_epoch = event.replay_epoch.clone();
                self.last_sequence = seq;
                self.todo_seq = -1;
                return Change::Resync;
            }
        }
        if let Some(generation) = event.execution_generation {
            self.execution_generation = generation;
        }
        let payload = &event.payload;
        match event.kind.as_str() {
            "message.start" => {
                self.reasoned = false;
                self.running = true;
                self.stream.clear();
                self.partial = false;
                self.segment = None;
                self.tool = None;
                self.work = Work::default();
                self.status.clear();
                self.error = None;
                Change::Started
            }
            "message.delta" => {
                let Some(delta) = payload.get("text").and_then(Value::as_str) else {
                    return Change::Ignored;
                };
                let segment = payload.get("segment").and_then(Value::as_i64);
                let offset = payload.get("offset").and_then(Value::as_i64).unwrap_or(0);
                if self.stream.is_empty() && offset > 0 {
                    self.partial = true;
                }
                self.append(segment, delta)
            }
            // Commentary sealed before a tool call; a streaming model has sent it already.
            "message.interim" => {
                if payload.get("already_streamed").and_then(Value::as_bool) == Some(true) {
                    return Change::Ignored;
                }
                let next = self.segment.map_or(0, |s| s + 1);
                self.append(Some(next), text(payload, "text"))
            }
            "message.complete" => {
                self.prompts.clear();
                self.running = !self.queued.is_empty();
                self.tool = None;
                self.status.clear();
                if text(payload, "status") == "error" {
                    let reason = [
                        text(payload, "error"),
                        text(payload, "failure_reason"),
                        text(payload, "text"),
                    ]
                    .into_iter()
                    .find(|s| !s.is_empty())
                    .unwrap_or("応答に失敗しました");
                    self.error = Some(reason.to_string());
                }
                Change::Finished
            }
            "error" => {
                self.running = !self.queued.is_empty();
                self.tool = None;
                self.status.clear();
                let message = text(payload, "message");
                self.error = Some(if message.is_empty() {
                    "Gateway でエラーが起きました".into()
                } else {
                    message.into()
                });
                Change::Updated
            }
            "reasoning.delta" => {
                // Set apart from what an earlier response of the turn reasoned.
                if !std::mem::replace(&mut self.reasoned, true) && !self.work.thinking.is_empty() {
                    self.work.think("\n\n");
                }
                self.work.think(text(payload, "text"));
                Change::Updated
            }
            // The whole of it, where this response did not stream it.
            "reasoning.available" if !self.reasoned => {
                if !self.work.thinking.is_empty() {
                    self.work.think("\n\n");
                }
                self.reasoned = true;
                self.work.think(text(payload, "text"));
                Change::Updated
            }
            "tool.start" => {
                // What it reasons after this is another response.
                self.reasoned = false;
                let name = text(payload, "name");
                let context = text(payload, "context");
                self.tool = Some(if context.is_empty() {
                    name.to_string()
                } else {
                    format!("{name}: {context}")
                });
                if !name.is_empty() {
                    let shown = [
                        context,
                        text(payload, "preview"),
                        text(payload, "args_text"),
                    ]
                    .into_iter()
                    .find(|s| !s.is_empty())
                    .unwrap_or_default();
                    self.work.calls.push(ToolCall {
                        id: text(payload, "tool_id").to_string(),
                        name: name.to_string(),
                        args: transcript::truncate(shown, ARGS_SHOWN).to_string(),
                        path: transcript::changed_path(name, payload.get("args"), ""),
                        ..ToolCall::default()
                    });
                }
                Change::Updated
            }
            "tool.progress" => {
                transcript::note_progress(&mut self.work, payload);
                Change::Updated
            }
            "tool.complete" => {
                self.tool = None;
                self.finish_tool(payload);
                if payload.get("todos").and_then(Value::as_array).is_some() {
                    self.set_todos(event, payload);
                }
                Change::Updated
            }
            "subagent.start" | "subagent.tool" | "subagent.progress" | "subagent.thinking"
            | "subagent.complete" => {
                transcript::on_subagent(&mut self.work, &event.kind, payload);
                Change::Updated
            }
            "todo.updated" => {
                self.set_todos(event, payload);
                Change::Updated
            }
            "thinking.delta" => {
                self.status = text(payload, "text").to_string();
                Change::Updated
            }
            "session.info" => {
                if let Some(pending) = payload.get("pending") {
                    self.queued = queued(pending);
                }
                if let Some(running) = payload.get("running").and_then(Value::as_bool) {
                    self.running = running || !self.queued.is_empty();
                }
                if let Some(generation) =
                    payload.get("execution_generation").and_then(Value::as_i64)
                {
                    self.execution_generation = generation;
                }
                self.read_info(payload);
                Change::Updated
            }
            "session.title" => {
                let title = text(payload, "title");
                if title.is_empty() {
                    return Change::Ignored;
                }
                self.title = Some(title.to_string());
                Change::Updated
            }
            "approval.request" | "clarify.request" => match Prompt::from_value(payload) {
                Some(prompt) => {
                    // Again with its id: updated where it stands, so the order of the others holds.
                    match self.prompts.iter_mut().find(|p| p.id == prompt.id) {
                        Some(known) => *known = prompt,
                        None => self.prompts.push(prompt),
                    }
                    Change::Updated
                }
                // A shape not known here: the snapshot may carry it better.
                None => Change::Resync,
            },
            "approval.settled" | "clarify.settled" | "approval.cancelled" => {
                self.settle(text(payload, "prompt_id"))
            }
            _ => Change::Ignored,
        }
    }

    /// Records how a tool call ended, on the call its start added.
    fn finish_tool(&mut self, payload: &Value) {
        let (id, name) = (text(payload, "tool_id"), text(payload, "name"));
        let found = self.work.calls.iter().rposition(|c| {
            if id.is_empty() {
                c.name == name && !c.done
            } else {
                c.id == id
            }
        });
        let at = match found {
            Some(at) => at,
            // Its start was not heard (the conversation was opened while it ran).
            None if !name.is_empty() => {
                let shown = [text(payload, "context"), text(payload, "args_text")]
                    .into_iter()
                    .find(|s| !s.is_empty())
                    .unwrap_or_default();
                let args = transcript::truncate(shown, ARGS_SHOWN).to_string();
                let path = transcript::changed_path(name, payload.get("args"), "");
                self.work.calls.push(ToolCall {
                    id: id.to_string(),
                    name: name.to_string(),
                    args,
                    path,
                    ..ToolCall::default()
                });
                self.work.calls.len() - 1
            }
            None => return,
        };
        let call = &mut self.work.calls[at];
        call.done = true;
        let output = [
            text(payload, "summary"),
            text(payload, "result_text"),
            text(payload, "text"),
        ]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or_default();
        call.output = transcript::truncate(output, OUTPUT_SHOWN).to_string();
        call.output_bytes = output.len();
        call.failed = payload.get("is_error").and_then(Value::as_bool) == Some(true)
            || matches!(text(payload, "status"), "error" | "failed")
            || payload.get("result").is_some_and(transcript::failed_result);
        if call.path.is_empty() {
            call.path = transcript::changed_path(
                &call.name,
                payload.get("args"),
                text(payload, "inline_diff"),
            );
        }
        call.progress.clear();
    }

    fn set_todos(&mut self, event: &GatewayEvent, payload: &Value) {
        if let Some(seq) = event.seq {
            self.todo_seq = seq;
        }
        self.todos = transcript::parse_todos(payload.get("todos"));
        self.todos_known = true;
    }

    /// Model, effort, directory and project, from a snapshot's `info` or a `session.info` payload.
    fn read_info(&mut self, info: &Value) {
        let cwd = text(info, "cwd");
        if !cwd.is_empty() {
            self.cwd = cwd.to_string();
        }
        let branch = text(info, "branch");
        if !branch.is_empty() {
            self.branch = branch.to_string();
        }
        if let Some(project) = info.get("project") {
            let name = text(project, "name");
            if !name.is_empty() {
                self.project = name.to_string();
            }
        }
        let model = text(info, "model");
        if !model.is_empty() {
            self.model = model.to_string();
        }
        if info.get("reasoning_effort").is_some() {
            self.effort = text(info, "reasoning_effort").to_string();
            self.effort_known = true;
        }
    }

    fn append(&mut self, segment: Option<i64>, delta: &str) -> Change {
        if delta.is_empty() {
            return Change::Ignored;
        }
        let mut added = String::new();
        if segment.is_some()
            && self.segment.is_some()
            && segment != self.segment
            && !self.stream.is_empty()
        {
            added.push_str("\n\n");
        }
        if segment.is_some() {
            self.segment = segment;
        }
        added.push_str(delta);
        self.stream.push_str(&added);
        self.running = true;
        Change::Streamed(added)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn snapshot() -> Value {
        json!({"session_id": "s", "subscription_id": "sub", "replay_epoch": "e", "last_sequence": 4,
               "execution_generation": 2, "running": false, "pending": [], "prompts": []})
    }

    fn event(seq: i64, kind: &str, payload: Value) -> GatewayEvent {
        GatewayEvent {
            kind: kind.into(),
            session_id: "s".into(),
            payload,
            seq: Some(seq),
            replay_epoch: "e".into(),
            execution_generation: None,
        }
    }

    #[test]
    fn a_tool_that_started_unheard_is_kept_when_it_ends() {
        let mut live = Live::from_snapshot(&json!({"session_id": "s", "subscription_id": "sub", "replay_epoch": "e", "last_sequence": 3,
            "execution_generation": 1, "running": true})).unwrap();
        let payload = json!({"tool_id": "c", "name": "write_file", "args": {"path": "a.rs"}, "summary": "ok"});
        live.apply(&GatewayEvent {
            kind: "tool.complete".into(),
            session_id: "s".into(),
            payload,
            seq: Some(4),
            replay_epoch: "e".into(),
            execution_generation: Some(1),
        });
        assert_eq!(live.work.changed_files(), vec!["a.rs"]);
        assert_eq!(live.work.calls[0].output, "ok");
    }

    #[test]
    fn a_turn_streams_in_segments_and_ends() {
        let mut live = Live::from_snapshot(&snapshot()).unwrap();
        assert!(!live.running);
        assert_eq!(
            live.apply(&event(5, "message.start", json!({}))),
            Change::Started
        );
        assert!(live.running);
        assert_eq!(
            live.apply(&event(6, "thinking.delta", json!({"text": "…"}))),
            Change::Updated
        );
        assert_eq!(
            live.apply(&event(
                7,
                "message.delta",
                json!({"text": "調べます", "segment": 0})
            )),
            Change::Streamed("調べます".into())
        );
        live.apply(&event(
            8,
            "tool.start",
            json!({"name": "terminal", "context": "ls"}),
        ));
        assert_eq!(live.tool.as_deref(), Some("terminal: ls"));
        live.apply(&event(9, "tool.complete", json!({})));
        assert_eq!(
            live.apply(&event(
                10,
                "message.delta",
                json!({"text": "完了", "segment": 1})
            )),
            Change::Streamed("\n\n完了".into())
        );
        assert_eq!(live.stream, "調べます\n\n完了");
        assert_eq!(
            live.apply(&event(
                11,
                "message.complete",
                json!({"status": "complete"})
            )),
            Change::Finished
        );
        assert!(!live.running);
        assert_eq!(live.error, None);
    }

    #[test]
    fn replayed_and_foreign_events_are_ignored_and_gaps_resync() {
        let mut live = Live::from_snapshot(&snapshot()).unwrap();
        assert_eq!(
            live.apply(&event(4, "message.delta", json!({"text": "old"}))),
            Change::Ignored
        );
        live.apply(&event(5, "message.delta", json!({"text": "a"})));
        assert_eq!(
            live.apply(&event(5, "message.delta", json!({"text": "a"}))),
            Change::Ignored
        );
        assert_eq!(live.stream, "a");
        let mut other = event(9, "message.delta", json!({"text": "x"}));
        other.session_id = "t".into();
        assert_eq!(live.apply(&other), Change::Ignored);
        assert_eq!(
            live.apply(&event(6, "session.replay_gap", Value::Null)),
            Change::Resync
        );
        let mut epoch = event(1, "message.delta", json!({"text": "y"}));
        epoch.replay_epoch = "f".into();
        assert_eq!(live.apply(&epoch), Change::Resync);
        assert_eq!(
            live.apply(&event(10, "approval.request", json!({}))),
            Change::Resync,
            "the epoch changed"
        );
        let mut live = Live::from_snapshot(&snapshot()).unwrap();
        assert_eq!(
            live.apply(&event(5, "approval.request", json!({"kind": "?"}))),
            Change::Resync
        );
    }

    #[test]
    fn queued_prompts_keep_the_conversation_running() {
        let mut live = Live::from_snapshot(&snapshot()).unwrap();
        live.apply(&event(5, "session.info", json!({"running": true, "pending": [
            {"admission_id": "a", "status": "started", "text": "one"},
            {"admission_id": "b", "status": "queued", "text": "two"},
            {"admission_id": "c", "status": "queued", "text": "hidden", "display_kind": "hidden"},
        ]})));
        assert_eq!(
            live.queued,
            vec![Queued {
                admission_id: "b".into(),
                text: "two".into()
            }]
        );
        live.apply(&event(6, "message.complete", json!({"status": "complete"})));
        assert!(live.running, "the queued prompt runs next");
        live.apply(&event(
            7,
            "session.info",
            json!({"running": false, "pending": []}),
        ));
        assert!(!live.running);
    }

    #[test]
    fn questions_come_from_the_snapshot_and_events_and_settle() {
        let mut snap = snapshot();
        snap["info"] = json!({"cwd": "/work"});
        snap["prompts"] = json!([{"kind": "approval", "prompt_id": "a", "execution_generation": 2, "command": "rm -rf x",
                                  "description": "recursive delete", "choices": ["once", "deny", "session"]}]);
        let mut live = Live::from_snapshot(&snap).unwrap();
        assert!(live.waiting());
        assert_eq!(live.cwd, "/work");
        assert!(live.prompts[0].reviewable() && live.prompts[0].offers("deny"));
        let clarify = json!({"kind": "clarify", "prompt_id": "c", "execution_generation": 2, "question": "どれ？",
                             "choices": ["A (Recommended)", "B"], "multi_select": true});
        assert_eq!(
            live.apply(&event(5, "clarify.request", clarify.clone())),
            Change::Updated
        );
        live.apply(&event(6, "clarify.request", clarify));
        assert_eq!(live.prompts.len(), 2, "the same question once");
        assert!(live.prompts[1].multi_select);
        assert_eq!(
            live.apply(&event(7, "approval.settled", json!({"prompt_id": "a"}))),
            Change::Updated
        );
        assert_eq!(
            live.apply(&event(8, "approval.settled", json!({"prompt_id": "a"}))),
            Change::Ignored
        );
        live.apply(&event(9, "message.complete", json!({"status": "complete"})));
        assert!(!live.waiting());
    }

    #[test]
    fn an_edit_is_shown_as_marked_lines_and_nothing_is_allowed_unseen() {
        let edit = json!({"kind": "approval", "prompt_id": "a", "execution_generation": 0, "choices": ["once", "deny"],
                          "edit": {"path": "a.txt", "old_text": "x\ny", "new_text": "z"}});
        let prompt = Prompt::from_value(&edit).unwrap();
        assert_eq!(
            (prompt.diff.as_str(), prompt.path.as_str()),
            ("- x\n- y\n+ z", "a.txt")
        );
        assert!(prompt.reviewable());
        let blind = json!({"kind": "approval", "prompt_id": "a", "execution_generation": 0, "choices": ["once", "deny"]});
        assert!(!Prompt::from_value(&blind).unwrap().reviewable());
        assert!(Prompt::from_value(&json!({"kind": "approval", "prompt_id": "a"})).is_none());
    }

    #[test]
    fn the_turn_keeps_its_reasoning_and_tool_calls() {
        let mut live = Live::from_snapshot(&snapshot()).unwrap();
        live.apply(&event(5, "message.start", json!({})));
        live.apply(&event(6, "reasoning.delta", json!({"text": "考える"})));
        live.apply(&event(7, "reasoning.available", json!({"text": "全文"})));
        live.apply(&event(8, "tool.start", json!({"tool_id": "t", "name": "write_file", "context": "a.rs", "args": {"path": "a.rs"}})));
        live.apply(&event(
            9,
            "tool.start",
            json!({"tool_id": "u", "name": "terminal", "context": "ls"}),
        ));
        live.apply(&event(
            10,
            "tool.complete",
            json!({"tool_id": "u", "name": "terminal", "result": {"error": "no"}}),
        ));
        live.apply(&event(
            11,
            "tool.complete",
            json!({"tool_id": "t", "name": "write_file", "summary": "wrote"}),
        ));
        assert_eq!(live.work.thinking, "考える", "streamed once");
        let calls = &live.work.calls;
        assert_eq!(
            (calls[0].output.as_str(), calls[0].failed, calls[1].failed),
            ("wrote", false, true)
        );
        assert_eq!(live.work.changed_files(), vec!["a.rs"]);
        // The next response's reasoning is kept too, apart from the first's.
        live.apply(&event(
            12,
            "reasoning.available",
            json!({"text": "次の考え"}),
        ));
        assert_eq!(live.work.thinking, "考える\n\n次の考え");
        live.apply(&event(13, "message.start", json!({})));
        assert!(live.work.is_empty());
    }

    #[test]
    fn a_reattached_response_keeps_its_reasoning_state() {
        let mut live = Live::from_snapshot(&snapshot()).unwrap();
        live.apply(&event(5, "message.start", json!({})));
        live.apply(&event(6, "reasoning.delta", json!({"text": "考える"})));
        let mut snap = snapshot();
        snap["running"] = json!(true);
        snap["execution_generation"] = json!(live.execution_generation);
        let mut again = Live::from_snapshot(&snap).unwrap();
        again.keep_turn(live);
        // The whole of the reasoning arrives after the reattach: it is what was streamed already.
        again.apply(&event(7, "reasoning.available", json!({"text": "全文"})));
        assert_eq!(again.work.thinking, "考える", "not added twice");
    }

    #[test]
    fn a_stream_joined_midway_is_marked_partial() {
        let mut live = Live::from_snapshot(&snapshot()).unwrap();
        live.apply(&event(
            5,
            "message.delta",
            json!({"text": "rest", "segment": 0, "offset": 120}),
        ));
        assert!(live.partial);
        live.apply(&event(6, "message.start", json!({})));
        live.apply(&event(
            7,
            "message.delta",
            json!({"text": "from the start", "segment": 0, "offset": 0}),
        ));
        assert!(!live.partial);
    }

    #[test]
    fn failures_are_kept_and_an_earlier_turn_carries_over() {
        let mut live = Live::from_snapshot(&snapshot()).unwrap();
        live.apply(&event(
            5,
            "message.complete",
            json!({"status": "error", "error": "overloaded"}),
        ));
        assert_eq!(live.error.as_deref(), Some("overloaded"));
        live.apply(&event(6, "error", json!({"message": "boom"})));
        assert_eq!(live.error.as_deref(), Some("boom"));

        live.apply(&event(7, "message.start", json!({})));
        live.apply(&event(8, "message.delta", json!({"text": "half"})));
        let mut snap = snapshot();
        snap["running"] = json!(true);
        snap["execution_generation"] = json!(live.execution_generation);
        let mut again = Live::from_snapshot(&snap).unwrap();
        again.keep_turn(live.clone());
        assert_eq!(again.stream, "half");
        assert!(!again.partial);
        // The server went on while not heard: what is missing is marked.
        let mut moved = snap.clone();
        moved["last_sequence"] = json!(12);
        let mut after = Live::from_snapshot(&moved).unwrap();
        after.keep_turn(live.clone());
        assert_eq!(
            (after.stream.as_str(), after.partial),
            ("half\n\n…\n\n", true)
        );
        let mut later = Live::from_snapshot(&snapshot()).unwrap();
        later.keep_turn(live);
        assert_eq!(later.stream, "", "not running any more");
        assert!(Live::from_snapshot(&json!({"session_id": "s"})).is_none());
    }

    #[test]
    fn model_effort_directory_subagents_and_todos_follow_the_events() {
        let snap = json!({"session_id": "s", "subscription_id": "sub", "replay_epoch": "e", "last_sequence": 4,
            "execution_generation": 1, "running": true, "info": {"model": "anthropic/claude-sonnet-4-6", "reasoning_effort": "medium", "cwd": "/work/alpha", "branch": "main"},
            "todo_state": {"todos": [{"content": "Build APK", "status": "pending"}]}});
        let mut live = Live::from_snapshot(&snap).unwrap();
        assert_eq!(
            (
                live.model.as_str(),
                live.effort.as_str(),
                live.cwd.as_str(),
                live.branch.as_str()
            ),
            (
                "anthropic/claude-sonnet-4-6",
                "medium",
                "/work/alpha",
                "main"
            )
        );
        assert_eq!(live.todos.len(), 1);
        live.apply(&event(5, "session.info", json!({"model": "gpt-5.4", "cwd": "/work/beta", "branch": "dev", "project": {"name": "Beta"}})));
        assert_eq!(live.model, "gpt-5.4");
        assert_eq!(
            live.effort, "medium",
            "an info event without an effort leaves it"
        );
        assert_eq!(
            (live.project.as_str(), live.branch.as_str()),
            ("Beta", "dev")
        );
        assert_eq!(
            crate::controls::cwd_label(&live.project, &live.cwd, &live.branch),
            "Beta@dev"
        );
        live.apply(&event(6, "message.start", json!({})));
        live.apply(&event(
            7,
            "tool.start",
            json!({"tool_id": "d", "name": "delegate_task", "context": "tests"}),
        ));
        live.apply(&event(
            8,
            "subagent.start",
            json!({"subagent_id": "s", "goal": "Run tests"}),
        ));
        live.apply(&event(
            9,
            "subagent.complete",
            json!({"subagent_id": "s", "status": "ok", "summary": "passed"}),
        ));
        assert_eq!(live.work.subagents.len(), 1);
        assert!(live.work.subagents[0].done && !live.work.subagents[0].failed);
        assert_eq!(live.work.subagents[0].call_id, "d");
        live.apply(&event(10, "todo.updated", json!({"todos": [{"content": "Build APK", "status": "completed"}, {"content": "Write tests", "status": "in_progress"}]})));
        assert_eq!(
            transcript::todo_title(&live.todos, true),
            "TODO // 1/2 完了 ▴"
        );
        // A snapshot from before that event does not wipe the newer list.
        let mut older = Live::from_snapshot(&snap).unwrap();
        older.keep_turn(live);
        assert_eq!(older.todos.len(), 2);
        assert_eq!(
            older.model, "anthropic/claude-sonnet-4-6",
            "the snapshot's model stands"
        );
    }

    #[test]
    fn a_new_epoch_forgets_the_old_todo_sequence() {
        let mut live = Live::from_snapshot(&snapshot()).unwrap();
        live.apply(&event(
            5,
            "todo.updated",
            json!({"todos": [{"content": "old", "status": "pending"}]}),
        ));
        assert_eq!(live.todo_seq, 5);
        let mut other = event(1, "message.delta", json!({"text": "x"}));
        other.replay_epoch = "next".into();
        assert_eq!(live.apply(&other), Change::Resync);
        assert_eq!(live.todo_seq, -1);
        let mut snap = snapshot();
        snap["replay_epoch"] = json!("next");
        snap["last_sequence"] = json!(1);
        snap["todo_state"] = json!({"todos": [{"content": "new", "status": "completed"}]});
        let mut again = Live::from_snapshot(&snap).unwrap();
        again.keep_turn(live);
        assert_eq!(again.todos[0].text, "new");
    }

    #[test]
    fn a_different_directory_does_not_keep_the_old_branch() {
        let mut earlier = Live::from_snapshot(
            &json!({"session_id": "s", "subscription_id": "sub", "replay_epoch": "e",
            "info": {"cwd": "/work/alpha", "branch": "main", "project": {"name": "Alpha"}}}),
        )
        .unwrap();
        earlier.project = "Alpha".into();
        let mut moved = Live::from_snapshot(
            &json!({"session_id": "s", "subscription_id": "sub", "replay_epoch": "e",
            "info": {"cwd": "/work/beta"}}),
        )
        .unwrap();
        moved.keep_turn(earlier);
        assert_eq!(moved.cwd, "/work/beta");
        assert!(moved.branch.is_empty() && moved.project.is_empty());
    }
}
