//! Notifications, where the platform has them (Android): turning reception on and off, and opening
//! the conversation a tapped notification is about. What is received and told is the platform's
//! part, built on [`hermes_core::watch`].

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use iced::futures::stream::BoxStream;
use iced::widget::{column, text};

use super::*;

/// Whether a phone tells of replies and questions while the app is not open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Reception {
    #[default]
    Off,
    On,
    /// Wanted, but the system does not let notifications through.
    Blocked,
}

pub trait Notices: std::fmt::Debug + Send + Sync {
    fn reception(&self) -> Reception;
    fn set_reception(&self, on: bool);
    /// Whether a notification shows the conversation's name and words.
    fn preview(&self) -> bool;
    fn set_preview(&self, preview: bool);
    fn test(&self);
    /// Opens the system's notification settings for the app.
    fn settings(&self);
    /// A sign-in stands: reception, if wanted, runs.
    fn signed_in(&self);
    /// It ended: reception stops and its notifications go.
    fn signed_out(&self);
    /// The conversation on screen, which is not notified of.
    fn viewing(&self, session: Option<&str>);
    /// The conversations asked for by tapping their notification, as they come. Taken once.
    fn opens(&self) -> BoxStream<'static, String>;
}

#[derive(Debug, Clone)]
pub enum NoticeMsg {
    Reception(bool),
    Preview(bool),
    Test,
    Settings,
}

/// What the notification settings show.
#[derive(Debug, Default)]
pub(super) struct Panel {
    /// As the platform last said: asking it is a call out of the app.
    reception: Reception,
    preview: bool,
}

/// The platform's stream of tapped notifications, as an iced subscription.
#[derive(Clone)]
struct Opens(Arc<dyn Notices>);

impl Hash for Opens {
    fn hash<H: Hasher>(&self, state: &mut H) {
        "notification-opens".hash(state);
    }
}

fn opens(source: &Opens) -> BoxStream<'static, String> {
    source.0.opens()
}

impl App {
    pub(super) fn notice_opens(&self) -> Option<Subscription<Msg>> {
        let notices = self.opts.notices.clone()?;
        Some(Subscription::run_with(Opens(notices), opens).map(Msg::OpenConversation))
    }

    /// Reads again what the system says: the answer to a permission question changes it.
    pub(super) fn refresh_notices(&mut self) {
        if let Some(notices) = self.opts.notices.as_ref().filter(|_| self.settings.shown) {
            self.notices.reception = notices.reception();
            self.notices.preview = notices.preview();
        }
    }

    pub(super) fn notice_update(&mut self, msg: NoticeMsg) {
        let Some(notices) = self.opts.notices.clone() else {
            return;
        };
        match msg {
            NoticeMsg::Reception(on) => notices.set_reception(on),
            NoticeMsg::Preview(preview) => notices.set_preview(preview),
            NoticeMsg::Test => notices.test(),
            NoticeMsg::Settings => notices.settings(),
        }
        self.refresh_notices();
    }

    /// Tells the platform which conversation is on screen, when that changes.
    pub(super) fn report_viewing(&mut self) {
        let Some(notices) = &self.opts.notices else {
            return;
        };
        let viewing = self.on_screen().map(str::to_string);
        if viewing != self.viewing {
            self.viewing = viewing;
            notices.viewing(self.viewing.as_deref());
        }
    }

    /// Opens the conversation of a tapped notification, now or once connected.
    pub(super) fn open_conversation(&mut self, session: String) -> Task<Msg> {
        if self.gateway.is_none() {
            self.pending_open = Some(session);
            return Task::none();
        }
        self.settings.shown = false;
        self.close_actions();
        self.select(session)
    }

