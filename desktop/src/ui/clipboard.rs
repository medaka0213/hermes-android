//! Pasting into the composer, and copying part of what was said.

use std::sync::Arc;

use iced::widget::{Column, column, container, row, text, text_editor};

use super::*;

/// The most of a message shown to be selected from, where this app shows it itself.
const SELECT_HEIGHT: f32 = 220.0;

#[derive(Debug, Default)]
pub(super) struct Clip {
    /// A long press on the composer asked for the clipboard.
    offering: bool,
    /// The message being selected from, where the platform has no screen of its own for it.
    selecting: Option<text_editor::Content>,
}

#[derive(Debug, Clone)]
pub enum ClipMsg {
    /// The composer was held: offers to paste.
    Offer,
    Paste,
    /// The cursor or the selection moved over the message shown.
    Selection(text_editor::Action),
    Close,
}

impl App {
    pub(super) fn clip_update(&mut self, msg: ClipMsg) {
        match msg {
            ClipMsg::Offer => self.clip.offering = self.opts.paste.is_some(),
            ClipMsg::Paste => {
                self.clip.offering = false;
                if let Some(held) = self
                    .opts
                    .paste
                    .and_then(|paste| paste())
                    .filter(|t| !t.is_empty())
                {
                    let paste = text_editor::Edit::Paste(Arc::new(held));
                    self.chat.composer.perform(text_editor::Action::Edit(paste));
                    self.complete();
                }
            }
            // Read only: it is what was said.
            ClipMsg::Selection(action) => {
                if let Some(shown) = self.clip.selecting.as_mut().filter(|_| !action.is_edit()) {
                    shown.perform(action);
                }
            }
            ClipMsg::Close => self.clip.selecting = None,
        }
    }

    /// Typing puts the offer to paste away.
    pub(super) fn composer_edited(&mut self, action: &text_editor::Action) {
        if action.is_edit() {
            self.clip.offering = false;
        }
    }

    /// Shows `said` for parts of it to be selected: the platform's own screen, or a panel.
    pub(super) fn select_text(&mut self, said: String) {
        match self.opts.select {
            Some(select) => select(said),
            None => self.clip.selecting = Some(text_editor::Content::with_text(&said)),
        }
    }

    /// Closes the selection panel: `true` when it was open.
    pub(super) fn close_selection(&mut self) -> bool {
        self.clip.selecting.take().is_some()
    }

    /// Above the composer: the selection panel and the offer to paste.
    pub(super) fn clip_view(&self) -> Option<Element<'_, Msg>> {
        let mut parts = Column::new().spacing(6);
        let mut any = false;
        let small = |label: &'static str, msg: ClipMsg| {
            self.action(text(label).size(12), Msg::Clip(msg), [3, 8])
        };
        if let Some(shown) = &self.clip.selecting {
            let head = row![
                text("選んでコピーできます").size(13).width(Fill),
                small("閉じる", ClipMsg::Close)
            ];
            let body = text_editor::TextEditor::new(shown)
                .size(14)
                .height(Length::Fixed(SELECT_HEIGHT))
                .on_action(|action| Msg::Clip(ClipMsg::Selection(action)));
            let held = column![head.align_y(iced::Alignment::Center), body].spacing(6);
            parts = parts.push(
                container(held)
                    .padding(8)
                    .width(Fill)
                    .style(container::bordered_box),
            );
            any = true;
        }
        if self.clip.offering {
            parts = parts.push(small("貼り付け", ClipMsg::Paste));
            any = true;
        }
        any.then(|| parts.into())
    }
}
