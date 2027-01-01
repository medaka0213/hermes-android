//! Checking for and installing newer releases of Hermes Lite.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use iced::widget::{column, container, row, text};
use iced::{Element, Fill, Length, Task};

use super::*;

pub type UpdateFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Available {
    pub version: String,
    pub url: String,
}

/// Platform implementation for checking and installing updates.
pub trait Updater: Send + Sync + std::fmt::Debug {
    fn current(&self) -> String;
    /// Whether this build can install updates directly (true for APT-managed Linux `.deb`).
    fn can_install(&self) -> bool;
    fn check(&self) -> UpdateFuture<Result<Option<Available>, String>>;
    fn install(&self) -> UpdateFuture<Result<(), String>>;
    fn restart(&self) -> Result<(), String>;
}

#[derive(Debug, Clone)]
pub enum UpdateMsg {
    Check,
    Checked(Result<Option<Available>, String>),
    Install,
    Installed(Result<(), String>),
    OpenRelease(String),
    Restart,
    Dismiss,
    AutoCheck(bool),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Status {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(Available),
    Installing(Available),
    Installed(String),
    Failed(String),
}

#[derive(Debug, Default)]
pub(super) struct Panel {
    status: Status,
    dismissed: Option<String>,
}

impl Panel {
    pub(super) fn has_update_badge(&self) -> bool {
        matches!(self.status, Status::Available(_) | Status::Installing(_) | Status::Installed(_))
    }
}

impl App {
    /// Checks for updates once at startup on desktop builds when enabled.
    pub(super) fn check_update_at_start(&mut self) -> Task<Msg> {
        if self.opts.bench.is_some() || !self.settings.check_updates {
            return Task::none();
        }
        self.check_updates()
    }

    fn check_updates(&mut self) -> Task<Msg> {
        let Some(updater) = self.opts.updater.clone() else { return Task::none() };
        if matches!(self.updater.status, Status::Checking | Status::Installing(_) | Status::Installed(_)) {
            return Task::none();
        }
        self.updater.status = Status::Checking;
        Task::perform(async move { updater.check().await }, |r| Msg::Update(UpdateMsg::Checked(r)))
    }

    pub(super) fn update_msg(&mut self, msg: UpdateMsg) -> Task<Msg> {
        match msg {
            UpdateMsg::Check => return self.check_updates(),
            UpdateMsg::Checked(Ok(Some(info))) => {
                self.updater.status = Status::Available(info);
            }
            UpdateMsg::Checked(Ok(None)) => {
                self.updater.status = Status::UpToDate;
            }
            UpdateMsg::Checked(Err(reason)) => {
                self.updater.status = Status::Failed(reason);
            }
            UpdateMsg::Install => {
                let Some(updater) = self.opts.updater.clone() else { return Task::none() };
                if !updater.can_install() {
                    if let Status::Available(info) = &self.updater.status {
                        if let Some(open) = self.opts.open {
                            open(info.url.clone());
                        }
                    }
                    return Task::none();
                }
                let info = match &self.updater.status {
                    Status::Available(info) => info.clone(),
                    _ => return Task::none(),
                };
                self.updater.status = Status::Installing(info);
                return Task::perform(async move { updater.install().await }, |r| Msg::Update(UpdateMsg::Installed(r)));
            }
            UpdateMsg::Installed(Ok(())) => {
                let version = match &self.updater.status {
                    Status::Installing(info) => info.version.clone(),
                    _ => String::new(),
                };
                self.updater.status = Status::Installed(version);
            }
            UpdateMsg::Installed(Err(reason)) => {
                self.updater.status = Status::Failed(reason);
            }
            UpdateMsg::OpenRelease(url) => {
                if let Some(open) = self.opts.open {
                    open(url);
                }
            }
            UpdateMsg::Restart => {
                if let Some(updater) = &self.opts.updater
                    && let Err(reason) = updater.restart()
                {
                    self.updater.status = Status::Failed(reason);
                }
            }
            UpdateMsg::Dismiss => {
                if let Status::Available(info) = &self.updater.status {
                    self.updater.dismissed = Some(info.version.clone());
                }
            }
            UpdateMsg::AutoCheck(on) => {
                self.settings.check_updates = on;
                self.settings.keep();
            }
        }
        Task::none()
    }

    /// Compact banner at the top of the conversation list when a newer version is ready.
    pub(super) fn update_banner(&self) -> Option<Element<'_, Msg>> {
        let updater = self.opts.updater.as_ref()?;
        let (label, action): (String, Element<'_, Msg>) = match &self.updater.status {
            Status::Available(info) if self.updater.dismissed.as_deref() != Some(info.version.as_str()) => {
                let btn = if updater.can_install() {
                    self.action(text("更新する").size(12), Msg::Update(UpdateMsg::Install), [3, 8])
                } else {
                    self.action(text("リリース").size(12), Msg::Update(UpdateMsg::OpenRelease(info.url.clone())), [3, 8])
                };
                let close = self.tappable(text("×").size(13), Msg::Update(UpdateMsg::Dismiss), false, Length::Shrink, self.target([2, 6], [8, 10]));
                (format!("新しい版 {} があります", info.version), row![btn, close].spacing(4).align_y(iced::Alignment::Center).into())
            }
            Status::Installing(info) => (format!("{} に更新しています…", info.version), iced::widget::space::horizontal().width(0).into()),
            Status::Installed(ver) => {
                let btn = self.action(text("再起動").size(12), Msg::Update(UpdateMsg::Restart), [3, 8]);
                let msg = if ver.is_empty() { "更新が完了しました".into() } else { format!("{ver} へ更新しました") };
                (msg, btn)
            }
            _ => return None,
        };
        let bar = row![text(label).size(12).width(Fill), action].spacing(8).align_y(iced::Alignment::Center);
        Some(container(bar).padding([6, 8]).style(container::bordered_box).width(Fill).into())
    }

