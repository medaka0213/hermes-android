//! Slash commands, the completion of commands and `@` references, and the panel that shows what a
//! command said: its output, the usage of the context, and the checkpoints to roll back to.

use iced::widget::text_editor::{Cursor, Position};
use iced::widget::{
    Column, Row, column, container, mouse_area, row, scrollable, text, text_editor,
};
use serde_json::Value;

use hermes_core::gateway::UNANSWERED;

use super::chat::composer_id;
use super::list::Mutation;
use super::*;

/// How many completions are offered at once.
const SHOWN: usize = 12;
/// The commands this client runs itself; the Gateway's own are offered besides them.
const BUILT_IN: [&str; 3] = ["/compact", "/usage", "/rollback"];
/// How tall a panel's contents are at most, and at least where the window is short.
const PANEL_HEIGHT: (f32, f32) = (48.0, 220.0);
/// What the panel leaves of the window for the title, its own heading and the composer.
const PANEL_REST: f32 = 190.0;

#[derive(Debug, Default)]
pub(super) struct Commands {
    /// What can complete the word at the cursor.
    items: Vec<Item>,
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
    /// Shown on the chip.
    label: String,
    /// What takes the word's place.
    insert: String,
}

/// The word at the cursor that can be completed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Word {
    /// The composer holds only the start of a command.
    Command(String),
    /// An `@` reference, at these bytes of the cursor's line.
    Path {
        word: String,
        line: usize,
        start: usize,
        end: usize,
    },
}

#[derive(Debug)]
enum Panel {
    /// What a command said.
    Said {
        title: String,
        body: String,
    },
    Usage(String),
    /// The checkpoints as (reference, label).
    Checkpoints(Vec<(String, String)>),
    Checkpoint {
        reference: String,
        label: String,
        diff: Option<String>,
    },
}

/// The conversation a call of a command was made for, when its answer may mean something ran.
pub(super) fn ran_for(call: &Call) -> Option<&str> {
    match call {
        Call::Command(
            Asked::Slash { session, .. }
            | Asked::Dispatch { session, .. }
            | Asked::Restore { session },
        ) => Some(session),
        _ => None,
    }
}

/// Said where a command's answer did not come.
pub(super) const UNCONFIRMED_COMMAND: &str = "結果を確認できませんでした。会話を確かめてください";

/// A call made for a command or a completion.
#[derive(Debug, Clone)]
pub(super) enum Asked {
    Complete {
        session: String,
        word: Word,
    },
    Usage {
        session: String,
    },
    Checkpoints {
        session: String,
    },
    Diff {
        session: String,
        reference: String,
    },
    Restore {
        session: String,
    },
    /// `followed`: an alias led here, so it is not followed again.
    Slash {
        session: String,
        command: String,
        followed: bool,
    },
    Dispatch {
        session: String,
        command: String,
        followed: bool,
    },
}

#[derive(Debug, Clone)]
pub enum CommandMsg {
    /// Takes a completion, offered for this word. Both are kept as they were when the button was
    /// drawn: the touch that presses it makes the keyboard enter what it was composing, and the
    /// completions are asked for anew meanwhile.
    Choose(Item, Word),
    ClosePanel,
    Compact,
    Checkpoint(usize),
    Diff,
    Restore,
}

/// `/name` or `/name arguments`, as typed to run a command. A path such as `/etc/hosts` is text.
pub(super) fn parse(text: &str) -> Option<(&str, &str)> {
    let text = text.trim();
    let rest = text.strip_prefix('/')?;
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || "_:-".contains(c)))
        .unwrap_or(rest.len());
    let (name, arguments) = rest.split_at(end);
    (!name.is_empty() && arguments.chars().next().is_none_or(char::is_whitespace))
        .then(|| (name, arguments.trim()))
}

