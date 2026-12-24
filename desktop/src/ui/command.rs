//! Slash commands, the completion of commands and `@` references, and the panel that shows what a
//! command said: its output, the usage of the context, and the checkpoints to roll back to.

use iced::widget::{Column, column, container, mouse_area, row, scrollable, text, text_editor};
use iced::widget::text_editor::{Cursor, Position};
use serde_json::Value;

use hermes_core::gateway::UNANSWERED;

use super::chat::composer_id;
use super::list::Mutation;
use super::*;

/// How many completions are offered at once.
const SHOWN: usize = 40;
/// The commands this client runs itself; the Gateway's own are offered besides them.
const BUILT_IN: [(&str, &str); 6] = [
    ("/compact", "会話を要約して、使えるコンテキストを増やす"),
    ("/usage", "トークンの使用量を見る"),
    ("/rollback", "ファイルをチェックポイントの状態に戻す"),
    ("/undo", "最後の発言と、その後のやり取りを取り消す"),
    ("/btw", "会話に残さず、ついでに質問する（実行中も使える）"),
    ("/tasks", "バックグラウンドの処理とサブエージェントを見る"),
];
/// How tall a panel's contents are at most, and at least where the window is short.
const PANEL_HEIGHT: (f32, f32) = (48.0, 220.0);
/// What the panel leaves of the window for the title, its own heading and the composer.
const PANEL_REST: f32 = 190.0;

#[derive(Debug, Default)]
pub(super) struct Commands {
    /// What can complete the word at the cursor.
    items: Vec<Item>,
    /// The one the arrow keys are on; none until they are used, so that Enter still sends.
    marked: Option<usize>,
    /// The word `items` were asked for.
    offered_for: Option<Word>,
    panel: Option<Panel>,
    /// What the keyboard is composing at the cursor: not in the editor yet, but already a word.
    preedit: String,
}

impl Commands {
    pub(super) fn composing(&mut self, preedit: String) {
        self.preedit = preedit;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    label: String,
    /// What it does, where that is known.
    about: String,
    /// What takes the word's place.
    insert: String,
}

/// The word at the cursor that can be completed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Word {
    /// The composer holds only the start of a command.
    Command(String),
    /// An `@` reference, at these bytes of the cursor's line.
    Path { word: String, line: usize, start: usize, end: usize },
}

#[derive(Debug)]
enum Panel {
    /// What a command said.
    Said { title: String, body: String },
    Usage(String),
    /// The checkpoints as (reference, label).
    Checkpoints(Vec<(String, String)>),
    Checkpoint { reference: String, label: String, diff: Option<String> },
    /// The message to take back, once agreed to.
    /// The generation is the one it was agreed to in: what ran since would go too.
    Rewind { row: i64, said: String, generation: u64 },
}

/// The conversation a call of a command was made for, when its answer may mean something ran.
pub(super) fn ran_for(call: &Call) -> Option<&str> {
    match call {
        Call::Command(Asked::Slash { session, .. } | Asked::Dispatch { session, .. } | Asked::Restore { session }) => Some(session),
        _ => None,
    }
}

/// Said where a command's answer did not come.
pub(super) const UNCONFIRMED_COMMAND: &str = "結果を確認できませんでした。会話を確かめてください";

/// A call made for a command or a completion.
#[derive(Debug, Clone)]
pub(super) enum Asked {
    Complete { session: String, word: Word },
    Usage { session: String },
    Checkpoints { session: String },
    Diff { session: String, reference: String },
    Restore { session: String },
    /// `followed`: an alias led here, so it is not followed again.
    Slash { session: String, command: String, followed: bool },
    Dispatch { session: String, command: String, followed: bool },
}

#[derive(Debug, Clone)]
pub enum CommandMsg {
    /// Takes a completion, offered for this word. Both are kept as they were when the button was
    /// drawn: the touch that presses it makes the keyboard enter what it was composing, and the
    /// completions are asked for anew meanwhile.
    Choose(Item, Word),
    /// The arrow keys, up or down the completions.
    Step(i32),
    /// Takes the completion the arrow keys are on, or the first.
    ChooseMarked,
    ClosePanel,
    Compact,
    Checkpoint(usize),
    Rewind,
    Diff,
    Restore,
}

