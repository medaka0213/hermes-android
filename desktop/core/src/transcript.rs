//! `session.transcript` / `session.list` replies -> what the thread shows.
//!
//! Mirrors `Room.renderRows` in the Android client: tool rows collapse into the work of the reply that
//! follows them, and a page with no readable reply is not mistaken for an empty conversation.

use std::collections::HashMap;

use serde_json::Value;

/// Rows per read. Small pages keep the first screen fast on slow links (same as Android).
pub const PAGE_ROWS: u64 = 8;
/// Extra automatic older reads past tool-only pages before a thread is shown.
pub const TOOL_ONLY_SKIPS: u32 = 2;
/// Older reads past long tool-call chains when the user asks for earlier messages.
pub const MANUAL_TOOL_SKIPS: u32 = 8;
/// Tool output kept per call. The rest is never held: a 20 KB log costs 4 KB until it is opened.
const OUTPUT_KEEP_BYTES: usize = 4096;
const ARGS_KEEP_BYTES: usize = 512;
/// The model's reasoning kept for one reply.
pub const THINKING_KEEP_BYTES: usize = 16_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
    Notice,
    Error,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToolCall {
    /// The call id that pairs the invocation (in the assistant row's `tool_calls`) with its result
    /// (the tool row's `tool_call_id`). Empty when the rows carry none.
    pub id: String,
    pub name: String,
    pub args: String,
    pub output: String,
    /// Size of the whole output on the server, before it was cut to `output`.
    pub output_bytes: usize,
    /// The file an editing tool was asked to change.
    pub path: String,
    pub failed: bool,
    /// Its result has come.
    pub done: bool,
    /// What a running call last reported (`tool.progress`).
    pub progress: String,
}

/// A subagent of a turn, as `subagent.*` events describe it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subagent {
    pub id: String,
    pub label: String,
    pub detail: String,
    /// The tool call it was spawned from, when one was running.
    pub call_id: String,
    pub failed: bool,
    pub done: bool,
}

/// One line of the conversation's todo list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoItem {
    pub text: String,
    pub done: bool,
    pub in_progress: bool,
}

/// What led to a reply: the model's reasoning, and the tool calls that ran, oldest first.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Work {
    pub thinking: String,
    pub calls: Vec<ToolCall>,
    pub subagents: Vec<Subagent>,
}

impl Work {
    pub fn is_empty(&self) -> bool {
        self.calls.is_empty() && self.thinking.is_empty() && self.subagents.is_empty()
    }

    /// Adds to the reasoning, up to [`THINKING_KEEP_BYTES`].
    pub fn think(&mut self, more: &str) {
        let room = THINKING_KEEP_BYTES.saturating_sub(self.thinking.len());
        self.thinking.push_str(truncate(more, room));
    }

    /// The files changed by the calls that finished without failing, each once, in the order
    /// first changed.
    pub fn changed_files(&self) -> Vec<&str> {
        let mut files: Vec<&str> = Vec::new();
        for call in self.calls.iter().filter(|c| c.done && !c.failed && !c.path.is_empty()) {
            if !files.contains(&call.path.as_str()) {
                files.push(&call.path);
            }
        }
        files
    }

    /// Puts `earlier` (from an older page) in front of this work. A call whose invocation ended the
    /// older page and whose result began this one becomes one call.
    pub fn prepend(&mut self, earlier: Work) {
        if !earlier.thinking.is_empty() {
            let later = std::mem::replace(&mut self.thinking, earlier.thinking);
            if !later.is_empty() {
                self.think("\n\n");
                self.think(&later);
            }
        }
        let mut calls = Vec::with_capacity(earlier.calls.len() + self.calls.len());
        for call in earlier.calls {
            match self.calls.iter_mut().find(|later| !call.id.is_empty() && later.id == call.id) {
                Some(later) => later.complete(call),
                None => calls.push(call),
            }
        }
        calls.append(&mut self.calls);
        self.calls = calls;
        let mut subagents = earlier.subagents;
        subagents.append(&mut self.subagents);
        self.subagents = subagents;
    }

    /// Adds a tool row's result to the call it answers, or as a call of its own.
    fn add_result(&mut self, result: ToolCall) {
        match self.calls.iter_mut().find(|call| !result.id.is_empty() && call.id == result.id) {
            Some(call) => {
                let invocation = std::mem::replace(call, result);
                call.complete(invocation);
            }
            None => self.calls.push(result),
        }
    }

    fn bytes(&self) -> usize {
        let calls = self.calls.iter().map(|c| c.name.len() + c.args.len() + c.output.len() + c.path.len() + c.progress.len() + 32).sum::<usize>();
        let agents = self.subagents.iter().map(|s| s.id.len() + s.label.len() + s.detail.len() + s.call_id.len() + 16).sum::<usize>();
        self.thinking.len() + calls + agents
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// The stored `row_id`; stable across pages, so it keys heights, parsed Markdown and expansion.
    pub key: i64,
    pub role: Role,
    pub text: String,
    pub work: Option<Work>,
    /// When it was said, in seconds since 1970; 0 when not known.
    pub at: f64,
}

impl Entry {
    pub fn bytes(&self) -> usize {
        self.text.len() + self.work.as_ref().map_or(0, Work::bytes) + 64
    }

    /// An assistant reply whose body is Markdown (user text is shown as written).
    pub fn is_markdown(&self) -> bool {
        self.role == Role::Assistant && !self.text.is_empty()
    }
}

/// One `session.transcript` reply. `M` is a reply body parsed by the front end's Markdown parser.
#[derive(Debug, Clone)]
pub struct Page<M = ()> {
    pub session_id: String,
    /// Oldest first.
    pub entries: Vec<Entry>,
    /// Tool work after the page's last reply: it belongs to a newer reply, or to a turn with none yet.
    pub trailing: Work,
    pub next_cursor: Option<String>,
    pub reset: bool,
    pub rows: usize,
    pub frame_bytes: usize,
    /// Parsed bodies of the page's assistant replies, done off the UI thread.
    pub markdown: Vec<(i64, M)>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionRow {
    pub id: String,
    pub title: String,
    pub preview: String,
    pub messages: u64,
    /// A turn is running, or waits for the reader.
    pub running: bool,
    /// Seconds since 1970 of the last activity; 0 when the row has none.
    pub last_active: f64,
    /// Kept at the top of the list.
    pub pinned: bool,
    pub cwd: String,
    pub model: String,
    pub source: String,
    pub cron_job_id: String,
    /// How the last reply began.
    pub last_reply: String,
}

/// The job a conversation id names, if it is a cron run's (see [`SessionRow::cron_job`]).
pub fn cron_job_of(id: &str) -> Option<&str> {
    let rest = id.strip_prefix("cron_")?;
    let digits = |part: &str, len: usize| part.len() == len && part.bytes().all(|b| b.is_ascii_digit());
    let (rest, time) = rest.rsplit_once('_')?;
    let (job, date) = rest.rsplit_once('_')?;
    (!job.is_empty() && digits(date, 8) && digits(time, 6)).then_some(job)
}

impl SessionRow {
    /// A job can be named explicitly even when the session id is opaque.
    pub fn cron_job(&self) -> Option<&str> {
        let job = self.cron_job_id.trim();
        if job.is_empty() { cron_job_of(&self.id) } else { Some(job) }
    }

