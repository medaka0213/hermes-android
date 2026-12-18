//! What can be done with one message: its time, and copying, editing, asking again and branching.

use iced::widget::{Row, row, text, text_editor};

use super::chat::composer_id;
use super::list::Mutation;
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageOp {
    /// Puts the message back in the composer.
    Edit,
    /// Sends the prompt before this reply again.
    Regenerate,
    /// Makes a conversation of this one up to this reply.
    Branch,
    /// Shows the message to copy parts of it.
    Select,
}

impl App {
    /// The line under a message: when it was said, and what can be done with it. The buttons
    /// are there whether or not they can act now (a row keeps its height); one that cannot says why.
    pub(super) fn message_actions<'a>(&'a self, entry: &'a Entry) -> Option<Element<'a, Msg>> {
        if !has_actions(entry) {
            return None;
        }
        let button = |label: &'static str, msg: Msg| {
            let label = text(label).size(12).style(text::secondary);
            self.tappable(
                label,
                msg,
                false,
                Length::Shrink,
                self.target([2, 6], [8, 10]),
            )
        };
        let mut line = Row::new().spacing(4).align_y(iced::Alignment::Center);
        if let Some(said) = clock::said(entry.at) {
            line = line.push(text(said).size(11).style(text::secondary));
        }
        line = line.push(button("コピー", Msg::CopyEntry(entry.key)));
        line = line.push(button("選択", Msg::Message(MessageOp::Select, entry.key)));
        if entry.role == Role::User {
            line = line.push(button("編集", Msg::Message(MessageOp::Edit, entry.key)));
            return Some(row![iced::widget::space::horizontal(), line].into());
        }
        line = line.push(button(
            "再生成",
            Msg::Message(MessageOp::Regenerate, entry.key),
        ));
        // A row the server does not have yet cannot be branched from.
        if !transcript::synthetic(entry.key) {
            line = line.push(button("分岐", Msg::Message(MessageOp::Branch, entry.key)));
        }
        Some(line.into())
    }

    pub(super) fn on_message(&mut self, op: MessageOp, key: i64) -> Task<Msg> {
        let Some(thread) = &self.thread else {
            return Task::none();
        };
        let Some(at) = thread.entries.iter().position(|e| e.key == key) else {
            return Task::none();
        };
        match op {
            MessageOp::Edit => {
                let said = thread.entries[at].text.clone();
                return self.edit(said);
            }
            MessageOp::Regenerate => {
                let asked = thread.entries[..at]
                    .iter()
                    .rev()
                    .find(|e| e.role == Role::User);
                match asked {
                    Some(entry) if entry.text.trim().is_empty() => {
                        self.chat.notice = Some("画像だけの発言は再生成できません".into());
                    }
                    Some(entry) => return self.send_again(entry.text.clone()),
                    None => {
                        self.chat.notice =
                            Some("再生成するには、前の発言まで読み込んでください".into())
                    }
                }
            }
            MessageOp::Branch => self.branch(key),
            MessageOp::Select => {
                let said = thread.entries[at].text.clone();
                self.select_text(said);
            }
        }
        Task::none()
    }

    /// The message goes into the composer, after anything typed and not sent.
    fn edit(&mut self, said: String) -> Task<Msg> {
        if self.chat.answering() {
            self.chat.notice = Some("質問に回答してから編集してください".into());
            return Task::none();
        }
        let unsent = self.chat.composer.text();
        let unsent = unsent.trim_end();
        let next = if unsent.is_empty() || unsent == said {
            said
        } else {
            format!("{unsent}\n{said}")
        };
        self.chat.composer = text_editor::Content::with_text(&next);
        self.chat
            .composer
            .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        operation::focus(composer_id())
    }

    fn send_again(&mut self, prompt: String) -> Task<Msg> {
        let idle = self
            .chat
            .live
            .as_ref()
            .is_some_and(|l| !l.running && !l.waiting());
        if self.chat.has_attachments() {
            self.chat.notice = Some("再生成する前に添付画像を外してください。".into());
            return Task::none();
        }
        if !idle || self.chat.submitting() {
            self.chat.notice =
                Some("いまは再生成できません。返信が終わってから試してください".into());
            return Task::none();
        }
        self.send_text(prompt, false, false);
        Task::none()
    }

    fn branch(&mut self, key: i64) {
        let Some(live) = self.chat.live.as_ref() else {
            self.chat.notice = Some("接続してから分岐してください".into());
            return;
        };
        let (session, generation) = (live.session_id.clone(), live.execution_generation);
        let under_way = self.calls.values().any(|c| {
            matches!(
                c,
                Call::Mutate {
                    change: Mutation::Branch(_),
                    ..
                }
            )
        });
        if !under_way
            && self.mutate(
                session,
                Mutation::Branch(key),
                0,
                Some(generation.max(0) as u64),
                false,
            )
        {
            self.chat.notice = Some("分岐しています…".into());
        }
    }
}

/// What was said has actions; notices, errors and a row of tool work alone have none.
pub(super) fn has_actions(entry: &Entry) -> bool {
    matches!(entry.role, Role::User | Role::Assistant) && !entry.text.is_empty()
}