/// `/name` or `/name arguments`, as typed to run a command. A path such as `/etc/hosts` is text.
pub(super) fn parse(text: &str) -> Option<(&str, &str)> {
    let text = text.trim();
    let rest = text.strip_prefix('/')?;
    let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || "_:-".contains(c))).unwrap_or(rest.len());
    let (name, arguments) = rest.split_at(end);
    (!name.is_empty() && arguments.chars().next().is_none_or(char::is_whitespace)).then(|| (name, arguments.trim()))
}

/// The word of `line` that ends at byte `column` and starts an `@` reference.
fn reference_at(line: &str, column: usize) -> Option<(usize, usize)> {
    let column = (0..=column.min(line.len())).rev().find(|&i| line.is_char_boundary(i))?;
    let start = line[..column].rfind(char::is_whitespace).map_or(0, |i| i + line[i..].chars().next().map_or(1, char::len_utf8));
    if !line[start..column].starts_with('@') {
        return None;
    }
    let end = line[column..].find(char::is_whitespace).map_or(line.len(), |i| column + i);
    Some((start, end))
}

/// The word at the cursor, with `preedit` taken as typed there: a keyboard composes a word
/// before it enters it, and a finger coming down on a completion enters it first.
fn word_at(content: &text_editor::Content, preedit: &str) -> Option<Word> {
    let Position { line, column } = content.cursor().position;
    // Empty lines at the end stay: the cursor may be on one of them.
    let mut lines: Vec<String> = content.text().split('\n').map(str::to_string).collect();
    let held = lines.get_mut(line)?;
    let column = (0..=column.min(held.len())).rev().find(|&i| held.is_char_boundary(i))?;
    held.insert_str(column, preedit);
    let column = column + preedit.len();
    let all = lines.join("\n");
    let command = all.trim_end_matches('\n');
    if command.starts_with('/') && !command.contains(char::is_whitespace) {
        return Some(Word::Command(command.to_string()));
    }
    let held = &lines[line];
    let (start, end) = reference_at(held, column)?;
    let word = held[start..column].to_string();
    Some(Word::Path { word, line, start, end })
}

fn items(word: &Word, result: &Value) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    let add = |out: &mut Vec<Item>, value: &str, about: &str| {
        let insert = match word {
            Word::Command(_) if !value.starts_with('/') => format!("/{value}"),
            Word::Path { .. } if !value.starts_with('@') => format!("@{value}"),
            _ => value.to_string(),
        };
        if !value.is_empty() && out.len() < SHOWN && !out.iter().any(|i| i.insert == insert) {
            let about = about.split_whitespace().collect::<Vec<_>>().join(" ");
            out.push(Item { label: insert.clone(), about, insert });
        }
    };
    // This client's own come first: the Gateway's list is long.
    if let Word::Command(typed) = word {
        for (built, about) in BUILT_IN.iter().filter(|(b, _)| b.starts_with(typed.as_str()) && typed.len() > 1) {
            add(&mut out, built, about);
        }
    }
    for item in result.get("items").and_then(Value::as_array).into_iter().flatten() {
        let field = |key: &str| item.get(key).and_then(Value::as_str).unwrap_or_default();
        let text = field("text");
        // This client's own words for the commands it runs itself.
        let own = BUILT_IN.iter().find(|(b, _)| b.trim_start_matches('/') == text.trim_start_matches('/')).map(|(_, about)| *about);
        add(&mut out, text, own.unwrap_or(field("meta")));
    }
    if let Word::Command(typed) = word {
        for (built, about) in BUILT_IN.iter().filter(|(b, _)| b.starts_with(typed.as_str())) {
            add(&mut out, built, about);
        }
    }
    out
}

fn number(value: &Value, key: &str) -> i64 {
    value.get(key).and_then(Value::as_i64).unwrap_or(0)
}

