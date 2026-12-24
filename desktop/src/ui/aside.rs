//! A side question (`prompt.btw`): asked over what the conversation holds so far, also while a turn
//! runs, and answered in a panel of its own. Neither it nor its answer enters the conversation.

use iced::widget::{column, text, text_editor};

use hermes_core::live::GatewayEvent;

use super::*;

const LOST: &str = "ついでの質問の回答は受け取れませんでした";

pub(super) struct Aside {
    question: String,
    /// The Gateway's name for it, once it said.
    task: Option<String>,
    /// What was answered, as it came and as it is drawn.
    answer: Option<(String, markdown::Content)>,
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

    /// Asks `question` beside the open conversation. False when it was not sent: it stays typed.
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
        if !self.call("prompt.btw", params, Decode::Value, Call::Aside { session: session.clone() }) {
            return false;
        }
        self.chat.notice = None;
        self.chat.asides.insert(session, Aside { question, task: None, answer: None });
        true
    }

    pub(super) fn on_aside_asked(&mut self, session: &str, reply: Reply) {
        let Some(aside) = self.chat.asides.get_mut(session) else { return };
        match reply {
            Reply::Value(result) => aside.task = Some(field(&result, "task_id").to_string()).filter(|t| !t.is_empty()),
            // It may have been taken all the same: the answer is still waited for.
            Reply::Failed(reason) if reason == hermes_core::gateway::UNANSWERED => {}
            Reply::Failed(reason) => {
                let question = std::mem::take(&mut aside.question);
                self.chat.asides.remove(session);
                // Left meanwhile, and followed on for the answer alone.
                if self.chat.parked(session).is_some_and(|live| !live.running) {
                    self.unpark(session);
                }
                self.note(session, format!("質問できませんでした（{}）", say(&reason)));
                // Back where it was typed, unless something else is there by now.
                if self.selected.as_deref() == Some(session) && !self.chat.answering() && self.chat.composer.text().trim().is_empty() {
                    self.chat.composer = text_editor::Content::with_text(&question);
                }
            }
            _ => {}
        }
    }

    /// `btw.complete`: the answer to a side question.
    pub(super) fn aside_answered(&mut self, event: &GatewayEvent) {
        let Some(aside) = self.chat.asides.get_mut(&event.session_id).filter(|a| a.answer.is_none()) else { return };
        let task = field(&event.payload, "task_id");
        // The answer can come before the reply that names it: then its question tells it.
        let mine = match &aside.task {
            Some(known) => known == task,
            None => field(&event.payload, "question").trim() == aside.question,
        };
        if !mine {
            return;
        }
        let said = field(&event.payload, "text").trim();
        let said = match said.strip_prefix("error:") {
            Some(why) => format!("回答できませんでした（{}）", say(why)),
            None if said.is_empty() => "回答は空でした".to_string(),
            None => said.to_string(),
        };
        let drawn = markdown::Content::parse(&said);
        aside.answer = Some((said, drawn));
    }

    /// Whether the answer to a side question of this conversation is still to come.
    pub(super) fn aside_pending(&self, session: &str) -> bool {
        self.chat.asides.get(session).is_some_and(|a| a.answer.is_none())
    }

    /// The connection is gone, and with it the answers still to come.
    pub(super) fn asides_disconnected(&mut self) {
        let lost: Vec<String> = self.chat.asides.iter().filter(|(_, a)| a.answer.is_none()).map(|(s, _)| s.clone()).collect();
        for session in lost {
            self.chat.asides.remove(&session);
            self.note(&session, LOST.into());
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
