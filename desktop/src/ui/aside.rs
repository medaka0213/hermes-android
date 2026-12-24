//! A side question (`prompt.btw`): asked over what the conversation holds so far, also while a turn
//! runs, and answered in a panel of its own. Neither it nor its answer enters the conversation.

use iced::widget::{column, text, text_editor};

use hermes_core::live::GatewayEvent;

use super::*;

const LOST: &str = "ついでの質問の回答は受け取れませんでした";

/// Answers kept until the Gateway says which is the one asked for.
const EARLY: usize = 8;

pub(super) struct Aside {
    /// This app's own name for it.
    id: String,
    question: String,
    task: Named,
    /// Answers that came before the reply that names it.
    early: Vec<serde_json::Value>,
    /// What was answered, as it came and as it is drawn.
    answer: Option<(String, markdown::Content)>,
}

/// The Gateway's name for a side question.
enum Named {
    /// Not said yet.
    Waiting,
    /// The reply was lost: its answer is told by the question alone.
    Lost,
    As(String),
}

impl Aside {
    #[cfg(test)]
    pub(super) fn said(&self) -> Option<&str> {
        self.answer.as_ref().map(|(said, _)| said.as_str())
    }

    /// Takes the answer, if this is the one to this question.
    fn take(&mut self, payload: &serde_json::Value) {
        let mine = match &self.task {
            Named::Waiting => {
                if self.early.len() < EARLY {
                    self.early.push(payload.clone());
                }
                false
            }
            Named::As(known) => known == field(payload, "task_id"),
            Named::Lost => field(payload, "question").trim() == self.question,
        };
        if !mine || self.answer.is_some() {
            return;
        }
        let said = field(payload, "text").trim();
        let said = match said.strip_prefix("error:") {
            Some(why) => format!("回答できませんでした（{}）", say(why)),
            None if said.is_empty() => "回答は空でした".to_string(),
            None => said.to_string(),
        };
        let drawn = markdown::Content::parse(&said);
        self.answer = Some((said, drawn));
    }
}

#[derive(Debug, Clone)]
pub enum AsideMsg {
    /// Asks what is in the composer.
    Ask,
    Close,
}

fn field<'a>(value: &'a serde_json::Value, key: &str) -> &'a str {
    value.get(key).and_then(serde_json::Value::as_str).unwrap_or_default()
}

impl chat::Chat {
    /// Waits no longer for the answer to this conversation's side question.
    pub(super) fn drop_unanswered(&mut self, session: &str) {
        if self.asides.get(session).is_some_and(|a| a.answer.is_none()) {
            self.asides.remove(session);
        }
    }
}

impl App {
    pub(super) fn on_aside(&mut self, msg: AsideMsg) {
        let Some(session) = self.selected.clone() else { return };
        match msg {
            AsideMsg::Ask => {
                let question = self.chat.composer.text().trim().to_string();
                if self.ask_aside(question) {
                    self.chat.composer = text_editor::Content::new();
                }
            }
            AsideMsg::Close => {
                self.chat.asides.remove(&session);
            }
        }
    }

    /// Asks `question`, which the composer holds, beside the open conversation. False when it was not sent: it stays typed.
    pub(super) fn ask_aside(&mut self, question: String) -> bool {
        if question.is_empty() || self.chat.answering() {
            return false;
        }
        let Some(session) = self.chat.live.as_ref().map(|l| l.session_id.clone()) else { return false };
        if self.chat.asides.get(&session).is_some_and(|a| a.answer.is_none()) {
            self.chat.notice = Some("前のついでの質問の回答を待っています".into());
            return false;
        }
        let params = json!({"session_id": session, "text": question});
        let (id, typed) = (self.chat.new_id(), self.chat.composer.text());
        if !self.call("prompt.btw", params, Decode::Value, Call::Aside { session: session.clone(), id: id.clone(), typed }) {
            return false;
        }
        self.chat.notice = None;
        self.chat.asides.insert(session, Aside { id, question, task: Named::Waiting, early: Vec::new(), answer: None });
        true
    }