fn usage_text(stats: &Value) -> String {
    let mut lines = Vec::new();
    if let Some(model) = stats.get("model").and_then(Value::as_str).filter(|m| !m.is_empty()) {
        lines.push(format!("モデル: {model}"));
    }
    let (input, output) = (number(stats, "input_tokens"), number(stats, "output_tokens"));
    lines.push(format!("入力: {input} トークン"));
    lines.push(format!("出力: {output} トークン"));
    if number(stats, "reasoning_tokens") > 0 {
        lines.push(format!("推論: {} トークン", number(stats, "reasoning_tokens")));
    }
    let total = stats.get("total_tokens").and_then(Value::as_i64).filter(|t| *t > 0).unwrap_or(input + output);
    lines.push(format!("合計: {total} トークン"));
    let (used, length) = (number(stats, "context_tokens").max(number(stats, "last_prompt_tokens")), number(stats, "context_length"));
    if length > 0 {
        lines.push(format!("コンテキスト: {}%（{used} / {length}）", (used * 100 / length).min(100)));
    }
    if number(stats, "compression_count") > 0 {
        lines.push(format!("圧縮: {} 回", number(stats, "compression_count")));
    }
    lines.join("\n")
}

fn checkpoints(result: &Value) -> Vec<(String, String)> {
    let listed = result.get("checkpoints").and_then(Value::as_array).into_iter().flatten();
    listed
        .enumerate()
        .filter_map(|(at, checkpoint)| {
            let field = |key: &str| checkpoint.get(key).and_then(Value::as_str).filter(|v| !v.is_empty());
            let reference = field("hash").or_else(|| field("id"))?.to_string();
            let label = field("message").or_else(|| field("label")).unwrap_or(&reference);
            Some((reference.clone(), format!("#{} · {label}", at + 1)))
        })
        .collect()
}

impl App {
    /// What is at the cursor changed: asks what can complete it, one question at a time.
    pub(super) fn complete(&mut self) {
        let free = !self.chat.answering() && self.chat.live.is_some() && self.gateway.is_some();
        let word = word_at(&self.chat.composer, &self.commands.preedit).filter(|_| free);
        if word != self.commands.offered_for {
            self.commands.items.clear();
            self.commands.marked = None;
        }
        let Some(word) = word else {
            self.commands.offered_for = None;
            return;
        };
        let asking = self.calls.values().any(|c| matches!(c, Call::Command(Asked::Complete { .. })));
        if asking || self.commands.offered_for.as_ref() == Some(&word) {
            return;
        }
        let Some(live) = &self.chat.live else { return };
        let session = live.session_id.clone();
        let (method, params) = match &word {
            Word::Command(typed) => ("complete.slash", json!({"session_id": session, "text": typed})),
            Word::Path { word, .. } => {
                let mut params = json!({"session_id": session, "word": word});
                if !live.cwd.is_empty() {
                    params["cwd"] = json!(live.cwd);
                }
                ("complete.path", params)
            }
        };
        self.command_call(method, params, Asked::Complete { session, word });
    }

    fn command_call(&mut self, method: &'static str, params: Value, asked: Asked) -> bool {
        self.call(method, params, Decode::Value, Call::Command(asked))
    }

    /// Runs what was typed as a command: `true` when the composer held one, run or refused, so
    /// that it never reaches the model as a prompt.
    pub(super) fn run_typed_command(&mut self) -> bool {
        if self.chat.answering() {
            return false;
        }
        let typed = self.chat.composer.text().trim().to_string();
        let Some((name, arguments)) = parse(&typed) else { return false };
        if self.chat.has_attachments() {
            self.chat.notice = Some("コマンドは、添付がないときに使えます。".into());
            return true;
        }
        let Some(live) = &self.chat.live else { return true };
        let (session, idle) = (live.session_id.clone(), !live.running && !live.waiting());
        let built_in = (arguments.is_empty() || name == "btw").then_some(name);
        if !idle && !matches!(built_in, Some("usage" | "btw" | "tasks")) {
            self.chat.notice = Some("返信が終わってからコマンドを実行してください".into());
            return true;
        }
        let sent = match built_in {
            Some("usage") => self.command_call("session.stats", json!({"session_id": session}), Asked::Usage { session: session.clone() }),
            Some("compact") => self.compact(),
            Some("rollback") => {
                self.command_call("rollback.list", json!({"session_id": session}), Asked::Checkpoints { session: session.clone() })
            }
            Some("undo") => self.ask_rewind(None),
            Some("tasks") => self.open_tasks(),
            Some("btw") if arguments.is_empty() => {
                self.chat.notice = Some("/btw に続けて質問を入力してください".into());
                false
            }
            Some("btw") => self.ask_aside(arguments.to_string(), typed.clone()),
            _ => self.run_slash(session, typed.clone(), false),
        };
        if sent {
            self.chat.composer = text_editor::Content::new();
            self.complete();
        }
        true
    }