    /// The part of the settings about notifications, where there are any.
    pub(super) fn notices_section(&self) -> Option<Element<'_, Msg>> {
        self.opts.notices.as_ref()?;
        let (status, style): (&str, fn(&Theme) -> text::Style) = match self.notices.reception {
            Reception::Off => ("受信していません。", text::secondary),
            Reception::On => (
                "受信中です。アプリを閉じていても、返信が届いたときと、質問や承認を待つときに知らせます。",
                text::success,
            ),
            Reception::Blocked => (
                "通知が許可されていません。「通知の設定を開く」で許可してください。",
                text::danger,
            ),
        };
        let msg = |msg: NoticeMsg| Some(Msg::Notify(msg));
        let on = self.notices.reception != Reception::Off;
        let toggle = if on {
            "受信を停止"
        } else {
            "受信を始める"
        };
        let preview = if self.notices.preview {
            "名前と本文を表示: オン"
        } else {
            "名前と本文を表示: オフ"
        };
        let test =
            (self.notices.reception == Reception::On).then_some(Msg::Notify(NoticeMsg::Test));
        let note = "ロック画面には通知の種類だけを表示します。端末の省電力の設定によっては、届くのが遅れることがあります。";
        let section = column![
            text("通知").size(15),
            text(status).size(13).style(style),
            self.command(toggle, msg(NoticeMsg::Reception(!on)), !on),
            self.command(
                preview,
                msg(NoticeMsg::Preview(!self.notices.preview)),
                false
            ),
            self.command("テスト通知を送る", test, false),
            self.command("通知の設定を開く", msg(NoticeMsg::Settings), false),
            text(note).size(12).style(text::secondary),
        ]
        .spacing(10)
        .width(Fill);
        Some(section.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Debug, Default)]
    struct Fake {
        said: Mutex<Vec<String>>,
    }

    impl Fake {
        fn take(&self) -> Vec<String> {
            std::mem::take(&mut self.said.lock().unwrap())
        }

        fn say(&self, what: impl Into<String>) {
            self.said.lock().unwrap().push(what.into());
        }
    }

    impl Notices for Fake {
        fn reception(&self) -> Reception {
            Reception::On
        }
        fn set_reception(&self, on: bool) {
            self.say(format!("reception {on}"));
        }
        fn preview(&self) -> bool {
            true
        }
        fn set_preview(&self, preview: bool) {
            self.say(format!("preview {preview}"));
        }
        fn test(&self) {
            self.say("test");
        }
        fn settings(&self) {
            self.say("settings");
        }
        fn signed_in(&self) {
            self.say("signed in");
        }
        fn signed_out(&self) {
            self.say("signed out");
        }
        fn viewing(&self, session: Option<&str>) {
            self.say(format!("viewing {}", session.unwrap_or("-")));
        }
        fn opens(&self) -> BoxStream<'static, String> {
            Box::pin(iced::futures::stream::empty())
        }
    }

    /// A phone held upright, signed in with a password.
    fn phone() -> (App, Arc<Fake>) {
        let fake = Arc::new(Fake::default());
        let options = Options {
            notices: Some(fake.clone()),
            touch: true,
            ..Options::default()
        };
        let (mut app, _) = App::new(options, Instant::now());
        app.width = 400.0;
        app.account = Some((
            Endpoint::parse("https://hermes.example.com").unwrap(),
            "u".into(),
        ));
        (app, fake)
    }

    fn connect(app: &mut App) {
        let (handle, _sent) = Handle::detached();
        let _ = app.on_gateway(Event::Connected {
            handle,
            cookies: None,
        });
    }

    #[test]
    fn a_tapped_notification_opens_its_conversation_once_connected() {
        let (mut app, fake) = phone();
        let _ = app.update(Msg::OpenConversation("s".into()));
        assert!(app.selected.is_none(), "not before there is a connection");
        connect(&mut app);
        assert_eq!(app.selected.as_deref(), Some("s"));
        assert!(fake.take().contains(&"signed in".to_string()));
        // Connected, it opens at once.
        let _ = app.update(Msg::OpenConversation("t".into()));
        assert_eq!(
            (app.selected.as_deref(), app.pane),
            (Some("t"), Pane::Thread)
        );
    }

    #[test]
    fn a_notification_of_the_chosen_conversation_still_resubscribes_it_after_a_drop() {
        let (mut app, _) = phone();
        connect(&mut app);
        let _ = app.update(Msg::OpenConversation("s".into()));
        let _ = app.on_gateway(Event::Disconnected {
            reason: "r".into(),
            sign_in: false,
        });
        let _ = app.update(Msg::OpenConversation("s".into()));
        let (handle, mut sent) = Handle::detached();
        let _ = app.on_gateway(Event::Connected {
            handle,
            cookies: None,
        });
        let mut methods = Vec::new();
        while let Ok(command) = sent.try_recv() {
            methods.push(command.call().1);
        }
        assert!(
            methods.contains(&"session.resume") && methods.contains(&"session.transcript"),
            "{methods:?}"
        );
    }

    #[test]
    fn the_conversation_on_screen_is_told_when_it_changes() {
        let (mut app, fake) = phone();
        connect(&mut app);
        app.phase = Phase::Online;
        let _ = app.update(Msg::OpenConversation("s".into()));
        assert_eq!(fake.take().last().map(String::as_str), Some("viewing s"));
        // Back at the list, or out of sight, nothing is being read.
        let _ = app.update(Msg::Back);
        assert_eq!(fake.take(), vec!["viewing -"]);
        let _ = app.update(Msg::Select("s".into()));
        let _ = app.update(Msg::Focused(false));
        let _ = app.update(Msg::Focused(true));
        let _ = app.update(Msg::Focused(true));
        let said: Vec<_> = fake
            .take()
            .into_iter()
            .filter(|s| s.starts_with("viewing"))
            .collect();
        assert_eq!(said, vec!["viewing s", "viewing -", "viewing s"]);
    }

    #[test]
    fn signing_out_ends_reception_and_back_closes_its_settings() {
        let (mut app, fake) = phone();
        connect(&mut app);
        fake.take();
        let _ = app.update(Msg::Settings(settings::SettingsMsg::Show));
        let _ = app.update(Msg::Notify(NoticeMsg::Reception(false)));
        assert!(app.settings.shown);
        let _ = app.update(Msg::Back);
        assert!(!app.settings.shown);
        let _ = app.update(Msg::SignOut);
        let said = fake.take();
        assert!(
            said.contains(&"reception false".to_string())
                && said.contains(&"signed out".to_string()),
            "{said:?}"
        );
    }
}