    /// Keep runs with an unfamiliar timestamp under the unknown job.
    pub fn is_cron(&self) -> bool {
        self.source.trim().eq_ignore_ascii_case("cron") || self.id.starts_with("cron_") || !self.cron_job_id.trim().is_empty()
    }

    /// Whether what is listed about the conversation holds `query`, which is in lower case.
    pub fn matches(&self, query: &str) -> bool {
        [&self.title, &self.preview, &self.last_reply, &self.cwd, &self.model, &self.source]
            .iter()
            .any(|field| field.to_lowercase().contains(query))
    }
}

/// One scheduled job, as `cron.manage` lists it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CronJob {
    pub id: String,
    pub name: String,
    /// What the job asks of the agent, cut short by the Gateway.
    pub prompt: String,
    pub schedule: String,
    pub next_run: String,
    pub last_run: String,
    /// `ok`, `error` ...; empty before the first run.
    pub last_status: String,
    pub last_error: String,
    /// `scheduled`, `paused` ...
    pub state: String,
    pub enabled: bool,
}

impl CronJob {
    pub fn failed(&self) -> bool {
        !self.last_error.is_empty() || matches!(self.last_status.as_str(), "error" | "failed")
    }

    pub fn matches(&self, query: &str) -> bool {
        [&self.name, &self.prompt, &self.schedule, &self.id].iter().any(|field| field.to_lowercase().contains(query))
    }
}

/// Decodes a `cron.manage` list. `None` when it is not one (an error included).
pub fn cron_jobs(result: &Value) -> Option<Vec<CronJob>> {
    if result.get("success").and_then(Value::as_bool) == Some(false) || result.get("error").is_some_and(|e| !e.is_null()) {
        return None;
    }
    let jobs = result.get("jobs")?.as_array()?;
    Some(
        jobs.iter()
            .filter_map(|job| {
                let id = text(job, "job_id");
                (!id.is_empty()).then(|| CronJob {
                    name: text(job, "name"),
                    prompt: text(job, "prompt_preview"),
                    schedule: text(job, "schedule"),
                    next_run: text(job, "next_run_at"),
                    last_run: text(job, "last_run_at"),
                    last_status: text(job, "last_status"),
                    last_error: text(job, "last_error"),
                    state: text(job, "state"),
                    enabled: job.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                    id,
                })
            })
            .collect(),
    )
}

/// Decodes a job's run history (`GET /api/cron/jobs/{job}/runs`). Script-only outputs have no
/// conversation to open and are left out. `None` when the reply is not a run list.
pub fn cron_runs(result: &Value) -> Option<Vec<SessionRow>> {
    let runs = result.get("runs")?.as_array()?;
    Some(
        runs.iter()
            .filter_map(|row| {
                let id = [text(row, "session_id"), text(row, "id")].into_iter().find(|id| !id.is_empty())?;
                if is_cron_output(row, &id) {
                    return None;
                }
                Some(SessionRow {
                    title: text(row, "title"),
                    preview: text(row, "preview"),
                    messages: row.get("message_count").and_then(Value::as_u64).unwrap_or(0),
                    running: row
                        .get("running")
                        .and_then(Value::as_bool)
                        .or_else(|| row.get("is_active").and_then(Value::as_bool))
                        .unwrap_or(false),
                    last_active: ["last_active_at", "last_active", "started_at"]
                        .iter()
                        .find_map(|key| row.get(key).and_then(Value::as_f64))
                        .unwrap_or(0.0),
                    pinned: row.get("pinned").and_then(Value::as_bool).unwrap_or(false),
                    cwd: text(row, "cwd"),
                    model: text(row, "model"),
                    source: text(row, "source"),
                    cron_job_id: text(row, "cron_job_id"),
                    last_reply: text(row, "last_reply"),
                    id,
                })
            })
            .collect(),
    )
}

/// What a resident conversation is doing now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Activity {
    #[default]
    Idle,
    Working,
    /// A question or an approval holds its turn.
    Waiting,
}

/// Decodes a `session.active_list` result. `None` when it is not one.
pub fn activities(result: &Value) -> Option<HashMap<String, Activity>> {
    let rows = result.get("sessions")?.as_array()?;
    Some(
        rows.iter()
            .filter_map(|row| {
                let activity = match text(row, "status").as_str() {
                    "waiting" => Activity::Waiting,
                    "working" | "starting" => Activity::Working,
                    _ => Activity::Idle,
                };
                Some((text(row, "id"), activity)).filter(|(id, _)| !id.is_empty())
            })
            .collect(),
    )
}

fn text(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

/// Cuts at a character boundary at most `max` bytes in.
/// The image a line of a reply names, when it is a `MEDIA:` line: an absolute path on the
/// Gateway's machine to a picture. Links and other files are not ones.
fn media_line(line: &str) -> Option<&str> {
    let path = line.trim_end_matches('\r').strip_prefix("MEDIA:")?;
    // The Gateway's own MEDIA tags allow whitespace after the colon; replies from other
    // agents commonly use `MEDIA: /path`, so accept both that and the glued form.
    let path = path.trim_start_matches([' ', '\t']);
    let drive = path.as_bytes().get(1) == Some(&b':') && path.as_bytes().first().is_some_and(u8::is_ascii_alphabetic);
    let absolute = path.starts_with('/') || (drive && matches!(path.as_bytes().get(2), Some(b'\\' | b'/')));
    let picture = [".png", ".jpg", ".jpeg", ".webp", ".gif"].iter().any(|kind| {
        path.len() > kind.len() && path.as_bytes()[path.len() - kind.len()..].eq_ignore_ascii_case(kind.as_bytes())
    });
    (absolute && picture && path.len() <= 1024 && !path.chars().any(char::is_control)).then_some(path)
}

/// The images a reply names, in order.
pub fn media(text: &str) -> Vec<&str> {
    text.split('\n').filter_map(media_line).collect()
}

/// The file's name, of a path written with either separator.
pub fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// A reply as it is shown: each `MEDIA:` line says which image it is instead of where.
pub fn without_media(text: &str) -> std::borrow::Cow<'_, str> {
    if media(text).is_empty() {
        return text.into();
    }
    let lines = text.split('\n').map(|line| match media_line(line) {
        // In a code span, so that the name's marks are not Markdown's.
        Some(path) => format!("［画像: `{}`］", file_name(path).replace('`', "'")),
        None => line.to_string(),
    });
    lines.collect::<Vec<_>>().join("\n").into()
}