    fn run_slash(&mut self, session: String, command: String, followed: bool) -> bool {
        let params = json!({"session_id": session, "command": command});
        self.command_call("slash.exec", params, Asked::Slash { session, command, followed })
    }

    /// Whether the compression was sent: without a connection, it is not, and what was typed stays.
    fn compact(&mut self) -> bool {
        let Some(live) = &self.chat.live else { return false };
        let (session, generation) = (live.session_id.clone(), live.execution_generation.max(0) as u64);
        if self.mutate(session, Mutation::Compress, 0, Some(generation), false) {
            self.chat.notice = Some("会話を圧縮しています…".into());
            true
        } else {
            false
        }
    }

    /// The connection is gone, and with it the answers of what may have run: each conversation
    /// says so. Nothing is asked again by itself.
    pub(super) fn commands_disconnected(&mut self) {
        let lost: Vec<String> = self
            .calls
            .values()
            .filter_map(|call| match call {
                Call::Mutate { session, change: Mutation::Compress | Mutation::Branch(_) | Mutation::Rewind { .. }, .. } => Some(session.clone()),
                call => ran_for(call).map(str::to_string),
            })
            .collect();
        for session in lost {
            self.note(&session, UNCONFIRMED_COMMAND.into());
        }
    }

    pub(super) fn on_command(&mut self, asked: Asked, reply: Reply) -> Task<Msg> {
        let session = match &asked {
            Asked::Complete { session, .. }
            | Asked::Usage { session }
            | Asked::Checkpoints { session }
            | Asked::Diff { session, .. }
            | Asked::Restore { session }
            | Asked::Slash { session, .. }
            | Asked::Dispatch { session, .. } => session.clone(),
        };
        // With another conversation in front, what a command does still happens (an alias run, a
        // prompt sent), and what it says waits there; nothing shown here changes.
        let current = self.selected.as_deref() == Some(session.as_str());
        match (asked, reply) {
            // The one question at a time was for a conversation left since: ask for this one now.
            (Asked::Complete { .. }, _) if !current => self.complete(),
            (Asked::Usage { .. } | Asked::Checkpoints { .. } | Asked::Diff { .. }, _) if !current => {}
            (Asked::Complete { word, .. }, reply) => {
                self.commands.items = match &reply {
                    Reply::Value(result) => items(&word, result),
                    _ => Vec::new(),
                };
                self.commands.offered_for = Some(word);
                // The cursor may have gone on since.
                self.complete();
            }
            (Asked::Usage { .. }, Reply::Value(stats)) => self.commands.panel = Some(Panel::Usage(usage_text(&stats))),
            (Asked::Checkpoints { .. }, Reply::Value(result)) => {
                let list = checkpoints(&result);
                if result.get("enabled").and_then(Value::as_bool) == Some(false) {
                    self.chat.notice = Some("この Gateway ではチェックポイントが無効です".into());
                } else if list.is_empty() {
                    self.chat.notice = Some("戻せるチェックポイントがありません".into());
                } else {
                    self.commands.panel = Some(Panel::Checkpoints(list));
                }
            }
            (Asked::Diff { reference, .. }, Reply::Value(result)) => {
                if let Some(Panel::Checkpoint { reference: shown, diff, .. }) = &mut self.commands.panel {
                    if *shown == reference {
                        let said = ["diff", "text"].into_iter().filter_map(|k| result.get(k).and_then(Value::as_str));
                        let said = said.filter(|s| !s.is_empty()).next().unwrap_or("差分はありません");
                        *diff = Some(transcript::truncate(said, 8 * 1024).to_string());
                    }
                }
            }
            (Asked::Restore { .. }, Reply::Value(result)) => {
                if result.get("success").and_then(Value::as_bool) == Some(false) {
                    let why = result.get("error").and_then(Value::as_str).unwrap_or("理由は分かりません");
                    self.note(&session, format!("戻せませんでした（{why}）"));
                } else {
                    self.note(&session, "チェックポイントの状態に戻しました".into());
                    if current {
                        self.read_latest(&session, Fetch::Refresh);
                    }
                }
            }
            (Asked::Slash { command, followed, .. }, Reply::Failed(reason)) if reason != UNANSWERED => {
                // Refused, so it did not run: the other way of running a command is tried.
                let (name, arguments) = parse(&command).unwrap_or_default();
                let params = json!({"session_id": session, "name": name, "arg": arguments});
                self.command_call("command.dispatch", params, Asked::Dispatch { session, command: command.clone(), followed });
            }
            (Asked::Slash { command, followed, .. } | Asked::Dispatch { command, followed, .. }, Reply::Value(result)) => {
                return self.command_said(session, command, followed, &result);
            }
            (_, Reply::Failed(reason)) if reason == UNANSWERED => {
                self.note(&session, UNCONFIRMED_COMMAND.into());
                if current {
                    self.read_latest(&session, Fetch::Refresh);
                }
            }
            (_, Reply::Failed(reason)) => self.note(&session, format!("コマンドを実行できませんでした（{}）", say(&reason))),
            _ => {}
        }
        Task::none()
    }

