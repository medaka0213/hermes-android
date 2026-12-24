//! The background processes and subagents of the open conversation: what they are doing, the end of
//! what they wrote, and stopping one. Read again every few seconds while the panel is up.

use std::time::Duration;

use hermes_core::tasks::{self, Agent, Process};
use iced::widget::{Column, column, container, row, scrollable, text};
use serde_json::Value;

use super::*;

pub(super) const POLL: Duration = Duration::from_secs(3);
/// Characters of a command or a goal shown.
const NAME: usize = 300;
/// Bytes of output shown, from its end.
const TAIL: usize = 4 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Process,
    Agent,
}

#[derive(Debug, Clone)]
pub enum TaskMsg {
    Open,
    Close,
    /// Time to read them again.
    Read,
    /// Shows or puts away what this one wrote.
    Toggle(Kind, String),
    Stop(Kind, String),
}

/// A call made for the panel, for this conversation.
#[derive(Debug, Clone)]
pub(super) enum Asked {
    List(Kind, String),
    Tail { session: String, id: String },
    Stop { session: String, kind: Kind, id: String },
}

/// One list: not read yet, read, or why it could not be.
#[derive(Debug)]
enum Listed<T> {
    Waiting,
    Read(Vec<T>),
    Failed(String),
}

#[derive(Debug)]
struct Panel {
    session: String,
    processes: Listed<Process>,
    agents: Listed<Agent>,
    /// The one whose output is shown.
    open: Option<(Kind, String)>,
    /// What the subagent shown wrote.
    tail: Option<String>,
    /// Those a stop was asked for.
    stopping: HashSet<(Kind, String)>,
    /// What went wrong, and the one that was to stop: gone once the list says it ended.
    notice: Option<(String, Option<(Kind, String)>)>,
}

#[derive(Debug, Default)]
pub(super) struct Tasks(Option<Panel>);

impl Tasks {
    pub(super) fn shown(&self) -> bool {
        self.0.is_some()
    }

    pub(super) fn close(&mut self) -> bool {
        self.0.take().is_some()
    }
}

/// The last bytes of `output`, from the start of a line.
fn end_of(output: &str) -> &str {
    if output.len() <= TAIL {
        return output;
    }
    let from = (output.len() - TAIL..output.len()).find(|&i| output.is_char_boundary(i)).unwrap_or(output.len());
    let cut = &output[from..];
    cut.split_once('\n').map_or(cut, |(_, rest)| rest)
}

impl App {
    pub(super) fn on_tasks(&mut self, msg: TaskMsg) {
        match msg {
            TaskMsg::Open => {
                self.open_tasks();
            }
            TaskMsg::Close => {
                self.tasks.close();
            }
            TaskMsg::Read => self.read_tasks(),
            TaskMsg::Toggle(kind, id) => {
                let Some(panel) = &mut self.tasks.0 else { return };
                let this = Some((kind, id));
                panel.tail = None;
                panel.open = if panel.open == this { None } else { this };
                self.read_tail();
            }
            TaskMsg::Stop(kind, id) => {
                let Some(panel) = &self.tasks.0 else { return };
                if panel.stopping.contains(&(kind, id.clone())) {
                    return;
                }
                let session = panel.session.clone();
                let (method, params) = match kind {
                    Kind::Process => ("process.kill", json!({"session_id": session, "process_id": id})),
                    Kind::Agent => ("subagent.interrupt", json!({"session_id": session, "subagent_id": id})),
                };
                let sent = self.call(method, params, Decode::Value, Call::Tasks(Asked::Stop { session, kind, id: id.clone() }));
                if let Some(panel) = &mut self.tasks.0 {
                    if sent {
                        panel.notice = None;
                        panel.stopping.insert((kind, id));
                    } else {
                        panel.notice = Some(("接続していません".into(), None));
                    }
                }
            }
        }
    }

    /// Shows them for the open conversation. False without a connection to it.
    pub(super) fn open_tasks(&mut self) -> bool {
        let Some(live) = self.chat.live.as_ref().filter(|_| self.gateway.is_some()) else {
            self.chat.notice = Some("接続してから開いてください".into());
            return false;
        };
        let session = live.session_id.clone();
        let (processes, agents) = (Listed::Waiting, Listed::Waiting);
        self.tasks.0 = Some(Panel { session, processes, agents, open: None, tail: None, stopping: HashSet::new(), notice: None });
        self.read_tasks();
        true
    }

    fn asking_tasks(&self, wanted: impl Fn(&Asked) -> bool) -> bool {
        self.calls.values().any(|c| matches!(c, Call::Tasks(asked) if wanted(asked)))
    }

    fn read_tasks(&mut self) {
        let Some(session) = self.tasks.0.as_ref().map(|p| p.session.clone()) else { return };
        for (kind, method) in [(Kind::Process, "process.list"), (Kind::Agent, "subagent.list")] {
            // One at a time: a slow server is not asked faster than it answers.
            if !self.asking_tasks(|a| matches!(a, Asked::List(k, s) if *k == kind && *s == session)) {
                let purpose = Call::Tasks(Asked::List(kind, session.clone()));
                self.call(method, json!({"session_id": session}), Decode::Value, purpose);
            }
        }
        self.read_tail();
    }

