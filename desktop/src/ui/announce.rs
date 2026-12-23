//! Desktop notifications: a turn that ended, or one that waits for the reader, in a conversation
//! that is not in front of them. (A phone has its own, which also come while the app is closed.)
//!
//! What a conversation subscribed to does is told as it happens; what the others in the list do is
//! seen from one reading of their activities to the next.

use hermes_core::live::Live;
use hermes_core::transcript::Activity;

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum News {
    Finished,
    Waiting,
}

/// What a conversation subscribed to was doing before an event.
#[derive(Debug, Clone, Copy)]
pub(super) struct Before {
    running: bool,
    waiting: bool,
}

impl Before {
    pub fn of(live: &Live) -> Self {
        Self { running: live.running, waiting: live.waiting() }
    }

    /// What happened since.
    pub fn news(self, live: &Live) -> Option<News> {
        if live.waiting() && !self.waiting {
            Some(News::Waiting)
        } else if self.running && !live.running {
            Some(News::Finished)
        } else {
            None
        }
    }
}

/// What the activities say happened between two readings of them.
fn between(before: &HashMap<String, Activity>, after: &HashMap<String, Activity>) -> Vec<(String, News)> {
    let of = |map: &HashMap<String, Activity>, id: &str| map.get(id).copied().unwrap_or_default();
    let mut ids: Vec<&String> = before.keys().chain(after.keys()).collect();
    ids.sort();
    ids.dedup();
    ids.into_iter()
        .filter_map(|id| match (of(before, id), of(after, id)) {
            (was, Activity::Waiting) if was != Activity::Waiting => Some((id.clone(), News::Waiting)),
            (Activity::Working | Activity::Waiting, Activity::Idle) => Some((id.clone(), News::Finished)),
            _ => None,
        })
        .collect()
}

impl App {
    /// Whether the desktop is told of anything.
    pub(super) fn announcing(&self) -> bool {
        self.opts.announce.is_some() && self.settings.announce
    }

    /// Notes what a conversation came to do, so that the next reading of the activities does not
    /// tell it as news.
    pub(super) fn known(&mut self, session: &str, news: News) {
        let activity = if news == News::Waiting { Activity::Waiting } else { Activity::Idle };
        self.list.told(session, activity);
    }

    /// Tells the desktop, unless the reader is looking at the conversation.
    pub(super) fn announce(&mut self, session: &str, news: News) {
        self.known(session, news);
        let Some(announce) = self.opts.announce.filter(|_| self.settings.announce) else { return };
        if self.on_screen() == Some(session) {
            return;
        }
        let listed = self.listed_row(session);
        // A scheduled run says so in the list; one may end every few minutes.
        if listed.is_some_and(|row| self.is_cron_run(row)) || transcript::cron_job_of(session).is_some() {
            return;
        }
        let title = listed.map_or_else(|| chat::UNTITLED.to_string(), list::name_of);
        let body = match news {
            News::Finished => "返信が終わりました",
            News::Waiting => "承認または回答を待っています",
        };
        // Whose it is goes with it: another profile or account may be shown by the time it is clicked.
        let origin = json!([session, self.profiles.chosen, self.context]);
        announce(title, body.into(), origin.to_string());
    }

    /// Tells of what changed between two readings, for the conversations not subscribed to.
    pub(super) fn announce_changes(&mut self, before: &HashMap<String, Activity>, after: &HashMap<String, Activity>) {
        for (session, news) in between(before, after) {
            let subscribed = self.chat.live.as_ref().is_some_and(|l| l.session_id == session) || self.chat.parked(&session).is_some();
            if !subscribed && self.listed_row(&session).is_some() {
                self.announce(&session, news);
            }
        }
    }

    /// A notification was clicked: the window comes to the front with its conversation.
    pub(super) fn open_announced(&mut self, origin: String) -> Task<Msg> {
        let front = window::latest().and_then(|id| Task::batch([window::minimize(id, false), window::gain_focus(id)]));
        type Origin = (String, Option<String>, Option<String>);
        let Ok((session, profile, account)) = serde_json::from_str::<Origin>(&origin) else { return front };
        // One of another account cannot be opened from this one.
        if account != self.context {
            return front;
        }
        let shown = self.switch_profile(profile);
        Task::batch([front, shown, self.open_conversation(session)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_between_two_readings_is_news_once() {
        let map = |of: &[(&str, Activity)]| of.iter().map(|(id, a)| (id.to_string(), *a)).collect::<HashMap<_, _>>();
        let before = map(&[("a", Activity::Working), ("b", Activity::Working), ("c", Activity::Idle), ("d", Activity::Waiting)]);
        let after = map(&[("b", Activity::Waiting), ("c", Activity::Working), ("d", Activity::Waiting)]);
        assert_eq!(between(&before, &after), vec![("a".to_string(), News::Finished), ("b".to_string(), News::Waiting)]);
        assert!(between(&after, &after).is_empty());
    }
}