    /// The update section shown inside Settings.
    pub(super) fn update_section(&self) -> Option<Element<'_, Msg>> {
        let updater: &Arc<dyn Updater> = self.opts.updater.as_ref()?;
        let current = updater.current();
        let summary = match &self.updater.status {
            Status::Idle => format!("現在の版: v{current}"),
            Status::Checking => format!("現在の版: v{current}（確認しています…）"),
            Status::UpToDate => format!("現在の版: v{current}（最新です）"),
            Status::Available(info) => format!("現在の版: v{current} → {} が使えます", info.version),
            Status::Installing(info) => format!("{} に更新しています…", info.version),
            Status::Installed(ver) => {
                if ver.is_empty() {
                    "更新が完了しました。再起動すると反映されます。".into()
                } else {
                    format!("{ver} への更新が完了しました。再起動すると反映されます。")
                }
            }
            Status::Failed(reason) => format!("現在の版: v{current} · {reason}"),
        };
        let summary_text = match &self.updater.status {
            Status::Failed(_) => text(summary).size(13).style(text::danger),
            _ => text(summary).size(13).style(text::secondary),
        };

        let mut actions = row![].spacing(6).align_y(iced::Alignment::Center);
        let busy = matches!(self.updater.status, Status::Checking | Status::Installing(_) | Status::Installed(_));
        if !busy {
            actions = actions.push(self.tappable(text("更新を確認").size(13), Msg::Update(UpdateMsg::Check), true, Length::Shrink, self.target([4, 10], [10, 12])));
        }
        match &self.updater.status {
            Status::Available(_) if updater.can_install() => {
                actions = actions.push(self.action(text("更新する").size(13), Msg::Update(UpdateMsg::Install), [4, 10]));
            }
            Status::Available(info) => {
                actions = actions.push(self.action(text("リリースを開く").size(13), Msg::Update(UpdateMsg::OpenRelease(info.url.clone())), [4, 10]));
            }
            Status::Installed(_) => {
                actions = actions.push(self.action(text("再起動").size(13), Msg::Update(UpdateMsg::Restart), [4, 10]));
            }
            _ => {}
        }

        let mut chips = row![].spacing(4);
        for (on, label) in [(true, "オン"), (false, "オフ")] {
            let selected = self.settings.check_updates == on;
            let chip = self.tappable(text(label).size(13), Msg::Update(UpdateMsg::AutoCheck(on)), selected, Length::Shrink, self.target([4, 10], [10, 14]));
            chips = chips.push(crate::access::choice(chip, selected));
        }

        Some(
            column![
                text("更新").size(15),
                summary_text,
                actions.wrap(),
                row![text("起動時に確認").size(13).style(text::secondary), chips].spacing(8).align_y(iced::Alignment::Center),
            ]
            .spacing(8)
            .width(Fill)
            .into(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct StubUpdater {
        can_install: bool,
    }

    impl Updater for StubUpdater {
        fn current(&self) -> String {
            "0.10.2-trial".into()
        }
        fn can_install(&self) -> bool {
            self.can_install
        }
        fn check(&self) -> UpdateFuture<Result<Option<Available>, String>> {
            Box::pin(async { Ok(None) })
        }
        fn install(&self) -> UpdateFuture<Result<(), String>> {
            Box::pin(async { Ok(()) })
        }
        fn restart(&self) -> Result<(), String> {
            Ok(())
        }
    }

    fn app(can_install: bool) -> App {
        App::new(Options { updater: Some(Arc::new(StubUpdater { can_install })), ..Options::default() }, Instant::now()).0
    }

    #[test]
    fn update_banner_dismisses_and_transitions_through_install() {
        let mut a = app(true);
        let info = Available { version: "v0.10.3-trial".into(), url: "https://github.com/medaka0213/hermes-android/releases/tag/v0.10.3-trial".into() };
        let _ = a.update(Msg::Update(UpdateMsg::Checked(Ok(Some(info.clone())))));
        assert!(a.updater.has_update_badge());
        assert!(a.update_banner().is_some());
        let _ = a.update(Msg::Update(UpdateMsg::Dismiss));
        assert!(a.update_banner().is_none(), "dismissed banner stays hidden");
        assert!(a.updater.has_update_badge(), "settings badge remains");
        let _ = a.update(Msg::Update(UpdateMsg::Install));
        assert_eq!(a.updater.status, Status::Installing(info));
        let _ = a.update(Msg::Update(UpdateMsg::Installed(Ok(()))));
        assert_eq!(a.updater.status, Status::Installed("v0.10.3-trial".into()));
        assert!(a.update_banner().is_some(), "installed banner prompts restart");
        let _ = a.update(Msg::Update(UpdateMsg::Check));
        assert_eq!(a.updater.status, Status::Installed("v0.10.3-trial".into()), "re-check keeps pending-restart state");
    }

    #[test]
    fn auto_check_setting_toggles() {
        let mut a = app(false);
        assert!(a.settings.check_updates);
        let _ = a.update(Msg::Update(UpdateMsg::AutoCheck(false)));
        assert!(!a.settings.check_updates);
    }
}