pub fn truncate(value: &str, max: usize) -> &str {
    if value.len() <= max {
        return value;
    }
    let mut end = max;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

/// What was said, without what the gateway adds below it about the files it names. Only a message
/// that names something with `@` gets that: any other is kept as it was typed.
fn said(text: String) -> String {
    let added = ["\n\n--- Context Warnings ---\n", "\n\n--- Attached Context ---\n"];
    match added.iter().filter_map(|mark| text.find(mark)).min() {
        Some(at) if names_context(&text[..at]) => text[..at].to_string(),
        _ => text,
    }
}

/// Whether the gateway looks something up for this message.
fn names_context(said: &str) -> bool {
    let kinds = ["file:", "folder:", "url:", "git:", "diff", "staged"];
    said.match_indices('@').any(|(at, _)| kinds.iter().any(|kind| said[at + 1..].starts_with(kind)))
}

fn body(row: &Value) -> String {
    let direct = text(row, "text");
    if !direct.is_empty() {
        return direct;
    }
    match row.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

impl ToolCall {
    /// Fills in from `other`, the same call seen from its other row, what this one lacks.
    fn complete(&mut self, other: ToolCall) {
        if self.name.is_empty() || self.name == "tool" {
            self.name = other.name;
        }
        if self.args.is_empty() {
            self.args = other.args;
        }
        if self.output.is_empty() && self.output_bytes == 0 {
            self.output = other.output;
            self.output_bytes = other.output_bytes;
        }
        if self.path.is_empty() {
            self.path = other.path;
        }
        self.failed |= other.failed;
        self.done |= other.done;
    }
}

/// Whether a tool's own result says it failed: an `error`, or `success: false`.
pub fn failed_result(result: &Value) -> bool {
    let error = result.get("error").is_some_and(|e| !e.is_null() && e.as_str() != Some(""));
    error || result.get("success").and_then(Value::as_bool) == Some(false)
}

/// The file an editing tool changes: from its arguments, or else from the diff it showed.
pub fn changed_path(name: &str, args: Option<&Value>, diff: &str) -> String {
    let name = name.to_ascii_lowercase();
    let edits = ["write", "edit", "patch", "create_file", "delete_file", "replace"].iter().any(|w| name.contains(w));
    let parsed = match args {
        Some(Value::String(raw)) => serde_json::from_str(raw).ok(),
        other => other.cloned(),
    };
    if let Some(args) = parsed.filter(|_| edits) {
        for key in ["path", "file_path", "target_file", "filename"] {
            let path = text(&args, key);
            if !path.is_empty() {
                return path;
            }
        }
    }
    diff.lines()
        .find_map(|line| line.strip_prefix("+++ b/").or_else(|| line.strip_prefix("+++ ").filter(|p| !p.contains("/dev/null"))))
        .map(|p| p.trim().to_string())
        .unwrap_or_default()
}

/// One line, cut to `max` characters, for a tool or subagent row.
fn clip(value: &str, max: usize) -> String {
    let clean = value.replace(['\n', '\r'], " ");
    let clean = clean.trim();
    if clean.chars().count() <= max {
        return clean.to_string();
    }
    let end = clean.char_indices().nth(max.saturating_sub(1)).map(|(i, _)| i).unwrap_or(0);
    format!("{}…", &clean[..end])
}

fn field<'a>(value: &'a Value, keys: &[&str]) -> &'a str {
    keys.iter().find_map(|key| value.get(*key).and_then(Value::as_str).filter(|s| !s.is_empty())).unwrap_or_default()
}

/// Records a `tool.progress` event on the call it names, adding the call when its start was missed.
pub fn note_progress(work: &mut Work, payload: &Value) {
    if !payload.is_object() {
        return;
    }
    let id = text(payload, "tool_id");
    let name = text(payload, "name");
    if id.is_empty() && name.is_empty() {
        return;
    }
    let found = if !id.is_empty() {
        work.calls.iter().position(|call| call.id == id)
    } else {
        work.calls.iter().rposition(|call| !call.done && call.name == name)
    };
    let at = match found {
        Some(at) => at,
        None => {
            let name = if name.is_empty() { "tool".into() } else { name };
            work.calls.push(ToolCall { id, name, ..ToolCall::default() });
            work.calls.len() - 1
        }
    };
    let message = text(payload, "message");
    let progress = if !message.is_empty() {
        clip(&message, 120)
    } else if payload.get("percent").is_some_and(|p| !p.is_null()) {
        format!("{}%", payload.get("percent").and_then(Value::as_f64).unwrap_or(0.0).round())
    } else {
        String::new()
    };
    if !progress.is_empty() {
        work.calls[at].progress = progress;
    }
}

/// The newest delegation, else the newest call still running: a subagent event names no call.
fn spawning_call(work: &Work) -> String {
    let mut running = String::new();
    for call in work.calls.iter().rev() {
        if call.id.is_empty() {
            continue;
        }
        if call.name.contains("delegate") {
            return call.id.clone();
        }
        if running.is_empty() && !call.done {
            running = call.id.clone();
        }
    }
    running
}

/// Applies one `subagent.start`, `subagent.tool`, `subagent.progress`, `subagent.thinking` or
/// `subagent.complete` payload.
pub fn on_subagent(work: &mut Work, kind: &str, payload: &Value) {
    if !payload.is_object() {
        return;
    }
    let mut id = field(payload, &["subagent_id", "id", "task_id"]).to_string();
    if id.is_empty() {
        if let Some(index) = payload.get("task_index").and_then(Value::as_i64) {
            id = format!("task:{index}");
        }
    }
    let label = field(payload, &["goal", "name", "role"]);
    let at = work.subagents.iter().position(|agent| !id.is_empty() && agent.id == id);
    let at = match at {
        Some(at) => {
            if !label.is_empty() {
                work.subagents[at].label = clip(label, 60);
            }
            at
        }
        None => {
            let label = if label.is_empty() { "Subagent".into() } else { clip(label, 60) };
            let call_id = spawning_call(work);
            work.subagents.push(Subagent { id, label, detail: String::new(), call_id, failed: false, done: false });
            work.subagents.len() - 1
        }
    };
    let step = &mut work.subagents[at];
    match kind {
        "subagent.complete" => {
            let status = text(payload, "status");
            step.failed = payload.get("failed").and_then(Value::as_bool) == Some(true)
                || matches!(status.as_str(), "failed" | "error" | "timeout" | "interrupted");
            step.done = true;
            let summary = text(payload, "summary");
            if !summary.is_empty() {
                step.detail = clip(&summary, 120);
            }
        }
        "subagent.tool" => {
            let name = field(payload, &["tool_name", "tool", "name"]);
            if !name.is_empty() {
                step.detail = name.to_string();
            }
        }
        "subagent.progress" | "subagent.thinking" => {
            let message = field(payload, &["message", "text"]);
            if !message.is_empty() {
                step.detail = clip(message, 100);
            }
        }
        _ => {
            step.done = false;
            step.failed = false;
        }
    }
}