    /// A process says what it wrote in the list; a subagent is asked.
    fn read_tail(&mut self) {
        let Some(panel) = &self.tasks.0 else { return };
        let Some((Kind::Agent, id)) = panel.open.clone() else { return };
        let session = panel.session.clone();
        if !self.asking_tasks(|a| matches!(a, Asked::Tail { id: asked, .. } if *asked == id)) {
            let params = json!({"session_id": session, "subagent_id": id});
            self.call("subagent.tail", params, Decode::Value, Call::Tasks(Asked::Tail { session, id }));
        }
    }

    pub(super) fn on_tasks_reply(&mut self, asked: Asked, reply: Reply) {
        let (Asked::List(_, session) | Asked::Tail { session, .. } | Asked::Stop { session, .. }) = &asked;
        // Closed, or opened for another conversation since.
        let Some(panel) = self.tasks.0.as_mut().filter(|p| p.session == *session) else { return };
        match asked {
            Asked::List(Kind::Process, _) => {
                panel.processes = listed(reply, tasks::processes, std::mem::replace(&mut panel.processes, Listed::Waiting));
                if let Listed::Read(list) = &panel.processes {
                    let on: HashSet<String> = list.iter().filter(|p| p.running).map(|p| p.id.clone()).collect();
                    panel.still_running(Kind::Process, &on);
                }
            }
            Asked::List(Kind::Agent, _) => {
                panel.agents = listed(reply, tasks::agents, std::mem::replace(&mut panel.agents, Listed::Waiting));
                if let Listed::Read(list) = &panel.agents {
                    let on: HashSet<String> = list.iter().filter(|a| a.running()).map(|a| a.id.clone()).collect();
                    panel.still_running(Kind::Agent, &on);
                }
            }
            Asked::Tail { id, .. } => {
                if panel.open != Some((Kind::Agent, id)) {
                    return;
                }
                panel.tail = Some(match reply {
                    Reply::Value(result) => {
                        let said = result.get("text").and_then(Value::as_str).unwrap_or_default();
                        tasks::without_escapes(said).trim().to_string()
                    }
                    Reply::Failed(reason) => format!("出力を読めませんでした（{}）", say(&reason)),
                    _ => return,
                });
            }
            Asked::Stop { kind, id, .. } => {
                let refused = match &reply {
                    Reply::Value(result) if kind == Kind::Process => {
                        let error = result.get("error").and_then(Value::as_str).filter(|e| !e.is_empty());
                        error.map(|e| format!("停止できませんでした（{e}）"))
                    }
                    Reply::Value(result) if result.get("found").and_then(Value::as_bool) == Some(false) => {
                        Some("停止できませんでした（Gateway がこのサブエージェントを見つけられません）".to_string())
                    }
                    Reply::Failed(reason) if reason == hermes_core::gateway::UNANSWERED => Some("停止できたか確認できませんでした".to_string()),
                    Reply::Failed(reason) => Some(format!("停止できませんでした（{}）", say(reason))),
                    _ => None,
                };
                if refused.is_some() {
                    panel.stopping.remove(&(kind, id.clone()));
                }
                panel.notice = refused.map(|said| (said, Some((kind, id))));
                self.read_tasks();
            }
        }
    }