    fn command_said(&mut self, session: String, command: String, followed: bool, result: &Value) -> Task<Msg> {
        let field = |key: &str| result.get(key).and_then(Value::as_str).unwrap_or_default();
        let (kind, target) = (field("type"), field("target"));
        if kind == "alias" && !followed && !target.is_empty() {
            let arguments = parse(&command).map_or("", |(_, a)| a);
            let next = format!("/{} {arguments}", target.trim_start_matches('/'));
            self.run_slash(session, next.trim_end().to_string(), true);
            return Task::none();
        }
        let current = self.selected.as_deref() == Some(session.as_str());
        let output = [field("output"), field("notice")].into_iter().find(|s| !s.is_empty());
        if let Some(output) = output.filter(|_| current) {
            // Shown as text, so without the marks that would have made it bold or code.
            let body = transcript::truncate(output, 8 * 1024).replace("**", "").replace('`', "");
            self.commands.panel = Some(Panel::Said { title: command.clone(), body });
        }
        let message = field("message");
        if matches!(kind, "send" | "skill") && !message.is_empty() {
            self.submit_to(session.clone(), message.to_string());
        } else if output.is_none() || !current {
            self.note(&session, format!("{command} を実行しました"));
        }
        self.read_list();
        if current {
            self.read_latest(&session, Fetch::Refresh);
        }
        Task::none()
    }

    /// Sends the prompt a command asked for to its conversation. Queued, so that it is never
    /// dropped or refused when something else was sent there meanwhile: an idle conversation
    /// starts it at once.
    fn submit_to(&mut self, session: String, text: String) {
        let params = json!({"session_id": session, "input_id": self.chat.new_id(), "text": text, "queued": true});
        // Its answer leaves what the composer is sending alone.
        let call = Call::Submit { session, text, files: String::new(), queued: true, composed: false, locks: false };
        self.call("prompt.submit", params, Decode::Value, call);
    }

    pub(super) fn command_update(&mut self, msg: CommandMsg) -> Task<Msg> {
        match msg {
            CommandMsg::Choose(item, word) => return self.choose(item, word),
            CommandMsg::ClosePanel => self.commands.panel = None,
            CommandMsg::Compact => {
                self.commands.panel = None;
                self.compact();
            }
            CommandMsg::Step(by) => return self.step_offers(by),
            CommandMsg::ChooseMarked => {
                if let Some(chosen) = self.offered(self.commands.marked.unwrap_or(0)) {
                    return self.command_update(chosen);
                }
            }
            CommandMsg::Checkpoint(at) => {
                if let Some(Panel::Checkpoints(list)) = &self.commands.panel {
                    if let Some((reference, label)) = list.get(at).cloned() {
                        self.commands.panel = Some(Panel::Checkpoint { reference, label, diff: None });
                    }
                }
            }
            CommandMsg::Rewind => {
                if let Some(Panel::Rewind { row, generation, .. }) = self.commands.panel {
                    self.commands.panel = None;
                    self.rewind(row, generation);
                }
            }
            CommandMsg::Diff | CommandMsg::Restore => {
                let (Some(Panel::Checkpoint { reference, .. }), Some(live)) = (&self.commands.panel, &self.chat.live) else {
                    return Task::none();
                };
                let (reference, session, idle) = (reference.clone(), live.session_id.clone(), !live.running && !live.waiting());
                let params = json!({"session_id": session, "hash": reference});
                if matches!(msg, CommandMsg::Diff) {
                    self.command_call("rollback.diff", params, Asked::Diff { session, reference });
                } else if !idle {
                    self.chat.notice = Some("返信が終わってから戻してください".into());
                } else if self.command_call("rollback.restore", params, Asked::Restore { session }) {
                    self.commands.panel = None;
                }
            }
        }
        Task::none()
    }

