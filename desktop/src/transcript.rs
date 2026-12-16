//! `session.transcript` / `session.list` replies -> what the thread shows.
//!
//! Mirrors `Room.renderRows` in the Android client: tool rows collapse into the work of the reply that
//! follows them, and a page with no readable reply is not mistaken for an empty conversation.

use iced::widget::markdown;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
    Notice,
    Error,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToolCall {
    pub name: String,
    pub args: String,
    pub output: String,
    /// Size of the whole output on the server, before it was cut to `output`.
    pub output_bytes: usize,
}

/// Tool calls that ran before a reply, oldest first.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Work {
    pub calls: Vec<ToolCall>,
}

impl Work {
    pub fn is_empty(&self) -> bool {
        self.calls.is_empty()
    }

    /// Puts `earlier` (from an older page) in front of this work.
    pub fn prepend(&mut self, mut earlier: Work) {
        earlier.calls.append(&mut self.calls);
        self.calls = earlier.calls;
    }

    fn bytes(&self) -> usize {
        self.calls.iter().map(|c| c.name.len() + c.args.len() + c.output.len() + 32).sum()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// The stored `row_id`; stable across pages, so it keys heights, parsed Markdown and expansion.
    pub key: i64,
    pub role: Role,
    pub text: String,
    pub work: Option<Work>,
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

#[derive(Debug, Clone)]
pub struct Page {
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
    pub markdown: Vec<(i64, Vec<markdown::Item>)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SessionRow {
    pub id: String,
    pub title: String,
    pub preview: String,
    pub messages: u64,
}

fn text(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

/// Cuts at a character boundary at most `max` bytes in.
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

fn tool_call(row: &Value) -> ToolCall {
    let output = body(row);
    let args = match row.get("args") {
        Some(Value::Object(map)) if !map.is_empty() => Value::Object(map.clone()).to_string(),
        _ => String::new(),
    };
    // Stored rows name the tool in `name`; imported and older rows in `tool_name` (as Android reads them).
    let name = [text(row, "name"), text(row, "tool_name")].into_iter().find(|n| !n.is_empty());
    ToolCall {
        name: name.unwrap_or_else(|| "tool".into()),
        args: truncate(&args, ARGS_KEEP_BYTES).to_string(),
        output_bytes: output.len(),
        output: truncate(&output, OUTPUT_KEEP_BYTES).to_string(),
    }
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
            pending.calls.push(tool_call(row));
            continue;
        }
        let key = row.get("row_id").and_then(Value::as_i64);
        if text(row, "row_kind") == "compaction" {
            let n = row.get("compacted_messages").and_then(Value::as_u64);
            let note = match n {
                Some(n) => format!("ここより前の {n} 件は要約されています"),
                None => "ここより前の会話は要約されています".to_string(),
            };
            out.push(Entry { key: key.unwrap_or_else(|| fallback_key("compaction", &note, index)), role: Role::Notice, text: note, work: None });
            continue;
        }
        if role != "user" && role != "assistant" && role != "error" {
            continue;
        }
        let body = body(row);
        if body.trim().is_empty() {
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
        out.push(Entry { key, role: role_kind, text: body, work });
    }
    (out, pending)
}

/// Decodes a `session.transcript` result. `None` when it is not one.
pub fn page(result: &Value, frame_bytes: usize) -> Option<Page> {
    let rows = result.get("rows")?.as_array()?;
    let session_id = text(result, "session_id");
    if session_id.is_empty() {
        return None;
    }
    let (entries, trailing) = entries(rows);
    let markdown = entries
        .iter()
        .filter(|e| e.is_markdown())
        .map(|e| (e.key, markdown::parse(&e.text).collect()))
        .collect();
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

/// Decodes a `session.list` result. `None` when it is not one: an empty list is `{"sessions": []}`.
/// A row is named by `session_id`, as the Android client reads it; `id` may be another thing (a
/// stored row's own id), so it is only the fallback for a row with no `session_id`.
pub fn sessions(result: &Value) -> Option<Vec<SessionRow>> {
    let rows = result.get("sessions")?.as_array()?;
    let rows = rows
        .iter()
        .filter_map(|row| {
            let id = [text(row, "session_id"), text(row, "id")].into_iter().find(|id| !id.is_empty()).unwrap_or_default();
            (!id.is_empty()).then(|| SessionRow {
                title: text(row, "title"),
                preview: text(row, "preview"),
                messages: row.get("message_count").and_then(Value::as_u64).unwrap_or(0),
                id,
            })
        })
        .collect();
    Some(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
        let page = page(&result, 100).expect("page");
        assert_eq!(page.next_cursor.as_deref(), Some("c1"));
        assert_eq!(page.markdown.len(), 1);
        assert_eq!(page.markdown[0].0, 7);
        let done = super::page(&json!({"session_id": "s", "rows": [], "next_cursor": null, "reset": false}), 1).unwrap();
        assert_eq!(done.next_cursor, None);
        assert!(super::page(&json!({"rows": []}), 1).is_none());
    }

    #[test]
    fn earlier_work_goes_in_front() {
        let call = |n: &str| ToolCall { name: n.into(), ..ToolCall::default() };
        let mut later = Work { calls: vec![call("b")] };
        later.prepend(Work { calls: vec![call("a")] });
        let names: Vec<_> = later.calls.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["a", "b"]);
    }

    #[test]
    fn sessions_without_an_id_are_dropped() {
        let rows = sessions(&json!({"sessions": [{"id": "a", "title": "t", "message_count": 3}, {"title": "no id"}]}));
        assert_eq!(rows, Some(vec![SessionRow { id: "a".into(), title: "t".into(), preview: String::new(), messages: 3 }]));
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
}