/// Files each subagent under the call it belongs to, so a stored reply can show it.
pub fn file_subagents(work: &Work) -> Vec<(String, Subagent)> {
    let mut out = Vec::new();
    for agent in &work.subagents {
        let mut call = agent.call_id.clone();
        if call.is_empty() {
            call = work.calls.iter().rev().find(|call| !call.id.is_empty()).map(|call| call.id.clone()).unwrap_or_default();
        }
        if !call.is_empty() {
            out.push((call, agent.clone()));
        }
    }
    out
}

/// Puts subagents seen live onto the calls of a stored reply.
pub fn restore_subagents(work: &mut Work, filed: &HashMap<String, Vec<Subagent>>) {
    let ids: Vec<String> = work.calls.iter().filter(|call| !call.id.is_empty()).map(|call| call.id.clone()).collect();
    for id in ids {
        let Some(agents) = filed.get(&id) else { continue };
        for agent in agents {
            if !work.subagents.contains(agent) {
                work.subagents.push(agent.clone());
            }
        }
    }
}

/// Todos from a `todo.updated` payload, a tool result, or a snapshot's `todo_state`.
pub fn parse_todos(value: Option<&Value>) -> Vec<TodoItem> {
    let Some(items) = value.and_then(Value::as_array) else { return Vec::new() };
    let mut out = Vec::new();
    for item in items {
        let label = field(item, &["content", "title", "text"]);
        if label.is_empty() {
            continue;
        }
        let status = text(item, "status").to_ascii_lowercase();
        let done = status == "completed" || status == "done" || item.get("done").and_then(Value::as_bool) == Some(true);
        let in_progress = status == "in_progress" || status == "running";
        out.push(TodoItem { text: label.to_string(), done, in_progress });
    }
    out
}

/// The todo card's heading, open or closed.
pub fn todo_title(items: &[TodoItem], open: bool) -> String {
    let done = items.iter().filter(|item| item.done).count();
    format!("TODO // {done}/{} 完了 {}", items.len(), if open { "▴" } else { "▾" })
}

/// One todo row: done, in progress, or waiting.
pub fn todo_line(item: &TodoItem) -> String {
    let mark = if item.done { "☑" } else if item.in_progress { "▸" } else { "☐" };
    format!("{mark} {}", item.text)
}

/// Arguments as one line: an object as compact JSON, anything else as written.
fn args_text(value: Option<&Value>) -> String {
    let text = match value {
        Some(Value::Object(map)) if !map.is_empty() => Value::Object(map.clone()).to_string(),
        // `function.arguments` is JSON in a string.
        Some(Value::String(raw)) => match serde_json::from_str::<Value>(raw) {
            Ok(Value::Object(map)) if map.is_empty() => String::new(),
            Ok(parsed @ Value::Object(_)) => parsed.to_string(),
            _ => raw.trim().to_string(),
        },
        _ => String::new(),
    };
    truncate(&text, ARGS_KEEP_BYTES).to_string()
}

/// A tool row: the result of one call.
fn tool_call(row: &Value) -> ToolCall {
    let output = body(row);
    let args = [args_text(row.get("args")), args_text(row.get("arguments"))].into_iter().find(|a| !a.is_empty());
    // Stored rows name the tool in `name`; imported and older rows in `tool_name` (as Android reads them).
    let name = [text(row, "name"), text(row, "tool_name")].into_iter().find(|n| !n.is_empty());
    let name = name.unwrap_or_else(|| "tool".into());
    let result = serde_json::from_str::<Value>(&output).ok();
    let failed = row.get("is_error").and_then(Value::as_bool) == Some(true)
        || text(row, "status") == "error"
        || result.as_ref().is_some_and(failed_result);
    let path = changed_path(&name, row.get("args").or_else(|| row.get("arguments")), &text(row, "inline_diff"));
    ToolCall {
        id: text(row, "tool_call_id"),
        name,
        args: args.unwrap_or_default(),
        output_bytes: output.len(),
        output: truncate(&output, OUTPUT_KEEP_BYTES).to_string(),
        path,
        failed,
        done: true,
        progress: String::new(),
    }
}

/// The calls a row made (`tool_calls`, as Android's `TurnWork.addToolCalls` reads them): names and
/// arguments, whose results come in the tool rows after it.
fn invocations(row: &Value) -> Vec<ToolCall> {
    let Some(calls) = row.get("tool_calls").and_then(Value::as_array) else { return Vec::new() };
    calls
        .iter()
        .filter_map(|call| {
            let function = call.get("function");
            let name = function.map_or_else(|| text(call, "name"), |f| text(f, "name"));
            let args = function.and_then(|f| f.get("arguments")).or_else(|| call.get("arguments"));
            let path = changed_path(&name, args, "");
            (!name.is_empty()).then(|| ToolCall { id: text(call, "id"), args: args_text(args), name, path, ..ToolCall::default() })
        })
        .collect()
}

/// A key for a row with no `row_id` (not expected from a stored read, but never collide with one).
/// Always in `-2^61..=-1`: below that are the keys of rows the client makes up (see [`synthetic`]).
fn fallback_key(role: &str, body: &str, index: usize) -> i64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (role, body, index).hash(&mut h);
    -((h.finish() >> 3) as i64) - 1
}

/// A row the client made up to hold tool work with no reply of its own; no stored row has its key.
pub fn synthetic(key: i64) -> bool {
    key < -(1i64 << 61)
}