    pub(super) fn tasks_view(&self) -> Option<Element<'_, Msg>> {
        let panel = self.tasks.0.as_ref()?;
        let mut body = Column::new().spacing(6).width(Fill);
        if let Some((notice, _)) = &panel.notice {
            body = body.push(text(notice.as_str()).size(13).style(text::danger));
        }
        let small = |label: String| text(label).size(13).style(text::secondary);
        body = body.push(small(heading("プロセス", &panel.processes)));
        match &panel.processes {
            Listed::Read(list) => {
                for p in list {
                    let output = p.output.as_str();
                    body = body.push(self.task_row(panel, Kind::Process, &p.id, &p.command, p.state(), p.running, Some(output)));
                }
            }
            Listed::Failed(reason) => body = body.push(text(reason.as_str()).size(13).style(text::danger)),
            Listed::Waiting => {}
        }
        body = body.push(small(heading("サブエージェント", &panel.agents)));
        match &panel.agents {
            Listed::Read(list) => {
                for a in list {
                    body = body.push(self.task_row(panel, Kind::Agent, &a.id, &a.goal, a.state(), a.running(), panel.tail.as_deref()));
                }
            }
            Listed::Failed(reason) => body = body.push(text(reason.as_str()).size(13).style(text::danger)),
            Listed::Waiting => {}
        }
        Some(self.card("バックグラウンドの処理", Msg::Tasks(TaskMsg::Close), body))
    }

    #[allow(clippy::too_many_arguments)]
    fn task_row<'a>(
        &'a self,
        panel: &'a Panel,
        kind: Kind,
        id: &'a str,
        name: &'a str,
        state: String,
        running: bool,
        output: Option<&'a str>,
    ) -> Element<'a, Msg> {
        let key = (kind, id.to_string());
        let open = panel.open.as_ref() == Some(&key);
        let name = if name.is_empty() { id } else { transcript::truncate(name, NAME) };
        let label = text(format!("{} {name}", if open { "▾" } else { "▸" })).size(13).wrapping(text::Wrapping::WordOrGlyph);
        let toggle = Msg::Tasks(TaskMsg::Toggle(kind, id.to_string()));
        let label = self.tappable(label, toggle, false, Fill, self.target([3, 6], [10, 6]));
        let mut line = row![label].spacing(6).align_y(iced::Alignment::Center);
        if running {
            let stopping = panel.stopping.contains(&key);
            let stop = (!stopping && self.gateway.is_some()).then(|| Msg::Tasks(TaskMsg::Stop(kind, id.to_string())));
            line = line.push(self.command(if stopping { "停止中…" } else { "停止" }, stop, false));
        }
        let mut held = column![line, container(text(state).size(12).style(text::secondary)).padding([0, 6])].width(Fill);
        if open {
            let said = match output.map(end_of) {
                None => "読み込み中…",
                Some("") => "出力はまだありません",
                Some(output) => output,
            };
            let said = text(said).size(12).font(Font::MONOSPACE).wrapping(text::Wrapping::WordOrGlyph);
            held = held.push(container(said).padding(8).width(Fill).style(container::rounded_box));
        }
        held.into()
    }

    /// A panel above the composer: its name, how to close it, and what scrolls in it.
    pub(super) fn card<'a>(&'a self, title: &'a str, close: Msg, body: impl Into<Element<'a, Msg>>) -> Element<'a, Msg> {
        let close = self.action(text("閉じる").size(13), close, [3, 8]);
        let head = row![text(title).size(13).width(Fill), close].align_y(iced::Alignment::Center);
        let scroller = scrollable(container(body).width(Fill).padding([0, 10])).height(Length::Shrink);
        let held = column![head, container(scroller).max_height(self.above_height())].spacing(6);
        container(held).padding(8).width(Fill).style(container::bordered_box).into()
    }
}

impl Panel {
    /// Those of `kind` the list says run on: nothing more is said of stopping another.
    fn still_running(&mut self, kind: Kind, on: &HashSet<String>) {
        let ended = |(of, id): &(Kind, String)| *of == kind && !on.contains(id);
        self.stopping.retain(|key| !ended(key));
        if matches!(&self.notice, Some((_, Some(key))) if ended(key)) {
            self.notice = None;
        }
    }
}

/// A list that was read once stays through a read that gets no answer.
fn listed<T>(reply: Reply, read: fn(&Value) -> Option<Vec<T>>, before: Listed<T>) -> Listed<T> {
    match reply {
        Reply::Value(result) => read(&result).map_or_else(|| Listed::Failed("一覧を読み取れませんでした".into()), Listed::Read),
        Reply::Failed(reason) if reason == hermes_core::gateway::UNANSWERED && matches!(before, Listed::Read(_)) => before,
        Reply::Failed(reason) => Listed::Failed(format!("一覧を読めませんでした（{}）", say(&reason))),
        _ => before,
    }
}

fn heading<T>(name: &str, list: &Listed<T>) -> String {
    match list {
        Listed::Waiting => format!("{name}: 読み込み中…"),
        Listed::Read(list) if list.is_empty() => format!("{name}: なし"),
        Listed::Read(list) => format!("{name}: {} 件", list.len()),
        Listed::Failed(_) => name.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_end_of_a_long_output_is_shown_from_a_line() {
        assert_eq!(end_of("short"), "short");
        let long = format!("{}\nlast", "あ".repeat(TAIL));
        assert_eq!(end_of(&long), "last");
    }

    #[test]
    fn a_stop_that_was_not_confirmed_is_settled_by_the_list() {
        let key = (Kind::Agent, "a".to_string());
        let notice = Some(("?".to_string(), Some(key.clone())));
        let lists = (Listed::Waiting, Listed::Waiting);
        let mut panel = Panel { session: "s".into(), processes: lists.0, agents: lists.1, open: None, tail: None, stopping: HashSet::from([key]), notice };
        panel.still_running(Kind::Process, &HashSet::new());
        panel.still_running(Kind::Agent, &HashSet::from(["a".to_string()]));
        assert!(panel.notice.is_some() && panel.stopping.len() == 1);
        panel.still_running(Kind::Agent, &HashSet::new());
        assert!(panel.notice.is_none() && panel.stopping.is_empty());
    }

    #[test]
    fn a_read_without_an_answer_keeps_the_list() {
        let before = Listed::Read(vec![1]);
        let kept = listed(Reply::Failed(hermes_core::gateway::UNANSWERED.into()), |_| None, before);
        assert!(matches!(kept, Listed::Read(list) if list == [1]));
        assert!(matches!(listed::<u8>(Reply::Failed("not_found".into()), |_| None, Listed::Waiting), Listed::Failed(_)));
    }
}
