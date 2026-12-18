//! Profiles: whose conversations are shown. The Gateway takes `profile` with every call, so the
//! choice goes with each one; it is kept for the next start, and read by what receives
//! notifications.

use std::collections::HashMap;
use std::path::PathBuf;

use iced::widget::{Column, row, text};
use serde_json::Value;

use hermes_core::session::{chosen_profile, profile_choice};

use super::*;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Profile {
    name: String,
    label: String,
    is_default: bool,
}

#[derive(Debug, Default)]
pub(super) struct Profiles {
    /// The one chosen, when it is not the server's default.
    pub chosen: Option<String>,
    /// As the server last listed them.
    known: Vec<Profile>,
    path: Option<PathBuf>,
    context: String,
    /// Conversations made and not yet sent to, which the server does not list: by the profile
    /// they are of.
    unlisted: HashMap<Option<String>, Vec<SessionRow>>,
}

impl Profiles {
    pub fn new(path: Option<PathBuf>) -> Self {
        Self {
            path,
            ..Self::default()
        }
    }

    /// Another server or account: the choice kept for it, if any.
    pub fn enter(&mut self, context: &str) {
        self.context = context.to_string();
        self.known.clear();
        self.unlisted.clear();
        let kept = self
            .path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok());
        self.chosen = kept.and_then(|data| chosen_profile(&data, context));
    }

    fn keep(&self) {
        let Some(path) = &self.path else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // Lost, the next start shows the default profile.
        let _ = match &self.chosen {
            Some(name) => std::fs::write(path, profile_choice(&self.context, name)),
            None => std::fs::remove_file(path),
        };
    }

    /// What the chosen profile's conversations are kept apart by.
    pub fn scope(&self) -> String {
        match &self.chosen {
            Some(name) => format!("{}#profile:{name}", self.context),
            None => self.context.clone(),
        }
    }
}

fn profiles(result: &Value) -> Vec<Profile> {
    let listed = result
        .get("profiles")
        .and_then(Value::as_array)
        .into_iter()
        .flatten();
    listed
        .filter_map(|profile| {
            let name = profile.get("name")?.as_str()?.to_string();
            let is_default = profile
                .get("is_default")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let shown = profile
                .get("display_name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty());
            let label = match shown {
                Some(shown) => shown.to_string(),
                None if is_default && name == "default" => "既定".to_string(),
                None => name.clone(),
            };
            Some(Profile {
                name,
                label,
                is_default,
            })
        })
        .collect()
}

impl App {
    pub(super) fn read_profiles(&mut self) {
        self.call("profiles.list", json!({}), Decode::Value, Call::Profiles);
    }

    pub(super) fn on_profiles(&mut self, reply: Reply) -> Task<Msg> {
        // A server that cannot list them has the one.
        let Reply::Value(result) = reply else {
            return Task::none();
        };
        self.profiles.known = profiles(&result);
        let there = |name: &String| {
            self.profiles
                .known
                .iter()
                .any(|p| p.name == *name && !p.is_default)
        };
        if self
            .profiles
            .chosen
            .as_ref()
            .is_some_and(|name| !there(name))
        {
            return self.switch_profile(None);
        }
        Task::none()
    }

    /// Shows another profile's conversations in place of these.
    pub(super) fn switch_profile(&mut self, name: Option<String>) -> Task<Msg> {
        if self.profiles.chosen == name {
            return Task::none();
        }
        // What is followed belongs to the profile being left, and ends there.
        self.leave_conversation();
        self.detach_parked();
        // Sessions have ids of their own, so what was half typed stays with its conversation.
        let drafted: Vec<SessionRow> = self
            .sessions
            .iter()
            .filter(|s| s.messages == 0 && self.chat.has_draft(&s.id))
            .cloned()
            .collect();
        self.profiles
            .unlisted
            .insert(self.profiles.chosen.clone(), drafted);
        // A command's answer is not waited for here: what it did is said where its conversation is.
        let unanswered: Vec<String> = self
            .calls
            .values()
            .filter_map(|c| super::command::ran_for(c).map(str::to_string))
            .collect();
        for session in unanswered {
            self.chat
                .keep_note(&session, super::command::UNCONFIRMED_COMMAND.into());
        }
        let unsent = self.chat.take_unsent();
        // What is still being subscribed to is left when its answer comes.
        // What was sent for the profile left: a prompt, a change or an answer still happens and is
        // answered to its conversation; the lists and pages of the profile left are not used.
        let old = self.profiles.chosen.clone();
        for call in self.calls.values_mut() {
            if matches!(call, Call::Attach { .. } | Call::Create { .. }) {
                *call = Call::Leaving {
                    profile: old.clone(),
                };
            }
        }
        self.calls.retain(|_, call| {
            !matches!(
                call,
                Call::LiveSessions
                    | Call::Sessions(_)
                    | Call::Activities
                    | Call::Profiles
                    | Call::Check { .. }
                    | Call::Latest { .. }
                    | Call::Older { .. }
                    | Call::Command(_)
                    | Call::ModelOptions { .. }
                    | Call::SetModel { .. }
                    | Call::SetEffort { .. }
                    | Call::ListFolders { .. }
                    | Call::SetCwd { .. }
                    | Call::DetachImage { .. }
            )
        });
        self.forget_conversations();
        self.chat.restore_unsent(unsent);
        self.profiles.chosen = name;
        self.profiles.keep();
        self.marks.scope(self.profiles.scope());
        self.sessions = self
            .profiles
            .unlisted
            .remove(&self.profiles.chosen)
            .unwrap_or_default();
        // What receives notifications starts again, on the new choice.
        if let Some(notices) = &self.opts.notices {
            notices.signed_out();
            notices.signed_in();
        }
        self.read_list();
        self.restore(Some(Scroller::List))
    }

    /// A subscription of a profile left has come: it ends there.
    pub(super) fn on_left(&mut self, profile: Option<String>, reply: Reply) {
        let Reply::Value(snapshot) = reply else {
            return;
        };
        let Some(live) = hermes_core::live::Live::from_snapshot(&snapshot) else {
            return;
        };
        let shown = std::mem::replace(&mut self.profiles.chosen, profile);
        self.detach(&live);
        self.profiles.chosen = shown;
    }

    /// The profiles to choose among; nothing where there is only one.
    pub(super) fn profile_chips(&self) -> Element<'_, Msg> {
        if self.profiles.known.len() < 2 {
            return Column::new().into();
        }
        let mut chips = row![text("プロフィール").size(12).style(text::secondary)]
            .spacing(4)
            .align_y(iced::Alignment::Center);
        for profile in &self.profiles.known {
            let name = (!profile.is_default).then(|| profile.name.clone());
            let chosen = self.profiles.chosen == name;
            let msg = Msg::List(list::ListMsg::Profile(name));
            let chip = self.tappable(
                text(profile.label.as_str()).size(12),
                msg,
                chosen,
                Length::Shrink,
                self.target([4, 8], [9, 10]),
            );
            chips = chips.push(crate::access::choice(chip, chosen));
        }
        chips.wrap().into()
    }
}