/// The word of `line` that ends at byte `column` and starts an `@` reference.
fn reference_at(line: &str, column: usize) -> Option<(usize, usize)> {
    let column = (0..=column.min(line.len()))
        .rev()
        .find(|&i| line.is_char_boundary(i))?;
    let start = line[..column].rfind(char::is_whitespace).map_or(0, |i| {
        i + line[i..].chars().next().map_or(1, char::len_utf8)
    });
    if !line[start..column].starts_with('@') {
        return None;
    }
    let end = line[column..]
        .find(char::is_whitespace)
        .map_or(line.len(), |i| column + i);
    Some((start, end))
}

/// The word at the cursor, with `preedit` taken as typed there: a keyboard composes a word
/// before it enters it, and a finger coming down on a completion enters it first.
fn word_at(content: &text_editor::Content, preedit: &str) -> Option<Word> {
    let Position { line, column } = content.cursor().position;
    // Empty lines at the end stay: the cursor may be on one of them.
    let mut lines: Vec<String> = content.text().split('\n').map(str::to_string).collect();
    let held = lines.get_mut(line)?;
    let column = (0..=column.min(held.len()))
        .rev()
        .find(|&i| held.is_char_boundary(i))?;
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
    Some(Word::Path {
        word,
        line,
        start,
        end,
    })
}

fn items(word: &Word, result: &Value) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    let add = |out: &mut Vec<Item>, value: &str| {
        let insert = match word {
            Word::Command(_) if !value.starts_with('/') => format!("/{value}"),
            Word::Path { .. } if !value.starts_with('@') => format!("@{value}"),
            _ => value.to_string(),
        };
        if !value.is_empty() && out.len() < SHOWN && !out.iter().any(|i| i.insert == insert) {
            out.push(Item {
                label: insert.clone(),
                insert,
            });
        }
    };
    // This client's own come first: the Gateway's list is long.
    if let Word::Command(typed) = word {
        for built in BUILT_IN
            .iter()
            .filter(|b| b.starts_with(typed.as_str()) && typed.len() > 1)
        {
            add(&mut out, built);
        }
    }
    for item in result
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        add(
            &mut out,
            item.get("text").and_then(Value::as_str).unwrap_or_default(),
        );
    }
    if let Word::Command(typed) = word {
        for built in BUILT_IN.iter().filter(|b| b.starts_with(typed.as_str())) {
            add(&mut out, built);
        }
    }
    out
}

fn number(value: &Value, key: &str) -> i64 {
    value.get(key).and_then(Value::as_i64).unwrap_or(0)
}

fn usage_text(stats: &Value) -> String {
    let mut lines = Vec::new();
    if let Some(model) = stats
        .get("model")
        .and_then(Value::as_str)
        .filter(|m| !m.is_empty())
    {
        lines.push(format!("モデル: {model}"));
    }
    let (input, output) = (
        number(stats, "input_tokens"),
        number(stats, "output_tokens"),
    );
    lines.push(format!("入力: {input} トークン"));
    lines.push(format!("出力: {output} トークン"));
    if number(stats, "reasoning_tokens") > 0 {
        lines.push(format!(
            "推論: {} トークン",
            number(stats, "reasoning_tokens")
        ));
    }
    let total = stats
        .get("total_tokens")
        .and_then(Value::as_i64)
        .filter(|t| *t > 0)
        .unwrap_or(input + output);
    lines.push(format!("合計: {total} トークン"));
    let (used, length) = (
        number(stats, "context_tokens").max(number(stats, "last_prompt_tokens")),
        number(stats, "context_length"),
    );
    if length > 0 {
        lines.push(format!(
            "コンテキスト: {}%（{used} / {length}）",
            (used * 100 / length).min(100)
        ));
    }
    if number(stats, "compression_count") > 0 {
        lines.push(format!("圧縮: {} 回", number(stats, "compression_count")));
    }
    lines.join("\n")
}

