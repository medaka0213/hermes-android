//! Text another app shared with this one: kept, and said above the list, until a conversation is
//! chosen for it; then it follows that conversation's draft.

use iced::widget::{Column, column, text};

use super::*;

impl App {
    pub(super) fn receive_shared(&mut self, said: String) -> Task<Msg> {
        self.shared = Some(match self.shared.take() {
            Some(held) => format!("{held}\n{said}"),
            None => said,
        });
        // The list is where a conversation is chosen; a phone shows it instead of one.
        self.settings.shown = false;
        self.close_actions();
        if self.narrow() && self.pane == Pane::Thread {
            self.pane = Pane::List;
            self.fling = None;
            return self.restore(Some(Scroller::List));
        }
        Task::none()
    }

    /// The conversation chosen now takes the text that waits.
    pub(super) fn place_shared(&mut self) {
        if let Some(said) = self.shared.take() {
            self.chat.append(&said);
        }
    }

    /// Above the list while shared text waits; its place is kept when nothing does.
    pub(super) fn shared_banner(&self) -> Element<'_, Msg> {
        if self.shared.is_none() {
            return Column::new().into();
        }
        let said = text("共有された文があります。入れる会話を選んでください。")
            .size(12)
            .style(text::warning);
        let drop = self.tappable(
            text("取り消す").size(12),
            Msg::DropShared,
            true,
            Length::Shrink,
            self.target([4, 10], [10, 12]),
        );
        column![said, drop].spacing(4).into()
    }
}
