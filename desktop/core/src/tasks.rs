//! What a conversation left running beside its turn: background processes (`process.list`) and
//! subagents (`subagent.list`).

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub id: String,
    pub command: String,
    pub running: bool,
    pub uptime: Option<i64>,
    pub exit_code: Option<i64>,
    /// The end of what it wrote.
    pub output: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    pub id: String,
    pub goal: String,
    pub status: String,
    pub model: String,
    pub tools: i64,
    pub last_tool: String,
}

fn text(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or_default().trim().to_string()
}

fn number(value: &Value, key: &str) -> Option<i64> {
    let value = value.get(key)?;
    value.as_i64().or_else(|| value.as_f64().map(|n| n as i64))
}

/// The processes, those running first. `None` when the reply is not such a list.
pub fn processes(result: &Value) -> Option<Vec<Process>> {
    let listed = result.get("processes")?.as_array()?;
    let mut out: Vec<Process> = listed
        .iter()
        .filter_map(|row| {
            let id = text(row, "session_id");
            let output = Some(text(row, "output_tail")).filter(|t| !t.is_empty()).unwrap_or_else(|| text(row, "output_preview"));
            let running = text(row, "status") == "running";
            let (command, output) = (without_escapes(&text(row, "command")), without_escapes(&output));
            (!id.is_empty()).then(|| Process { id, command, running, uptime: number(row, "uptime_seconds"), exit_code: number(row, "exit_code"), output })
        })
        .collect();
    out.sort_by_key(|p| !p.running);
    Some(out)
}

/// The subagents, as they were started. `None` when the reply is not such a list.
pub fn agents(result: &Value) -> Option<Vec<Agent>> {
    let listed = result.get("subagents")?.as_array()?;
    let agent = |row: &Value| {
        let id = text(row, "subagent_id");
        (!id.is_empty()).then(|| Agent {
            id,
            goal: text(row, "goal"),
            status: text(row, "status"),
            model: text(row, "model"),
            tools: number(row, "tool_count").unwrap_or(0),
            last_tool: text(row, "last_tool"),
        })
    };
    Some(listed.iter().filter_map(agent).collect())
}

impl Agent {
    /// Whether there is anything to stop. One with no status is taken to run: it is listed.
    pub fn running(&self) -> bool {
        matches!(self.status.as_str(), "" | "queued" | "running")
    }

    /// What it is doing, in a line.
    pub fn state(&self) -> String {
        let status = match self.status.as_str() {
            "queued" => "待機中",
            "" | "running" => "実行中",
            "completed" => "完了",
            "interrupted" => "停止済み",
            "timeout" => "時間切れ",
            _ => "失敗",
        };
        let mut parts = vec![status.to_string()];
        if self.tools > 0 {
            parts.push(format!("ツール {} 回", self.tools));
        }
        parts.extend([&self.last_tool, &self.model].into_iter().filter(|s| !s.is_empty()).cloned());
        parts.join(" · ")
    }
}

impl Process {
    pub fn state(&self) -> String {
        let mut parts = vec![match (self.running, self.exit_code) {
            (true, _) => "実行中".to_string(),
            (false, Some(code)) => format!("終了（コード {code}）"),
            (false, None) => "終了".to_string(),
        }];
        if let Some(seconds) = self.uptime.filter(|_| self.running) {
            parts.push(span(seconds));
        }
        parts.join(" · ")
    }
}

/// A length of time, to its two largest units.
pub fn span(seconds: i64) -> String {
    let seconds = seconds.max(0);
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, 0, s) => format!("{s} 秒"),
        (0, m, _) => format!("{m} 分"),
        (h, m, _) => format!("{h} 時間 {m} 分"),
    }
}

/// Terminal output without its colours and cursor moves, and with a rewritten line as it ended.
pub fn without_escapes(output: &str) -> String {
    let mut out = String::with_capacity(output.len());
    let mut chars = output.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                // CSI ends with a letter or one of `@[\]^_`{|}~`.
                Some('[') => while chars.next().is_some_and(|c| !('@'..='~').contains(&c)) {},
                // OSC (a title, a link) ends with BEL or ESC \.
                Some(']') => {
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' || (c == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\r' if chars.peek().is_some_and(|c| *c != '\n') => {
                let line = out.rfind('\n').map_or(0, |at| at + 1);
                out.truncate(line);
            }
            '\n' | '\t' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn processes_are_read_with_the_running_ones_first() {
        let list = processes(&json!({"processes": [
            {"session_id": "p1", "command": "make", "status": "exited", "exit_code": 2, "output_preview": "x"},
            {"session_id": "p2", "command": "npm run dev", "status": "running", "uptime_seconds": 3725, "output_tail": "\u{1b}[32mready\u{1b}[0m"},
            {"command": "no id"}]}))
        .unwrap();
        assert_eq!(list.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["p2", "p1"]);
        assert_eq!((list[0].state().as_str(), list[0].output.as_str()), ("実行中 · 1 時間 2 分", "ready"));
        assert_eq!((list[1].state().as_str(), list[1].output.as_str()), ("終了（コード 2）", "x"));
        assert_eq!(processes(&json!({})), None);
    }

    #[test]
    fn subagents_say_what_they_do() {
        let list = agents(&json!({"subagents": [
            {"subagent_id": "a", "goal": "調べる", "status": "running", "tool_count": 3, "last_tool": "web_search", "model": "m"},
            {"subagent_id": "b", "goal": "書く", "status": "completed"}], "delegations": []}))
        .unwrap();
        assert_eq!(list[0].state(), "実行中 · ツール 3 回 · web_search · m");
        assert!(list[0].running() && !list[1].running());
        assert_eq!(agents(&json!({"subagents": null})), None);
    }

    #[test]
    fn terminal_marks_are_taken_out() {
        assert_eq!(without_escapes("10%\r50%\r100%\nok\r\n"), "100%\nok\n");
        assert_eq!(without_escapes("\u{1b}]0;title\u{7}a\u{1b}]8;;http://x\u{1b}\\b\u{1b}[2K\u{8}"), "ab");
        assert_eq!((span(5), span(65), span(-1)), ("5 秒".into(), "1 分".into(), "0 秒".into()));
    }
}