    pub(super) fn on_aside_asked(&mut self, session: &str, id: &str, typed: &str, reply: Reply) {
        let aside = self.chat.asides.get_mut(session);
        // Another was asked since.
        if aside.as_ref().is_some_and(|a| a.id != id) {
            return;
        }
        match (reply, aside) {
            (Reply::Value(result), Some(aside)) => {
                aside.task = match field(&result, "task_id") {
                    "" => Named::Lost,
                    task => Named::As(task.to_string()),
                };
                self.take_early(session);
            }
            // It may have been taken all the same: the answer is still waited for.
            (Reply::Failed(reason), aside) if reason == hermes_core::gateway::UNANSWERED => {
                if let Some(aside) = aside {
                    aside.task = Named::Lost;
                    self.take_early(session);
                }
            }
            // Also once it is not waited for any more: what was typed is not lost.
            (Reply::Failed(reason), _) => {
                self.chat.asides.remove(session);
                self.unpark_idle(session);
                self.note(session, format!("質問できませんでした（{}）", say(&reason)));
                // Back where it was typed, unless something else is there by now.
                if self.selected.as_deref() == Some(session) && !self.chat.answering() && self.chat.composer.text().trim().is_empty() {
                    self.chat.composer = text_editor::Content::with_text(typed);
                }
            }
            _ => {}
        }
    }

    /// The question has its name: its answer may be here already.
    fn take_early(&mut self, session: &str) {
        let Some(aside) = self.chat.asides.get_mut(session) else { return };
        for payload in std::mem::take(&mut aside.early) {
            aside.take(&payload);
        }
        if aside.answer.is_some() {
            self.unpark_idle(session);
        }
    }

    /// A conversation left meanwhile, and followed on for the answer alone, is left now.
    fn unpark_idle(&mut self, session: &str) {
        if self.chat.parked(session).is_some_and(|live| !live.running) {
            self.unpark(session);
        }
    }

    /// Nothing more is heard of this conversation: neither is the answer still to come.
    pub(super) fn aside_lost(&mut self, session: &str) {
        if self.aside_pending(session) {
            self.chat.asides.remove(session);
            self.note(session, LOST.into());
        }
    }

    /// `btw.complete`: the answer to a side question.
    pub(super) fn aside_answered(&mut self, event: &GatewayEvent) {
        if let Some(aside) = self.chat.asides.get_mut(&event.session_id).filter(|a| a.answer.is_none()) {
            aside.take(&event.payload);
        }
    }

    /// Whether the answer to a side question of this conversation is still to come.
    pub(super) fn aside_pending(&self, session: &str) -> bool {
        self.chat.asides.get(session).is_some_and(|a| a.answer.is_none())
    }

    /// The connection is gone, and with it the answers still to come.
    pub(super) fn asides_disconnected(&mut self) {
        let lost: Vec<String> = self.chat.asides.iter().filter(|(_, a)| a.answer.is_none()).map(|(s, _)| s.clone()).collect();
        for session in lost {
            self.aside_lost(&session);
        }
    }

    pub(super) fn aside_view(&self) -> Option<Element<'_, Msg>> {
        let aside = self.chat.asides.get(self.selected.as_deref()?)?;
        let asked = text(aside.question.as_str()).size(13).style(text::secondary).wrapping(text::Wrapping::WordOrGlyph);
        let body = match &aside.answer {
            None => column![asked, text("回答を待っています…").size(13)],
            Some((said, drawn)) => {
                let copy = self.action(text("コピー").size(13), Msg::CopyText(said.clone()), [3, 8]);
                column![asked, self.markdown_view(drawn.items()), copy]
            }
        };
        Some(self.card("ついでの質問（会話には残りません）", Msg::Aside(AsideMsg::Close), body.spacing(6).width(Fill)))
    }
}