    /// What the completion's button in this place asks for.
    pub(super) fn offered(&self, at: usize) -> Option<CommandMsg> {
        Some(CommandMsg::Choose(self.commands.items.get(at)?.clone(), self.commands.offered_for.clone()?))
    }

    /// Puts a completion where its word is.
    fn choose(&mut self, item: Item, word: Word) -> Task<Msg> {
        // The cursor may have left the word the chips were offered for. It is measured in the
        // editor's own text, which is what is replaced: a word still being composed is not in it
        // yet, and choosing waits for the keyboard to enter it.
        if word_at(&self.chat.composer, "").as_ref() != Some(&word) {
            self.complete();
            return Task::none();
        }
        match word {
            Word::Command(_) => {
                self.chat.composer = text_editor::Content::with_text(&format!("{} ", item.insert));
                self.chat.composer.perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
            }
            Word::Path { line, start, end, .. } => {
                let mut lines: Vec<String> = self.chat.composer.text().split('\n').map(str::to_string).collect();
                let Some(held) = lines.get_mut(line) else { return Task::none() };
                // A folder, or a kind such as "@file:", goes on being completed.
                let open = item.insert.ends_with('/') || item.insert.ends_with(':');
                let space = if open || held[end..].starts_with(' ') { "" } else { " " };
                held.replace_range(start..end, &format!("{}{space}", item.insert));
                let column = start + item.insert.len() + usize::from(!open);
                self.chat.composer = text_editor::Content::with_text(&lines.join("\n"));
                self.chat.composer.move_to(Cursor { position: Position { line, column }, selection: None });
            }
        }
        self.complete();
        operation::focus(composer_id())
    }

    /// How tall what is offered above the composer may be: a phone on its side with the keyboard up
    /// has little to spare, and the composer stays.
    pub(super) fn above_height(&self) -> f32 {
        (self.visible_height() - PANEL_REST).clamp(PANEL_HEIGHT.0, PANEL_HEIGHT.1)
    }

    pub(super) fn offer_height(&self) -> f32 {
        if self.opts.touch { 46.0 } else { 30.0 }
    }

    /// Whether completions are shown, and whether the arrow keys are on one.
    pub(super) fn offering(&self) -> (bool, bool) {
        (!self.commands.items.is_empty(), self.commands.marked.is_some())
    }

    /// Puts the completions away until the word changes. True if there were some.
    pub(super) fn close_offers(&mut self) -> bool {
        self.commands.marked = None;
        !std::mem::take(&mut self.commands.items).is_empty()
    }

    fn step_offers(&mut self, by: i32) -> Task<Msg> {
        let count = self.commands.items.len();
        if count == 0 {
            return Task::none();
        }
        let next = match self.commands.marked {
            None if by > 0 => 0,
            None => count - 1,
            // Around the ends, as in other lists of completions.
            Some(at) => (at as i32 + by).rem_euclid(count as i32) as usize,
        };
        self.commands.marked = Some(next);
        let y = (next as f32 * self.offer_height() - self.above_height() * 0.35).max(0.0);
        operation::scroll_to(offers_id(), scrollable::AbsoluteOffset { x: 0.0, y })
    }