fn checkpoints(result: &Value) -> Vec<(String, String)> {
    let listed = result
        .get("checkpoints")
        .and_then(Value::as_array)
        .into_iter()
        .flatten();
    listed
        .enumerate()
        .filter_map(|(at, checkpoint)| {
            let field = |key: &str| {
                checkpoint
                    .get(key)
                    .and_then(Value::as_str)
                    .filter(|v| !v.is_empty())
            };
            let reference = field("hash").or_else(|| field("id"))?.to_string();
            let label = field("message")
                .or_else(|| field("label"))
                .unwrap_or(&reference);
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
        }
        let Some(word) = word else {
            self.commands.offered_for = None;
            return;
        };
        let asking = self
            .calls
            .values()
            .any(|c| matches!(c, Call::Command(Asked::Complete { .. })));
        if asking || self.commands.offered_for.as_ref() == Some(&word) {
            return;
        }
        let Some(live) = &self.chat.live else { return };
        let session = live.session_id.clone();
        let (method, params) = match &word {
            Word::Command(typed) => (
                "complete.slash",
                json!({"session_id": session, "text": typed}),
            ),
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
        let Some((name, arguments)) = parse(&typed) else {
            return false;
        };
        if self.chat.has_attachments() {
            self.chat.notice =
                Some("コマンドは、実行中でなく添付画像がないときに使えます。".into());
            return true;
        }
        let Some(live) = &self.chat.live else {
            return true;
        };
        let (session, idle) = (live.session_id.clone(), !live.running && !live.waiting());
        let built_in = arguments.is_empty().then_some(name);
        if !idle && built_in != Some("usage") {
            self.chat.notice = Some("返信が終わってからコマンドを実行してください".into());
            return true;
        }
        let sent = match built_in {
            Some("usage") => self.command_call(
                "session.stats",
                json!({"session_id": session}),
                Asked::Usage {
                    session: session.clone(),
                },
            ),
            Some("compact") => self.compact(),
            Some("rollback") => self.command_call(
                "rollback.list",
                json!({"session_id": session}),
                Asked::Checkpoints {
                    session: session.clone(),
                },
            ),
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
        self.command_call(
            "slash.exec",
            params,
            Asked::Slash {
                session,
                command,
                followed,
            },
        )
    }

    /// Whether the compression was sent: without a connection, it is not, and what was typed stays.
    fn compact(&mut self) -> bool {
        let Some(live) = &self.chat.live else {
            return false;
        };
        let (session, generation) = (
            live.session_id.clone(),
            live.execution_generation.max(0) as u64,
        );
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
                Call::Mutate {
                    session,
                    change: list::Mutation::Compress | list::Mutation::Branch(_),
                    ..
                } => Some(session.clone()),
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
            (Asked::Usage { .. } | Asked::Checkpoints { .. } | Asked::Diff { .. }, _)
                if !current => {}
            (Asked::Complete { word, .. }, reply) => {
                self.commands.items = match &reply {
                    Reply::Value(result) => items(&word, result),
                    _ => Vec::new(),
                };
                self.commands.offered_for = Some(word);
                // The cursor may have gone on since.
                self.complete();
            }
            (Asked::Usage { .. }, Reply::Value(stats)) => {
                self.commands.panel = Some(Panel::Usage(usage_text(&stats)))
            }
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
                if let Some(Panel::Checkpoint {
                    reference: shown,
                    diff,
                    ..
                }) = &mut self.commands.panel
                {
                    if *shown == reference {
                        let said = ["diff", "text"]
                            .into_iter()
                            .filter_map(|k| result.get(k).and_then(Value::as_str));
                        let said = said
                            .filter(|s| !s.is_empty())
                            .next()
                            .unwrap_or("差分はありません");
                        *diff = Some(transcript::truncate(said, 8 * 1024).to_string());
                    }
                }
            }
            (Asked::Restore { .. }, Reply::Value(result)) => {
                if result.get("success").and_then(Value::as_bool) == Some(false) {
                    let why = result
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("理由は分かりません");
                    self.note(&session, format!("戻せませんでした（{why}）"));
                } else {
                    self.note(&session, "チェックポイントの状態に戻しました".into());
                    if current {
                        self.read_latest(&session, Fetch::Refresh);
                    }
                }
            }
            (
                Asked::Slash {
                    command, followed, ..
                },
                Reply::Failed(reason),
            ) if reason != UNANSWERED => {
                // Refused, so it did not run: the other way of running a command is tried.
                let (name, arguments) = parse(&command).unwrap_or_default();
                let params = json!({"session_id": session, "name": name, "arg": arguments});
                self.command_call(
                    "command.dispatch",
                    params,
                    Asked::Dispatch {
                        session,
                        command: command.clone(),
                        followed,
                    },
                );
            }
            (
                Asked::Slash {
                    command, followed, ..
                }
                | Asked::Dispatch {
                    command, followed, ..
                },
                Reply::Value(result),
            ) => {
                return self.command_said(session, command, followed, &result);
            }
            (_, Reply::Failed(reason)) if reason == UNANSWERED => {
                self.note(&session, UNCONFIRMED_COMMAND.into());
                if current {
                    self.read_latest(&session, Fetch::Refresh);
                }
            }
            (_, Reply::Failed(reason)) => self.note(
                &session,
                format!("コマンドを実行できませんでした（{reason}）"),
            ),
            _ => {}
        }
        Task::none()
    }

    fn command_said(
        &mut self,
        session: String,
        command: String,
        followed: bool,
        result: &Value,
    ) -> Task<Msg> {
        let field = |key: &str| result.get(key).and_then(Value::as_str).unwrap_or_default();
        let (kind, target) = (field("type"), field("target"));
        if kind == "alias" && !followed && !target.is_empty() {
            let arguments = parse(&command).map_or("", |(_, a)| a);
            let next = format!("/{} {arguments}", target.trim_start_matches('/'));
            self.run_slash(session, next.trim_end().to_string(), true);
            return Task::none();
        }
        let current = self.selected.as_deref() == Some(session.as_str());
        let output = [field("output"), field("notice")]
            .into_iter()
            .find(|s| !s.is_empty());
        if let Some(output) = output.filter(|_| current) {
            // Shown as text, so without the marks that would have made it bold or code.
            let body = transcript::truncate(output, 8 * 1024)
                .replace("**", "")
                .replace('`', "");
            self.commands.panel = Some(Panel::Said {
                title: command.clone(),
                body,
            });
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
        let call = Call::Submit {
            session,
            text,
            queued: true,
            composed: false,
            locks: false,
        };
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
            CommandMsg::Checkpoint(at) => {
                if let Some(Panel::Checkpoints(list)) = &self.commands.panel {
                    if let Some((reference, label)) = list.get(at).cloned() {
                        self.commands.panel = Some(Panel::Checkpoint {
                            reference,
                            label,
                            diff: None,
                        });
                    }
                }
            }
            CommandMsg::Diff | CommandMsg::Restore => {
                let (Some(Panel::Checkpoint { reference, .. }), Some(live)) =
                    (&self.commands.panel, &self.chat.live)
                else {
                    return Task::none();
                };
                let (reference, session, idle) = (
                    reference.clone(),
                    live.session_id.clone(),
                    !live.running && !live.waiting(),
                );
                let params = json!({"session_id": session, "hash": reference});
                if matches!(msg, CommandMsg::Diff) {
                    self.command_call("rollback.diff", params, Asked::Diff { session, reference });
                } else if !idle {
                    self.chat.notice = Some("返信が終わってから戻してください".into());
                } else if self.command_call("rollback.restore", params, Asked::Restore { session })
                {
                    self.commands.panel = None;
                }
            }
        }
        Task::none()
    }

    /// What the completion's button in this place asks for.
    pub(super) fn offered(&self, at: usize) -> Option<CommandMsg> {
        Some(CommandMsg::Choose(
            self.commands.items.get(at)?.clone(),
            self.commands.offered_for.clone()?,
        ))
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
                self.chat
                    .composer
                    .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
            }
            Word::Path {
                line, start, end, ..
            } => {
                let mut lines: Vec<String> = self
                    .chat
                    .composer
                    .text()
                    .split('\n')
                    .map(str::to_string)
                    .collect();
                let Some(held) = lines.get_mut(line) else {
                    return Task::none();
                };
                // A folder, or a kind such as "@file:", goes on being completed.
                let open = item.insert.ends_with('/') || item.insert.ends_with(':');
                let space = if open || held[end..].starts_with(' ') {
                    ""
                } else {
                    " "
                };
                held.replace_range(start..end, &format!("{}{space}", item.insert));
                let column = start + item.insert.len() + usize::from(!open);
                self.chat.composer = text_editor::Content::with_text(&lines.join("\n"));
                self.chat.composer.move_to(Cursor {
                    position: Position { line, column },
                    selection: None,
                });
            }
        }
        self.complete();
        operation::focus(composer_id())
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
            let mut chips = Row::new().spacing(4);
            for (at, item) in self.commands.items.iter().enumerate() {
                if let Some(choose) = self.offered(at) {
                    chips = chips.push(self.chip(item.label.as_str(), Msg::Command(choose)));
                }
            }
            parts = parts.push(
                scrollable(chips).direction(scrollable::Direction::Horizontal(
                    scrollable::Scrollbar::hidden(),
                )),
            );
            any = true;
        }
        any.then(|| parts.into())
    }

    /// A completion's button. By touch it is chosen when a finger that came down on it lifts
    /// without having moved, wherever the button is by then: the touch first makes the keyboard
    /// enter what it was composing, and putting its suggestions away moves everything.
    fn chip<'a>(&self, label: &'a str, msg: Msg) -> Element<'a, Msg> {
        if !self.opts.touch {
            return self.action(text(label).size(12), msg, [3, 8]);
        }
        let filled = |theme: &iced::Theme| {
            let pair = theme.extended_palette().primary.base;
            container::Style {
                background: Some(pair.color.into()),
                text_color: Some(pair.text),
                border: iced::border::rounded(2),
                ..container::Style::default()
            }
        };
        let face = container(text(label).size(12))
            .padding(self.target([3, 8], [10, 12]))
            .style(filled);
        crate::access::pressable(mouse_area(face).on_press(Msg::Tap(Box::new(msg))))
    }

    fn panel_view<'a>(&'a self, panel: &'a Panel) -> Element<'a, Msg> {
        let msg = Msg::Command;
        let small = |label: &'static str, of: CommandMsg| {
            self.action(text(label).size(12), Msg::Command(of), [3, 8])
        };
        let (title, body): (&str, Element<'a, Msg>) = match panel {
            Panel::Said { title, body } => (
                title,
                text(body.as_str())
                    .size(13)
                    .wrapping(text::Wrapping::WordOrGlyph)
                    .into(),
            ),
            Panel::Usage(lines) => (
                "使用量",
                column![
                    text(lines.as_str()).size(13),
                    small("会話を圧縮", CommandMsg::Compact)
                ]
                .spacing(6)
                .into(),
            ),
            Panel::Checkpoints(list) => {
                let mut rows = Column::new().spacing(2);
                for (at, (_, label)) in list.iter().enumerate() {
                    let label = text(label.as_str())
                        .size(13)
                        .wrapping(text::Wrapping::WordOrGlyph);
                    rows = rows.push(self.tappable(
                        label,
                        msg(CommandMsg::Checkpoint(at)),
                        false,
                        Fill,
                        self.target([3, 6], [10, 6]),
                    ));
                }
                ("戻す先を選ぶ", rows.into())
            }
            Panel::Checkpoint { label, diff, .. } => {
                let mut held = column![
                    text(label.as_str())
                        .size(13)
                        .wrapping(text::Wrapping::WordOrGlyph)
                ]
                .spacing(6);
                held = held.push(
                    row![
                        small("差分を見る", CommandMsg::Diff),
                        small("この状態に戻す", CommandMsg::Restore)
                    ]
                    .spacing(6),
                );
                if let Some(diff) = diff {
                    held = held.push(
                        text(diff.as_str())
                            .size(11)
                            .font(Font::MONOSPACE)
                            .wrapping(text::Wrapping::WordOrGlyph),
                    );
                }
                ("チェックポイント", held.into())
            }
        };
        let head = row![
            text(title).size(13).width(Fill),
            small("閉じる", CommandMsg::ClosePanel)
        ]
        .align_y(iced::Alignment::Center);
        let scroller =
            scrollable(container(body).width(Fill).padding([0, 10])).height(Length::Shrink);
        // A phone on its side with the keyboard up has little to spare: the composer stays.
        let visible = self.height - self.insets.top - self.insets.bottom;
        let tallest = (visible - PANEL_REST).clamp(PANEL_HEIGHT.0, PANEL_HEIGHT.1);
        let held = column![head, container(scroller).max_height(tallest)].spacing(6);
        container(held)
            .padding(8)
            .width(Fill)
            .style(container::bordered_box)
            .into()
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
        assert_eq!(
            (
                parse("/etc/hosts"),
                parse("/"),
                parse("see /usage"),
                parse("/説明")
            ),
            (None, None, None, None)
        );
    }

    #[test]
    fn a_reference_is_the_at_word_under_the_cursor() {
        assert_eq!(
            reference_at("見て @src/ma と", "見て @src/ma".len()),
            Some(("見て ".len(), "見て @src/ma".len()))
        );
        assert_eq!(reference_at("@", 1), Some((0, 1)));
        assert_eq!(
            (
                reference_at("a@b", 3),
                reference_at("@a b", 4),
                reference_at("", 9)
            ),
            (None, None, None)
        );
    }

    #[test]
    fn a_word_being_composed_counts_as_typed() {
        let empty = text_editor::Content::new();
        assert_eq!(word_at(&empty, "/co"), Some(Word::Command("/co".into())));
        let mut content = text_editor::Content::with_text("見て @");
        content.perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        let start = "見て ".len();
        assert_eq!(
            word_at(&content, "src"),
            Some(Word::Path {
                word: "@src".into(),
                line: 0,
                start,
                end: start + 4
            })
        );
        assert_eq!(word_at(&empty, "こんにちは"), None);
    }

    #[test]
    fn completions_put_this_clients_commands_first_once_one_is_named() {
        let result = json!({"items": [{"text": "compose"}, {"text": "compact"}, {"text": ""}]});
        let labels = |typed: &str| {
            items(&Word::Command(typed.into()), &result)
                .into_iter()
                .map(|i| i.insert)
                .collect::<Vec<_>>()
        };
        assert_eq!(labels("/co"), ["/compact", "/compose"]);
        assert_eq!(labels("/"), ["/compose", "/compact", "/usage", "/rollback"]);
    }

    #[test]
    fn usage_and_checkpoints_are_said_in_full() {
        let said = usage_text(
            &json!({"model": "m", "input_tokens": 200, "output_tokens": 40, "context_tokens": 500, "context_length": 1000}),
        );
        assert_eq!(
            said,
            "モデル: m\n入力: 200 トークン\n出力: 40 トークン\n合計: 240 トークン\nコンテキスト: 50%（500 / 1000）"
        );
        let list = checkpoints(
            &json!({"checkpoints": [{"hash": "abc", "message": "before edit"}, {"message": "no reference"}]}),
        );
        assert_eq!(list, [("abc".to_string(), "#1 · before edit".to_string())]);
    }
}