/// Turns one page of rows (oldest first) into entries.
pub fn entries(rows: &[Value]) -> (Vec<Entry>, Work) {
    let mut out = Vec::new();
    let mut pending = Work::default();
    for (index, row) in rows.iter().enumerate() {
        let role = text(row, "role");
        let kind = text(row, "display_kind");
        if kind == "hidden" {
            continue;
        }
        if role == "tool" {
            pending.add_result(tool_call(row));
            continue;
        }
        // Reasoning belongs to the reply in the same row, or, where that row only calls tools, to
        // the next one.
        if role == "assistant" {
            let reasoning = ["reasoning", "reasoning_content", "thinking"].into_iter().map(|k| text(row, k)).find(|t| !t.trim().is_empty());
            if let Some(reasoning) = reasoning {
                if !pending.thinking.is_empty() {
                    pending.think("\n\n");
                }
                pending.think(reasoning.trim());
            }
        }
        // Calls run after the row that made them: their work belongs to the next reply.
        let made = invocations(row);
        let key = row.get("row_id").and_then(Value::as_i64);
        let at = row.get("timestamp").and_then(Value::as_f64).unwrap_or(0.0);
        if text(row, "row_kind") == "compaction" {
            let n = row.get("compacted_messages").and_then(Value::as_u64);
            let note = match n {
                Some(n) => format!("ここより前の {n} 件は要約されています"),
                None => "ここより前の会話は要約されています".to_string(),
            };
            out.push(Entry { key: key.unwrap_or_else(|| fallback_key("compaction", &note, index)), role: Role::Notice, text: note, work: None, at });
            continue;
        }
        if role != "user" && role != "assistant" && role != "error" {
            continue;
        }
        let body = if role == "user" { said(body(row)) } else { body(row) };
        if body.trim().is_empty() {
            pending.calls.extend(made);
            continue;
        }
        let alert = if role == "error" || kind == "error" {
            Some(Role::Error)
        } else if role != "user"
            && (kind == "interrupted" || kind == "recovery" || body.trim_start().starts_with("This turn did not complete."))
        {
            Some(Role::Notice)
        } else {
            None
        };
        let role_kind = match (role.as_str(), alert) {
            ("user", _) => Role::User,
            (_, Some(alert)) => alert,
            _ => Role::Assistant,
        };
        let work = if role_kind == Role::Assistant && !pending.is_empty() {
            Some(std::mem::take(&mut pending))
        } else {
            if role_kind == Role::User {
                pending = Work::default();
            }
            None
        };
        let key = key.unwrap_or_else(|| fallback_key(&role, &body, index));
        out.push(Entry { key, role: role_kind, text: body, work, at });
        pending.calls.extend(made);
    }
    (out, pending)
}

/// Decodes a `session.transcript` result, parsing each assistant reply with `parse`. `None`
/// when it is not one.
pub fn page<M>(result: &Value, frame_bytes: usize, parse: impl Fn(&str) -> M) -> Option<Page<M>> {
    let rows = result.get("rows")?.as_array()?;
    let session_id = text(result, "session_id");
    if session_id.is_empty() {
        return None;
    }
    let (entries, trailing) = entries(rows);
    let markdown = entries.iter().filter(|e| e.is_markdown()).map(|e| (e.key, parse(&e.text))).collect();
    let next_cursor = result.get("next_cursor").and_then(Value::as_str).filter(|c| !c.is_empty()).map(str::to_string);
    Some(Page {
        session_id,
        entries,
        trailing,
        next_cursor,
        reset: result.get("reset").and_then(Value::as_bool).unwrap_or(false),
        rows: rows.len(),
        frame_bytes,
        markdown,
    })
}

/// Where in `text` the web addresses are, without the punctuation of the sentence they are in.
pub fn web_links(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find("http").map(|i| from + i) {
        from = at + 4;
        let rest = &text[at..];
        let Some(host) = rest.strip_prefix("https://").or_else(|| rest.strip_prefix("http://")) else { continue };
        let inside_word = text[..at].chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric());
        if inside_word || !host.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '[') {
            continue;
        }
        // Japanese follows an address with nothing between them.
        let end = rest.find(|c: char| !c.is_ascii_graphic() || "<>\"`|\\^{}".contains(c)).unwrap_or(rest.len());
        let mut link = &rest[..end];
        while let Some(last) = link.chars().next_back() {
            let count = |c: char| link.matches(c).count();
            let closes = match last {
                ')' => count(')') > count('('),
                ']' => count(']') > count('['),
                _ => ".,;:!?'*_~".contains(last),
            };
            if !closes {
                break;
            }
            link = &link[..link.len() - 1];
        }
        found.push(at..at + link.len());
        from = at + link.len();
    }
    found
}

/// Decodes a `session.list` result. `None` when it is not one: an empty list is `{"sessions": []}`.
fn is_cron_output(row: &Value, id: &str) -> bool {
    id.starts_with("cron_output:") || row.get("source").and_then(Value::as_str).is_some_and(|s| s.trim().eq_ignore_ascii_case("cron_output"))
}

/// A row is named by `session_id`, as the Android client reads it; `id` may be another thing (a
/// stored row's own id), so it is only the fallback for a row with no `session_id`.
pub fn sessions(result: &Value) -> Option<Vec<SessionRow>> {
    let rows = result.get("sessions")?.as_array()?;
    let rows = rows
        .iter()
        .filter_map(|row| {
            let id = [text(row, "session_id"), text(row, "id")].into_iter().find(|id| !id.is_empty()).unwrap_or_default();
            (!id.is_empty() && !is_cron_output(row, &id)).then(|| SessionRow {
                title: text(row, "title"),
                preview: text(row, "preview"),
                messages: row.get("message_count").and_then(Value::as_u64).unwrap_or(0),
                running: row.get("running").and_then(Value::as_bool).unwrap_or(false),
                last_active: ["last_active_at", "last_active", "started_at"]
                    .iter()
                    .find_map(|k| row.get(k).and_then(Value::as_f64))
                    .unwrap_or(0.0),
                pinned: row.get("pinned").and_then(Value::as_bool).unwrap_or(false),
                cwd: text(row, "cwd"),
                model: text(row, "model"),
                source: text(row, "source"),
                cron_job_id: text(row, "cron_job_id"),
                last_reply: text(row, "last_reply"),
                id,
            })
        })
        .collect();
    Some(rows)
}

