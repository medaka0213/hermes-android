//! The conversation the client is attached to: what `session.resume` or `session.create` said
//! about it, kept current by the events that follow.
//!
//! Only the turn in progress is held here (the reply being streamed, the running tool, the queued
//! prompts). Finished rows come from `session.transcript` ([`crate::transcript`]).

use serde_json::Value;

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
        let text = |key: &str| params.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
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
    /// A question or an approval waits for an answer.
    pub waiting: bool,
    /// Oldest first.
    pub queued: Vec<Queued>,
    /// The reply being streamed. Segments (commentary between tool calls) are a blank line apart.
    pub stream: String,
    /// The stream began before this attach: what came before it is not here.
    pub partial: bool,
    segment: Option<i64>,
    /// The tool running now.
    pub tool: Option<String>,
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
        .map(|row| Queued { admission_id: text(row, "admission_id").into(), text: text(row, "text").into() })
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
        let running = snapshot.get("running").and_then(Value::as_bool).unwrap_or(false);
        Some(Self {
            session_id: session_id.into(),
            subscription_id: subscription_id.into(),
            replay_epoch: text(snapshot, "replay_epoch").into(),
            last_sequence: number("last_sequence"),
            execution_generation: number("execution_generation").max(0),
            running: running || !queued.is_empty(),
            waiting: snapshot.get("prompts").and_then(Value::as_array).is_some_and(|p| !p.is_empty()),
            queued,
            ..Self::default()
        })
    }

    /// Takes the turn in progress over from an earlier attach of the same conversation, which may
    /// have streamed text a new snapshot does not carry. When the server went on in between, what
    /// was missed is marked: it comes with the stored reply.
    pub fn keep_turn(&mut self, earlier: Live) {
        if self.running && earlier.running && earlier.execution_generation == self.execution_generation {
            let missed = earlier.replay_epoch != self.replay_epoch || earlier.last_sequence < self.last_sequence;
            self.stream = earlier.stream;
            self.segment = earlier.segment;
            self.tool = earlier.tool;
            self.status = earlier.status;
            self.partial = earlier.partial || missed;
            if missed && !self.stream.is_empty() && !self.stream.ends_with(GAP) {
                self.stream.push_str(GAP);
            }
        }
        if self.title.is_none() {
            self.title = earlier.title;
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
                self.replay_epoch = event.replay_epoch.clone();
                self.last_sequence = seq;
                return Change::Resync;
            }
        }
        if let Some(generation) = event.execution_generation {
            self.execution_generation = generation;
        }
        let payload = &event.payload;
        match event.kind.as_str() {
            "message.start" => {
                self.running = true;
                self.stream.clear();
                self.partial = false;
                self.segment = None;
                self.tool = None;
                self.status.clear();
                self.error = None;
                Change::Started
            }
            "message.delta" => {
                let Some(delta) = payload.get("text").and_then(Value::as_str) else { return Change::Ignored };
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
                self.running = !self.queued.is_empty();
                self.tool = None;
                self.status.clear();
                if text(payload, "status") == "error" {
                    let reason = [text(payload, "error"), text(payload, "failure_reason"), text(payload, "text")]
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
                self.error = Some(if message.is_empty() { "Gateway でエラーが起きました".into() } else { message.into() });
                Change::Updated
            }
            "tool.start" => {
                let name = text(payload, "name");
                let context = text(payload, "context");
                self.tool = Some(if context.is_empty() { name.to_string() } else { format!("{name}: {context}") });
                Change::Updated
            }
            "tool.complete" => {
                self.tool = None;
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
                if let Some(generation) = payload.get("execution_generation").and_then(Value::as_i64) {
                    self.execution_generation = generation;
                }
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
            "approval.request" | "clarify.request" | "approval.settled" | "clarify.settled" => Change::Resync,
            _ => Change::Ignored,
        }
    }

    fn append(&mut self, segment: Option<i64>, delta: &str) -> Change {
        if delta.is_empty() {
            return Change::Ignored;
        }
        let mut added = String::new();
        if segment.is_some() && self.segment.is_some() && segment != self.segment && !self.stream.is_empty() {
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
        GatewayEvent { kind: kind.into(), session_id: "s".into(), payload, seq: Some(seq), replay_epoch: "e".into(), execution_generation: None }
    }

    #[test]
    fn a_turn_streams_in_segments_and_ends() {
        let mut live = Live::from_snapshot(&snapshot()).unwrap();
        assert!(!live.running);
        assert_eq!(live.apply(&event(5, "message.start", json!({}))), Change::Started);
        assert!(live.running);
        assert_eq!(live.apply(&event(6, "thinking.delta", json!({"text": "…"}))), Change::Updated);
        assert_eq!(live.apply(&event(7, "message.delta", json!({"text": "調べます", "segment": 0}))), Change::Streamed("調べます".into()));
        live.apply(&event(8, "tool.start", json!({"name": "terminal", "context": "ls"})));
        assert_eq!(live.tool.as_deref(), Some("terminal: ls"));
        live.apply(&event(9, "tool.complete", json!({})));
        assert_eq!(live.apply(&event(10, "message.delta", json!({"text": "完了", "segment": 1}))), Change::Streamed("\n\n完了".into()));
        assert_eq!(live.stream, "調べます\n\n完了");
        assert_eq!(live.apply(&event(11, "message.complete", json!({"status": "complete"}))), Change::Finished);
        assert!(!live.running);
        assert_eq!(live.error, None);
    }

    #[test]
    fn replayed_and_foreign_events_are_ignored_and_gaps_resync() {
        let mut live = Live::from_snapshot(&snapshot()).unwrap();
        assert_eq!(live.apply(&event(4, "message.delta", json!({"text": "old"}))), Change::Ignored);
        live.apply(&event(5, "message.delta", json!({"text": "a"})));
        assert_eq!(live.apply(&event(5, "message.delta", json!({"text": "a"}))), Change::Ignored);
        assert_eq!(live.stream, "a");
        let mut other = event(9, "message.delta", json!({"text": "x"}));
        other.session_id = "t".into();
        assert_eq!(live.apply(&other), Change::Ignored);
        assert_eq!(live.apply(&event(6, "session.replay_gap", Value::Null)), Change::Resync);
        let mut epoch = event(1, "message.delta", json!({"text": "y"}));
        epoch.replay_epoch = "f".into();
        assert_eq!(live.apply(&epoch), Change::Resync);
        assert_eq!(live.apply(&event(10, "approval.request", json!({}))), Change::Resync, "the epoch changed");
    }

    #[test]
    fn queued_prompts_keep_the_conversation_running() {
        let mut live = Live::from_snapshot(&snapshot()).unwrap();
        live.apply(&event(5, "session.info", json!({"running": true, "pending": [
            {"admission_id": "a", "status": "started", "text": "one"},
            {"admission_id": "b", "status": "queued", "text": "two"},
            {"admission_id": "c", "status": "queued", "text": "hidden", "display_kind": "hidden"},
        ]})));
        assert_eq!(live.queued, vec![Queued { admission_id: "b".into(), text: "two".into() }]);
        live.apply(&event(6, "message.complete", json!({"status": "complete"})));
        assert!(live.running, "the queued prompt runs next");
        live.apply(&event(7, "session.info", json!({"running": false, "pending": []})));
        assert!(!live.running);
    }

    #[test]
    fn a_stream_joined_midway_is_marked_partial() {
        let mut live = Live::from_snapshot(&snapshot()).unwrap();
        live.apply(&event(5, "message.delta", json!({"text": "rest", "segment": 0, "offset": 120})));
        assert!(live.partial);
        live.apply(&event(6, "message.start", json!({})));
        live.apply(&event(7, "message.delta", json!({"text": "from the start", "segment": 0, "offset": 0})));
        assert!(!live.partial);
    }

    #[test]
    fn failures_are_kept_and_an_earlier_turn_carries_over() {
        let mut live = Live::from_snapshot(&snapshot()).unwrap();
        live.apply(&event(5, "message.complete", json!({"status": "error", "error": "overloaded"})));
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
        assert_eq!((after.stream.as_str(), after.partial), ("half\n\n…\n\n", true));
        let mut later = Live::from_snapshot(&snapshot()).unwrap();
        later.keep_turn(live);
        assert_eq!(later.stream, "", "not running any more");
        assert!(Live::from_snapshot(&json!({"session_id": "s"})).is_none());
    }
}