    /// What goes above the composer: the panel a command opened, and the completions.
    pub(super) fn command_view(&self) -> Option<Element<'_, Msg>> {
        let mut parts = Column::new().spacing(6);
        let mut any = false;
        if let Some(panel) = &self.commands.panel {
            parts = parts.push(self.panel_view(panel));
            any = true;
        }
        if !self.commands.items.is_empty() {
            let mut list = Column::new().width(Fill);
            for (at, item) in self.commands.items.iter().enumerate() {
                if let Some(choose) = self.offered(at) {
                    let marked = self.commands.marked == Some(at);
                    list = list.push(self.completion(item, Msg::Command(choose), marked));
                }
            }
            let list = scrollable(list).id(offers_id()).width(Fill);
            let list = container(list).max_height(self.above_height()).width(Fill).style(container::bordered_box);
            // A flick on them scrolls them, not the conversation behind.
            let list = if self.opts.touch { crate::touch::on_hold(list, Msg::OffersTouched) } else { list.into() };
            parts = parts.push(list);
            any = true;
        }
        any.then(|| parts.into())
    }

    /// A completion and what it does. By touch it is chosen when a finger that came down on it lifts
    /// without having moved, wherever the row is by then: the touch first makes the keyboard
    /// enter what it was composing, and putting its suggestions away moves everything.
    fn completion<'a>(&self, item: &'a Item, msg: Msg, marked: bool) -> Element<'a, Msg> {
        let name = text(item.label.as_str()).size(14).wrapping(text::Wrapping::None);
        let about = text(item.about.as_str()).size(13).style(text::secondary).wrapping(text::Wrapping::None);
        let line = row![name, about].spacing(12).align_y(iced::Alignment::Center);
        if !self.opts.touch {
            return self.offer(line, msg, marked, self.offer_height());
        }
        let face = container(line).align_y(iced::alignment::Vertical::Center).height(self.offer_height()).width(Fill).padding([0, 12]).clip(true);
        crate::access::pressable(mouse_area(face).on_press(Msg::Tap(Box::new(msg))))
    }

    fn panel_view<'a>(&'a self, panel: &'a Panel) -> Element<'a, Msg> {
        let msg = Msg::Command;
        let small = |label: &'static str, of: CommandMsg| self.action(text(label).size(13), Msg::Command(of), [3, 8]);
        let (title, body): (&str, Element<'a, Msg>) = match panel {
            Panel::Said { title, body } => (title, text(body.as_str()).size(13).wrapping(text::Wrapping::WordOrGlyph).into()),
            Panel::Usage(lines) => ("使用量", column![text(lines.as_str()).size(13), small("会話を圧縮", CommandMsg::Compact)].spacing(6).into()),
            Panel::Checkpoints(list) => {
                let mut rows = Column::new().spacing(2);
                for (at, (_, label)) in list.iter().enumerate() {
                    let label = text(label.as_str()).size(13).wrapping(text::Wrapping::WordOrGlyph);
                    rows = rows.push(self.tappable(label, msg(CommandMsg::Checkpoint(at)), false, Fill, self.target([3, 6], [10, 6])));
                }
                ("戻す先を選ぶ", rows.into())
            }
            Panel::Checkpoint { label, diff, .. } => {
                let mut held = column![text(label.as_str()).size(13).wrapping(text::Wrapping::WordOrGlyph)].spacing(6);
                held = held.push(row![small("差分を見る", CommandMsg::Diff), small("この状態に戻す", CommandMsg::Restore)].spacing(6));
                if let Some(diff) = diff {
                    held = held.push(text(diff.as_str()).size(12).font(Font::MONOSPACE).wrapping(text::Wrapping::WordOrGlyph));
                }
                ("チェックポイント", held.into())
            }
            Panel::Rewind { said, .. } => {
                let about = "この発言と、それより後のやり取りを会話から取り除きます。変更されたファイルは元に戻りません。";
                let said = transcript::truncate(said.trim(), 200);
                let mut held = column![text(about).size(13)].spacing(6);
                if !said.is_empty() {
                    held = held.push(text(said).size(13).style(text::secondary).wrapping(text::Wrapping::WordOrGlyph));
                }
                ("発言を取り消しますか？", held.push(small("取り消す", CommandMsg::Rewind)).into())
            }
        };
        self.card(title, msg(CommandMsg::ClosePanel), body)
    }

    pub(super) fn show_rewind(&mut self, row: i64, said: String, generation: u64) {
        self.commands.panel = Some(Panel::Rewind { row, said, generation });
    }

    /// Closes the panel: `true` when one was open.
    pub(super) fn close_panel(&mut self) -> bool {
        self.commands.panel.take().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_is_told_from_a_path_and_from_prose() {
        assert_eq!(parse("/usage"), Some(("usage", "")));
        assert_eq!(parse("  /title new name "), Some(("title", "new name")));
        assert_eq!((parse("/etc/hosts"), parse("/"), parse("see /usage"), parse("/説明")), (None, None, None, None));
    }

    #[test]
    fn a_reference_is_the_at_word_under_the_cursor() {
        assert_eq!(reference_at("見て @src/ma と", "見て @src/ma".len()), Some(("見て ".len(), "見て @src/ma".len())));
        assert_eq!(reference_at("@", 1), Some((0, 1)));
        assert_eq!((reference_at("a@b", 3), reference_at("@a b", 4), reference_at("", 9)), (None, None, None));
    }

    #[test]
    fn a_word_being_composed_counts_as_typed() {
        let empty = text_editor::Content::new();
        assert_eq!(word_at(&empty, "/co"), Some(Word::Command("/co".into())));
        let mut content = text_editor::Content::with_text("見て @");
        content.perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        let start = "見て ".len();
        assert_eq!(word_at(&content, "src"), Some(Word::Path { word: "@src".into(), line: 0, start, end: start + 4 }));
        assert_eq!(word_at(&empty, "こんにちは"), None);
    }

    #[test]
    fn completions_put_this_clients_commands_first_once_one_is_named() {
        let result = json!({"items": [{"text": "compose"}, {"text": "compact"}, {"text": ""}]});
        let labels = |typed: &str| items(&Word::Command(typed.into()), &result).into_iter().map(|i| i.insert).collect::<Vec<_>>();
        assert_eq!(labels("/co"), ["/compact", "/compose"]);
        assert_eq!(labels("/"), ["/compose", "/compact", "/usage", "/rollback", "/undo", "/btw", "/tasks"]);
        let said = json!({"items": [{"text": "/review", "display": "review", "meta": "Review  the\n diff"}, {"text": "/usage", "meta": "Show usage"}]});
        let about: Vec<_> = items(&Word::Command("/".into()), &said).into_iter().map(|i| i.about).collect();
        assert_eq!(about[0], "Review the diff");
        assert!(about[1].contains("トークン"), "this client's own words");
    }

    #[test]
    fn the_arrows_mark_a_completion_and_choosing_it_writes_it() {
        let mut app = App::new(Options::default(), Instant::now()).0;
        app.chat.composer = text_editor::Content::with_text("/");
        app.chat.composer.perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        let _ = app.update(Msg::Command(CommandMsg::Step(1)));
        assert_eq!(app.commands.marked, None, "nothing is offered");
        app.commands.items = items(&Word::Command("/".into()), &json!({"items": [{"text": "/one"}, {"text": "/two"}]}));
        app.commands.offered_for = Some(Word::Command("/".into()));
        let marks = |app: &mut App, by| {
            let _ = app.update(Msg::Command(CommandMsg::Step(by)));
            app.commands.marked
        };
        let first = app.commands.marked;
        assert_eq!(marks(&mut app, 1), Some(first.map_or(0, |at| at + 1)));
        while app.commands.marked != Some(1) {
            let _ = marks(&mut app, 1);
        }
        let _ = app.update(Msg::Command(CommandMsg::ChooseMarked));
        assert_eq!(app.chat.composer.text().trim_end(), "/two");
        assert_eq!(app.offering(), (false, false));
    }

    #[test]
    fn usage_and_checkpoints_are_said_in_full() {
        let said = usage_text(&json!({"model": "m", "input_tokens": 200, "output_tokens": 40, "context_tokens": 500, "context_length": 1000}));
        assert_eq!(said, "モデル: m\n入力: 200 トークン\n出力: 40 トークン\n合計: 240 トークン\nコンテキスト: 50%（500 / 1000）");
        let list = checkpoints(&json!({"checkpoints": [{"hash": "abc", "message": "before edit"}, {"message": "no reference"}]}));
        assert_eq!(list, [("abc".to_string(), "#1 · before edit".to_string())]);
    }
}