/// Decodes `GET /api/sessions` (`sessions` excluding archived rows, page step bounded by `limit`
/// so extra pinned rows appended by `include_pinned=True` do not over-advance `offset`, and
/// optional `total` count). `None` when not a session list.
pub fn stored_sessions(result: &Value) -> Option<(Vec<SessionRow>, usize, Option<usize>)> {
    let raw = result.get("sessions")?.as_array()?;
    let limit = result.get("limit").and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok());
    let step = match limit {
        Some(limit) => raw.len().min(limit),
        None => raw.len(),
    };
    let kept: Vec<Value> = raw
        .iter()
        .filter(|row| row.get("archived").and_then(Value::as_bool) != Some(true))
        .cloned()
        .collect();
    let rows = sessions(&serde_json::json!({"sessions": kept}))?;
    let total = result.get("total").and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok());
    Some((rows, step, total))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_cron_run_names_its_job() {
        let run = |id: &str| SessionRow { id: id.into(), ..Default::default() };
        assert_eq!(run("cron_ab12cd_20261218_070000").cron_job(), Some("ab12cd"));
        assert_eq!(run("cron_my_job_1_20261218_070000").cron_job(), Some("my_job_1"));
        for other in ["20261218_070000_ab", "cron_ab12cd", "cron_20261218_070000", "cron_j_2026_070000", "xcron_j_20261218_070000", "cron_j_20261218_07000x"] {
            assert_eq!(run(other).cron_job(), None, "{other}");
        }
        assert!(run("cron_ab12cd_20261218_070000").is_cron());
        // Current runs have opaque ids: their source still says they are cron runs.
        let current = SessionRow { id: "local-abc".into(), source: "cron".into(), ..Default::default() };
        assert_eq!(current.cron_job(), None);
        assert!(current.is_cron());
        assert!(!SessionRow { id: "local-chat".into(), source: "cli".into(), ..Default::default() }.is_cron());
    }

    #[test]
    fn a_jobs_runs_are_read_and_script_outputs_are_left_out() {
        let listed = json!({"limit": 50, "runs": [
            {"id": "local-abc", "source": "cron", "title": "run", "message_count": 2, "is_active": true, "last_active": 300.0, "cron_job_id": "j1"},
            {"id": "cron_j1_20261218_070000", "source": "cron", "title": "older", "message_count": 2, "ended_at": 200.0, "started_at": 100.0, "last_active": 200.0},
            {"id": "cron_output:j1:2026-12-18_07-00-00", "source": "cron_output", "title": "FAILED"},
            {"title": "no id"},
        ]});
        let runs = cron_runs(&listed).unwrap();
        let ids: Vec<&str> = runs.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["local-abc", "cron_j1_20261218_070000"]);
        assert!(runs[0].is_cron() && runs[0].running);
        assert_eq!((runs[0].messages, runs[0].last_active), (2, 300.0));
        assert_eq!(runs[1].last_active, 200.0);
        assert_eq!(cron_runs(&json!({})), None);
    }

    #[test]
    fn cron_jobs_are_read_and_a_failure_is_not_a_list() {
        let listed = json!({"success": true, "jobs": [
            {"job_id": "a1", "name": "morning", "prompt_preview": "digest", "schedule": "daily 07:00", "last_status": "ok", "enabled": true},
            {"job_id": "b2", "last_status": "error", "last_error": "x", "enabled": false},
            {"name": "no id"},
        ]});
        let jobs = cron_jobs(&listed).unwrap();
        assert_eq!(jobs.len(), 2);
        assert_eq!((jobs[0].name.as_str(), jobs[0].schedule.as_str(), jobs[0].failed()), ("morning", "daily 07:00", false));
        assert!(jobs[1].failed() && !jobs[1].enabled);
        assert!(jobs[0].matches("digest"));
        assert_eq!(cron_jobs(&json!({"success": false, "error": "no"})), None);
        assert_eq!(cron_jobs(&json!({})), None);
    }

    #[test]
    fn media_lines_name_pictures_by_absolute_path() {
        let text = "できました。\nMEDIA:/home/a/cache/図.PNG\r\nMEDIA:C:\\x\\y_1.jpg\nMEDIA:cache/a.png\nMEDIA:/etc/passwd\n  MEDIA:/a.png\nMEDIA: /home/a/cache/space.png";
        assert_eq!(media(text), ["/home/a/cache/図.PNG", "C:\\x\\y_1.jpg", "/home/a/cache/space.png"]);
        assert!(without_media(text).contains("［画像: `図.PNG`］\n［画像: `y_1.jpg`］\nMEDIA:cache/a.png"));
        assert_eq!(media("ふつうの文"), Vec::<&str>::new());
    }

    #[test]
    fn tool_rows_attach_to_the_reply_that_follows_them() {
        let rows = vec![
            json!({"role": "user", "text": "調べて", "row_id": 1}),
            json!({"role": "assistant", "text": "", "row_id": 2}),
            json!({"role": "tool", "name": "terminal", "args": {"command": "ls"}, "content": "a\nb", "row_id": 3}),
            json!({"role": "assistant", "text": "**終わり**", "row_id": 4}),
        ];
        let (entries, trailing) = entries(&rows);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].role, Role::User);
        assert_eq!((entries[0].at, entries[1].at), (0.0, 0.0), "rows without a time");
        let work = entries[1].work.as_ref().expect("work");
        assert_eq!(work.calls.len(), 1);
        assert_eq!(work.calls[0].name, "terminal");
        assert_eq!(work.calls[0].args, r#"{"command":"ls"}"#);
        assert!(trailing.is_empty());
    }

    #[test]
    fn a_tool_only_page_has_no_entries_but_keeps_its_work() {
        let rows = vec![
            json!({"role": "assistant", "text": "", "row_id": 10}),
            json!({"role": "tool", "name": "read_file", "content": "x", "row_id": 11}),
            json!({"role": "tool", "name": "patch", "content": "y", "row_id": 12}),
        ];
        let (entries, trailing) = entries(&rows);
        assert!(entries.is_empty());
        assert_eq!(trailing.calls.len(), 2);
    }

    #[test]
    fn hidden_rows_and_system_rows_are_skipped_and_alerts_are_marked() {
        let rows = vec![
            json!({"role": "system", "text": "prompt", "row_id": 1}),
            json!({"role": "user", "text": "secret", "display_kind": "hidden", "row_id": 2}),
            json!({"role": "assistant", "text": "This turn did not complete.", "row_id": 3}),
            json!({"role": "error", "text": "boom", "row_id": 4}),
            json!({"role": "system", "row_kind": "compaction", "text": "summary", "compacted_messages": 40, "row_id": 5}),
        ];
        let (entries, _) = entries(&rows);
        let roles: Vec<_> = entries.iter().map(|e| e.role).collect();
        assert_eq!(roles, vec![Role::Notice, Role::Error, Role::Notice]);
        assert!(entries[2].text.contains("40"));
    }

    #[test]
    fn what_the_gateway_adds_about_a_file_is_not_what_was_said() {
        let added = "要約して\n\n@file:`C:\\a.pdf`\n\n--- Attached Context ---\n\n📎 @file:`C:\\a.pdf` (application/pdf, 14 B)";
        let warned = "見て @file:x\n\n--- Context Warnings ---\n- not found\n\n--- Attached Context ---\n\nx";
        let typed = "説明 a@b.c\n\n--- Attached Context ---\nここも質問です";
        let row = |role: &str, text: &str, id: i64| json!({"role": role, "text": text, "row_id": id});
        let (entries, _) = entries(&[row("user", added, 1), row("user", warned, 2), row("assistant", added, 3), row("user", typed, 4)]);
        assert_eq!(entries[0].text, "要約して\n\n@file:`C:\\a.pdf`");
        assert_eq!(entries[1].text, "見て @file:x");
        assert_eq!(entries[2].text, added, "a reply is shown as it is");
        assert_eq!(entries[3].text, typed, "typed, with nothing named");
    }

    #[test]
    fn long_tool_output_is_cut_on_a_character_boundary() {
        let output = "あ".repeat(3000); // 9000 bytes
        let rows = vec![json!({"role": "tool", "name": "t", "content": output, "row_id": 1})];
        let (_, trailing) = entries(&rows);
        let call = &trailing.calls[0];
        assert_eq!(call.output_bytes, 9000);
        assert!(call.output.len() <= OUTPUT_KEEP_BYTES);
        assert!(call.output.chars().all(|c| c == 'あ'));
    }

    #[test]
    fn content_parts_are_joined() {
        let row = json!({"role": "user", "content": [{"type": "text", "text": "a"}, {"type": "image"}, {"type": "text", "text": "b"}]});
        assert_eq!(body(&row), "a\nb");
    }

    #[test]
    fn a_page_parses_markdown_and_cursor() {
        let result = json!({
            "session_id": "s", "reset": false, "next_cursor": "c1",
            "rows": [{"role": "assistant", "text": "# h\n\nbody", "row_id": 7}]
        });
        let page = page(&result, 100, str::len).expect("page");
        assert_eq!(page.next_cursor.as_deref(), Some("c1"));
        assert_eq!(page.markdown, vec![(7, "# h\n\nbody".len())]);
        let done = super::page(&json!({"session_id": "s", "rows": [], "next_cursor": null, "reset": false}), 1, |_| ()).unwrap();
        assert_eq!(done.next_cursor, None);
        assert!(super::page(&json!({"rows": []}), 1, |_| ()).is_none());
    }

    #[test]
    fn earlier_work_goes_in_front() {
        let call = |n: &str| ToolCall { name: n.into(), ..ToolCall::default() };
        let mut later = Work { calls: vec![call("b")], ..Work::default() };
        later.prepend(Work { calls: vec![call("a")], ..Work::default() });
        let names: Vec<_> = later.calls.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["a", "b"]);
    }

    #[test]
    fn sessions_without_an_id_are_dropped() {
        let rows = sessions(&json!({"sessions": [{"id": "a", "title": "t", "message_count": 3}, {"title": "no id"}]}));
        let expected = SessionRow { id: "a".into(), title: "t".into(), messages: 3, ..SessionRow::default() };
        assert_eq!(rows, Some(vec![expected]));
    }

    fn invocation(id: &str, name: &str, args: &str) -> Value {
        json!({"id": id, "type": "function", "function": {"name": name, "arguments": args}})
    }

    #[test]
    fn arguments_come_from_the_call_that_made_them() {
        let rows = vec![
            json!({"role": "user", "content": "go", "row_id": 1}),
            json!({"role": "assistant", "content": "", "row_id": 2, "tool_calls": [
                invocation("c1", "terminal", r#"{"command": "cargo test"}"#),
                invocation("c2", "read_file", r#"{"path": "src/a.rs"}"#),
            ]}),
            json!({"role": "tool", "tool_call_id": "c1", "tool_name": "terminal", "content": "ok", "row_id": 3}),
            json!({"role": "tool", "tool_call_id": "c2", "tool_name": "read_file", "content": "fn a() {}", "row_id": 4}),
            json!({"role": "assistant", "content": "done", "row_id": 5}),
        ];
        let (entries, trailing) = entries(&rows);
        assert!(trailing.is_empty());
        let calls = &entries[1].work.as_ref().unwrap().calls;
        assert_eq!(calls.len(), 2, "one call per invocation, not one per row");
        assert_eq!((calls[0].name.as_str(), calls[0].args.as_str(), calls[0].output.as_str()), ("terminal", r#"{"command":"cargo test"}"#, "ok"));
        assert_eq!((calls[1].name.as_str(), calls[1].args.as_str(), calls[1].output.as_str()), ("read_file", r#"{"path":"src/a.rs"}"#, "fn a() {}"));
    }

    #[test]
    fn a_call_split_across_pages_becomes_one() {
        // The older page ends with the invocation; the newer one begins with its result.
        let (_, older_trailing) = entries(&[
            json!({"role": "user", "content": "go", "row_id": 1}),
            json!({"role": "assistant", "content": "", "row_id": 2, "tool_calls": [invocation("c1", "patch", "not json")]}),
        ]);
        let (newer, _) = entries(&[
            json!({"role": "tool", "tool_call_id": "c1", "content": "applied", "row_id": 3}),
            json!({"role": "assistant", "content": "done", "row_id": 4}),
        ]);
        let mut work = newer[0].work.clone().unwrap();
        work.prepend(older_trailing);
        assert_eq!(work.calls.len(), 1);
        assert_eq!((work.calls[0].name.as_str(), work.calls[0].args.as_str(), work.calls[0].output.as_str()), ("patch", "not json", "applied"));
    }

    #[test]
    fn a_reply_with_calls_keeps_its_text_and_passes_the_calls_on() {
        let rows = vec![
            json!({"role": "assistant", "content": "Let me look.", "row_id": 1, "tool_calls": [invocation("c1", "terminal", "{}")]}),
            json!({"role": "tool", "tool_call_id": "c1", "content": "out", "row_id": 2}),
        ];
        let (entries, trailing) = entries(&rows);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].work, None);
        assert_eq!(trailing.calls.len(), 1);
        assert_eq!((trailing.calls[0].name.as_str(), trailing.calls[0].args.as_str()), ("terminal", ""));
    }

    #[test]
    fn a_list_row_is_named_by_its_session_id() {
        let rows = sessions(&json!({"sessions": [
            {"session_id": "A2", "id": "A", "preview": "p"},
            {"session_id": "B"},
            {"id": "C"},
        ]}))
        .unwrap();
        let ids: Vec<_> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["A2", "B", "C"]);
    }

    #[test]
    fn a_malformed_list_is_not_an_empty_one() {
        assert_eq!(sessions(&json!({"sessions": []})), Some(Vec::new()));
        let listed = sessions(&json!({"sessions": [{"session_id": "s", "pinned": true, "cwd": "C:\\Work", "model": "M-1", "source": "gui", "last_reply": "できました"}]})).unwrap();
        assert!(listed[0].pinned);
        for query in ["work", "m-1", "gui", "でき"] {
            assert!(listed[0].matches(query), "{query}");
        }
        assert!(!listed[0].matches("pinned"));
        let now = activities(&json!({"sessions": [{"id": "a", "status": "waiting"}, {"id": "b", "status": "working"}, {"id": "c", "status": "starting"}, {"id": "d", "status": "idle"}, {"status": "working"}]})).unwrap();
        assert_eq!((now["a"], now["b"], now["c"], now["d"], now.len()), (Activity::Waiting, Activity::Working, Activity::Working, Activity::Idle, 4));
        assert_eq!(activities(&json!({})), None);
        assert_eq!(sessions(&json!(null)), None);
        assert_eq!(sessions(&json!({"sessions": null})), None);
        assert_eq!(sessions(&json!({"sessions": {"id": "a"}})), None);
    }

    #[test]
    fn tool_name_names_a_call_when_name_is_missing() {
        let rows = vec![
            json!({"role": "tool", "tool_name": "read_file", "content": "x", "row_id": 1}),
            json!({"role": "tool", "name": "patch", "tool_name": "other", "content": "y", "row_id": 2}),
            json!({"role": "tool", "content": "z", "row_id": 3}),
        ];
        let (_, trailing) = entries(&rows);
        let names: Vec<_> = trailing.calls.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["read_file", "patch", "tool"]);
    }

    #[test]
    fn made_up_keys_never_meet_stored_or_fallback_keys() {
        assert!(synthetic(i64::MIN));
        assert!(synthetic(i64::MIN / 2 - 5));
        assert!(!synthetic(1));
        for i in 0..200 {
            let key = fallback_key("assistant", &"x".repeat(i), i);
            assert!(key < 0 && !synthetic(key), "{key}");
        }
    }

    #[test]
    fn reasoning_and_changed_files_come_with_the_reply() {
        let rows = [
            json!({"role": "user", "row_id": 1, "text": "直して"}),
            json!({"role": "assistant", "row_id": 2, "text": "", "reasoning": "まず読む",
                   "tool_calls": [{"id": "w", "function": {"name": "write_file", "arguments": "{\"path\": \"a.rs\", \"content\": \"x\"}"}}]}),
            json!({"role": "tool", "row_id": 3, "tool_call_id": "w", "name": "write_file", "content": "{\"success\": true}"}),
            json!({"role": "assistant", "row_id": 4, "text": "", "tool_calls": [{"id": "p", "function": {"name": "patch", "arguments": "{\"path\": \"b.rs\"}"}}]}),
            json!({"role": "tool", "row_id": 5, "tool_call_id": "p", "name": "patch", "content": "{\"error\": \"no match\"}"}),
            json!({"role": "assistant", "row_id": 6, "text": "直しました", "thinking": "確かめた"}),
        ];
        let (out, trailing) = entries(&rows);
        let work = out[1].work.as_ref().unwrap();
        assert_eq!(work.thinking, "まず読む\n\n確かめた");
        assert_eq!(work.changed_files(), vec!["a.rs"], "the failed patch changed nothing");
        assert!(!work.calls[0].failed && work.calls[1].failed);
        assert!(trailing.is_empty());
        assert_eq!(changed_path("apply_patch", None, "--- a/x\n+++ b/src/x.rs\n"), "src/x.rs");
        assert_eq!(changed_path("terminal", Some(&json!({"path": "y"})), ""), "");
    }

    #[test]
    fn web_addresses_are_found_without_the_sentence_around_them() {
        let found = |text: &'static str| web_links(text).into_iter().map(|r| &text[r]).collect::<Vec<_>>();
        assert_eq!(found("見て https://example.com/a?b=1&c=2。次"), ["https://example.com/a?b=1&c=2"]);
        assert_eq!(found("http://a.jp/xを開く、https://b.jp."), ["http://a.jp/x", "https://b.jp"]);
        assert_eq!(found("(https://en.wikipedia.org/wiki/Rust_(language))"), ["https://en.wikipedia.org/wiki/Rust_(language)"]);
        assert_eq!(found("http://localhost:8080/ http://[::1]:9/"), ["http://localhost:8080/", "http://[::1]:9/"]);
        assert!(found("http:// xhttp://a.com https https://").is_empty());
    }

    #[test]
    fn subagents_follow_the_call_that_spawned_them_and_todos_parse() {
        let mut work = Work::default();
        work.calls.push(ToolCall { id: "d1".into(), name: "delegate_task".into(), ..ToolCall::default() });
        on_subagent(&mut work, "subagent.start", &json!({"subagent_id": "s", "goal": "Run tests"}));
        on_subagent(&mut work, "subagent.tool", &json!({"subagent_id": "s", "tool_name": "terminal"}));
        on_subagent(&mut work, "subagent.progress", &json!({"task_index": 2, "message": "halfway"}));
        on_subagent(&mut work, "subagent.complete", &json!({"subagent_id": "s", "status": "failed", "summary": "no"}));
        assert_eq!(work.subagents.len(), 2);
        assert_eq!(work.subagents[0].call_id, "d1");
        assert!(work.subagents[0].failed && work.subagents[0].done);
        assert_eq!(work.subagents[0].detail, "no");
        assert_eq!(work.subagents[1].id, "task:2");
        assert_eq!(work.subagents[1].detail, "halfway");
        note_progress(&mut work, &json!({"tool_id": "d1", "percent": 40}));
        assert_eq!(work.calls[0].progress, "40%");
        let filed = file_subagents(&work);
        let mut kept: std::collections::HashMap<String, Vec<Subagent>> = std::collections::HashMap::new();
        for (call, agent) in filed {
            kept.entry(call).or_default().push(agent);
        }
        let mut stored = Work { calls: vec![ToolCall { id: "d1".into(), name: "delegate_task".into(), done: true, ..ToolCall::default() }], ..Work::default() };
        restore_subagents(&mut stored, &kept);
        assert_eq!(stored.subagents.len(), 2);
        restore_subagents(&mut stored, &kept);
        assert_eq!(stored.subagents.len(), 2, "restored once");
        let todos = parse_todos(Some(&json!([
            {"content": "Build APK", "status": "completed"},
            {"title": "Write tests", "status": "in_progress"},
            {"text": "Ship", "done": true},
            {"status": "pending"},
            "nope"
        ])));
        assert_eq!(todos.len(), 3);
        assert!(todos[0].done && !todos[1].done && todos[1].in_progress && todos[2].done);
        assert_eq!(todo_title(&todos, false), "TODO // 2/3 完了 ▾");
        assert_eq!(todo_line(&todos[1]), "▸ Write tests");
    }

    #[test]
    fn stored_sessions_decodes_rest_api_rows_and_total() {
        let reply = json!({
            "sessions": [
                {"id": "local-1", "title": "最近の会話", "source": "cli", "message_count": 4, "is_active": true, "last_active": 300.0, "pinned": true},
                {"id": "local-2", "title": "昔の会話", "source": "gui", "message_count": 2, "started_at": 100.0},
                {"id": "local-3", "title": "アーカイブ済み固定", "source": "gui", "message_count": 2, "pinned": true, "archived": true, "last_active": 400.0}
            ],
            "total": 42,
            "limit": 2,
            "offset": 0
        });
        let (rows, step, total) = stored_sessions(&reply).unwrap();
        assert_eq!((step, total), (2, Some(42)), "pinned extras do not exceed limit");
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].id.as_str(), rows[0].running, rows[0].last_active, rows[0].pinned), ("local-1", false, 300.0, true));
        assert_eq!((rows[1].id.as_str(), rows[1].running, rows[1].last_active, rows[1].pinned), ("local-2", false, 100.0, false));
        assert_eq!(stored_sessions(&json!({})), None);
    }

}
