//! What the list says is new: conversations with replies not read yet, and turns that failed. The
//! Gateway keeps neither, so this client remembers how many messages each conversation had when it
//! was last on screen.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use serde_json::{Map, Value, json};

use hermes_core::transcript::SessionRow;

/// Conversations remembered for one server, account and profile; past this, those no longer listed
/// are dropped.
const KEPT: usize = 3000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Badge {
    Unread,
    Failed,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Mark {
    /// Messages when it was last on screen.
    read: u64,
    /// Messages when its last turn was found to have failed; 0 when it was not.
    failed: u64,
}

/// A conversation just left.
#[derive(Debug, Clone, Copy)]
struct Left {
    /// The number of the first list read sent after.
    first: u64,
    /// The count of leaves when it was left: a run history read stamped with this or more was sent after.
    tick: u64,
}

#[derive(Debug, Default)]
pub(super) struct Marks {
    path: Option<PathBuf>,
    /// By server, account and profile.
    all: HashMap<String, HashMap<String, Mark>>,
    scope: String,
    /// The conversation on screen.
    viewing: Option<String>,
    /// Just off screen: what a read sent from then on says they hold was on screen.
    left: HashMap<String, Left>,
    /// Counts the times one was left, to tell which reads were sent after.
    ticks: u64,
    /// Looked into for a failure at this many messages.
    checked: HashMap<String, u64>,
    dirty: bool,
}

impl Marks {
    pub fn load(path: Option<PathBuf>) -> Self {
        let kept = path.as_ref().and_then(|p| std::fs::read(p).ok()).and_then(|data| serde_json::from_slice::<Value>(&data).ok());
        let scopes = kept.as_ref().filter(|v| v["v"] == 1).and_then(|v| v["scopes"].as_object());
        let all = scopes
            .into_iter()
            .flatten()
            .map(|(scope, marks)| {
                let marks = marks.as_object().into_iter().flatten().filter_map(|(id, m)| {
                    Some((id.clone(), Mark { read: m.get(0)?.as_u64()?, failed: m.get(1)?.as_u64()? }))
                });
                (scope.clone(), marks.collect())
            })
            .collect();
        Self { path, all, ..Self::default() }
    }

    /// Writes what changed. Lost, it only means a few conversations show as read or unread again.
    pub fn keep(&mut self) {
        if !std::mem::take(&mut self.dirty) {
            return;
        }
        let Some(path) = &self.path else { return };
        let scopes: Map<String, Value> = self
            .all
            .iter()
            .map(|(scope, marks)| {
                let marks: Map<String, Value> = marks.iter().map(|(id, m)| (id.clone(), json!([m.read, m.failed]))).collect();
                (scope.clone(), Value::Object(marks))
            })
            .collect();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, json!({"v": 1, "scopes": scopes}).to_string());
    }

    /// The marks from now on are of `scope`'s conversations.
    pub fn scope(&mut self, scope: String) {
        if self.scope != scope {
            self.scope = scope;
            self.viewing = None;
            self.left.clear();
            self.checked.clear();
        }
    }

    /// The list was read, by the read numbered `request`, and held `rows` (the tests').
    #[cfg(test)]
    pub fn listed(&mut self, rows: &[SessionRow], request: u64) {
        self.listed_with(rows, &[], request, false);
    }

    /// The list was read, by the read numbered `request`, and held `rows`. `apart` are rows that
    /// only a cron job's run history names, as last read: they are noted with the list (the first
    /// list holds no news for them either), but only their own history can say what of them was
    /// seen, so they use up nothing of what is owed to this read. `cut`: older ones were left out.
    pub fn listed_with(&mut self, rows: &[SessionRow], apart: &[SessionRow], request: u64, cut: bool) {
        // The first list of a server, account or profile holds no news.
        let first = !self.all.contains_key(&self.scope);
        // As one goes from a list that was cut, the next older one moves up into it: that is no
        // news either.
        let known = self.all.get(&self.scope).filter(|_| cut);
        let oldest = known.and_then(|marks| {
            let known = rows.iter().filter(|r| !r.pinned && r.last_active > 0.0 && marks.contains_key(&r.id));
            known.map(|r| r.last_active).min_by(f64::total_cmp)
        });
        for row in rows {
            let just_left = self.left.get(&row.id).is_some_and(|left| request >= left.first);
            let moved_up = oldest.is_some_and(|oldest| row.last_active > 0.0 && row.last_active < oldest);
            self.note(row, first || moved_up, just_left);
        }
        for row in apart {
            self.note(row, first, false);
        }
        // What this read listed is settled; a run only a history names stays owed to its history.
        let covered: HashSet<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        self.left.retain(|id, left| request < left.first || !covered.contains(id.as_str()));
        let marks = self.all.entry(self.scope.clone()).or_default();
        if marks.len() > KEPT {
            let listed: HashSet<&str> = rows.iter().chain(apart).map(|r| r.id.as_str()).collect();
            marks.retain(|id, _| listed.contains(id.as_str()));
            self.dirty = true;
        }
        self.dirty |= first;
    }

    /// Conversations further down than the list was read before: what is not known of them is no
    /// news, only old.
    pub fn listed_below(&mut self, rows: &[SessionRow]) {
        for row in rows {
            let known = self.all.get(&self.scope).is_some_and(|marks| marks.contains_key(&row.id));
            if !known {
                self.note(row, true, false);
            }
        }
    }

    /// A cron job's run history was read, and held these runs that the list does not hold. `sent`
    /// is what `stamp` said when it was asked for: a run just left is seen only by a history asked
    /// for after. Before the first list there is nothing to compare with; the runs are noted with it.
    pub fn listed_apart(&mut self, rows: &[SessionRow], sent: u64) {
        if !self.all.contains_key(&self.scope) {
            return;
        }
        for row in rows {
            let just_left = self.left.get(&row.id).is_some_and(|left| sent >= left.tick);
            self.note(row, false, just_left);
            if just_left {
                self.left.remove(&row.id);
            }
        }
    }

    /// What to send along with a run history read, for `listed_apart`.
    pub fn stamp(&self) -> u64 {
        self.ticks
    }

    /// Whether the current server/profile scope already has a baseline from the first list read.
    pub fn has_scope(&self) -> bool {
        self.all.contains_key(&self.scope)
    }

    /// Notes one row: `first` when it comes with the first list; `just_left` when what it holds
    /// was on screen.
    fn note(&mut self, row: &SessionRow, first: bool, just_left: bool) {
        let seen = self.viewing.as_deref() == Some(&row.id) || (just_left && !row.running);
        let marks = self.all.entry(self.scope.clone()).or_default();
        let known = marks.get(&row.id).copied();
        let mark = match known {
            Some(_) | None if seen => Mark { read: row.messages, failed: 0 },
            Some(known) => known,
            // One that runs has nothing to read yet; its reply is news when it is done.
            None if first && !row.running => Mark { read: row.messages, failed: 0 },
            None => Mark::default(),
        };
        if known != Some(mark) {
            marks.insert(row.id.clone(), mark);
            self.dirty = true;
        }
    }

    /// The conversation on screen is now `now`; `running` says whether a turn runs in one, and
    /// `next` numbers the list read sent from here on. `true` when the list is to be read, for
    /// what one just left held.
    pub fn viewing(&mut self, now: Option<&str>, rows: &[SessionRow], running: impl Fn(&str) -> bool, next: u64) -> bool {
        if self.viewing.as_deref() == now {
            return false;
        }
        let mut left = false;
        if let Some(before) = self.viewing.take().filter(|before| !running(before)) {
            self.ticks += 1;
            self.left.insert(before, Left { first: next, tick: self.ticks });
            left = true;
        }
        let Some(now) = now else { return left };
        self.viewing = Some(now.to_string());
        self.left.remove(now);
        let row = rows.iter().find(|r| r.id == now);
        if let (Some(row), Some(marks)) = (row, self.all.get_mut(&self.scope)) {
            let read = Mark { read: row.messages, failed: 0 };
            self.dirty |= marks.insert(row.id.clone(), read) != Some(read);
        }
        left
    }

    /// The connection is gone: a list read later tells of more than was on screen.
    pub fn disconnected(&mut self) {
        self.left.clear();
    }

    /// Whether `count` is the newest message count a check was made for.
    pub fn latest_check(&self, session: &str, count: u64) -> bool {
        self.checked.get(session) == Some(&count)
    }

    /// The failure check of `session` was not answered: it is made again.
    pub fn uncheck(&mut self, session: &str) {
        self.checked.remove(session);
    }

    pub fn badge(&self, row: &SessionRow) -> Option<Badge> {
        let mark = self.all.get(&self.scope)?.get(&row.id)?;
        if row.running || self.viewing.as_deref() == Some(&row.id) || row.messages <= mark.read {
            None
        } else if mark.failed == row.messages {
            Some(Badge::Failed)
        } else {
            Some(Badge::Unread)
        }
    }

    /// The unread conversations not yet looked into for a failure, at most `limit`, with their
    /// message counts.
    pub fn to_check(&mut self, rows: &[SessionRow], limit: usize) -> Vec<(String, u64)> {
        let unchecked: Vec<(String, u64)> = rows
            .iter()
            .filter(|row| self.badge(row) == Some(Badge::Unread) && self.checked.get(&row.id) != Some(&row.messages))
            .take(limit)
            .map(|row| (row.id.clone(), row.messages))
            .collect();
        self.checked.extend(unchecked.iter().cloned());
        unchecked
    }

    /// The turn that brought `session` to `messages` failed.
    pub fn failed(&mut self, session: &str, messages: u64) {
        if let Some(mark) = self.all.get_mut(&self.scope).and_then(|marks| marks.get_mut(session)) {
            mark.failed = messages;
            self.dirty = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, messages: u64, running: bool) -> SessionRow {
        SessionRow { id: id.into(), messages, running, ..SessionRow::default() }
    }

    #[test]
    fn an_old_one_that_moves_up_into_the_list_is_not_unread() {
        let at = |id: &str, last_active: f64| SessionRow { last_active, ..row(id, 4, false) };
        let mut marks = Marks::load(None);
        marks.scope("server#me".into());
        marks.listed_with(&[at("a", 9.0), at("b", 8.0)], &[], 1, true);
        marks.listed_with(&[at("new", 10.0), at("a", 9.0), at("old", 7.0)], &[], 2, true);
        assert_eq!(marks.badge(&at("old", 7.0)), None);
        assert!(marks.badge(&at("new", 10.0)).is_some());
        // Nothing was left out of this list: what it did not hold before was made since.
        marks.listed_with(&[at("a", 9.0), at("made", 6.0)], &[], 3, false);
        assert!(marks.badge(&at("made", 6.0)).is_some());
    }

    #[test]
    fn what_came_since_it_was_on_screen_is_unread() {
        let path = std::env::temp_dir().join(format!("hermes-seen-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut marks = Marks::load(Some(path.clone()));
        marks.scope("server#me".into());
        marks.listed(&[row("a", 2, false), row("b", 4, false)], 1);
        assert_eq!(marks.badge(&row("a", 2, false)), None, "the first list holds no news");
        // One made elsewhere, and a reply in another.
        let rows = [row("a", 4, false), row("b", 4, false), row("c", 2, false), row("d", 1, true)];
        marks.listed(&rows, 2);
        let badges: Vec<_> = rows.iter().map(|r| marks.badge(r)).collect();
        assert_eq!(badges, [Some(Badge::Unread), None, Some(Badge::Unread), None]);
        // A failed turn says so.
        assert_eq!(marks.to_check(&rows, 8), [("a".to_string(), 4), ("c".to_string(), 2)]);
        assert!(marks.to_check(&rows, 8).is_empty(), "looked into once");
        marks.failed("a", 4);
        assert_eq!(marks.badge(&rows[0]), Some(Badge::Failed));
        // Opened, it is read; left while the list lags, what came meanwhile was seen too.
        let idle = |_: &str| false;
        marks.viewing(Some("a"), &rows, idle, 3);
        assert_eq!(marks.badge(&rows[0]), None);
        assert!(marks.viewing(None, &rows, idle, 3), "the list is read for what it held");
        marks.listed(&[row("a", 6, false)], 3);
        assert_eq!(marks.badge(&row("a", 6, false)), None);
        // Left while its turn ran: that reply is still to be read.
        marks.viewing(Some("a"), &rows, idle, 4);
        marks.viewing(None, &rows, |_| true, 4);
        marks.listed(&[row("a", 8, false)], 4);
        assert_eq!(marks.badge(&row("a", 8, false)), Some(Badge::Unread));
        // A list read only after the connection came back says nothing of what was seen.
        marks.viewing(Some("b"), &rows, idle, 5);
        marks.viewing(None, &rows, idle, 5);
        marks.disconnected();
        marks.listed(&[row("b", 6, false)], 6);
        assert_eq!(marks.badge(&row("b", 6, false)), Some(Badge::Unread));
        marks.keep();
        // Kept for the next start, and apart from another account's.
        let mut again = Marks::load(Some(path.clone()));
        again.scope("server#me".into());
        assert_eq!(again.badge(&row("c", 2, false)), Some(Badge::Unread));
        again.scope("server#other".into());
        again.listed(&[row("c", 2, false)], 1);
        assert_eq!(again.badge(&row("c", 2, false)), None);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_run_history_does_not_use_up_what_the_list_is_owed_and_the_list_does_not_use_up_what_its_history_is() {
        let mut marks = Marks::default();
        marks.scope("server#me".into());
        let idle = |_: &str| false;
        // Before the first list there is nothing to compare with: the runs are noted with it.
        marks.listed_apart(&[row("h", 3, false)], 0);
        marks.listed_with(&[row("a", 2, false)], &[row("h", 3, false)], 1, false);
        assert_eq!(marks.badge(&row("h", 3, false)), None, "the first list holds no news, runs of a history included");

        // "a" was on screen with 4 messages and left; the list read numbered 3 is still in flight.
        marks.viewing(Some("a"), &[row("a", 2, false)], idle, 3);
        marks.viewing(None, &[row("a", 2, false)], idle, 3);
        // A history arrives first: it must not use up the mark of the one just left.
        marks.listed_apart(&[row("h2", 1, false)], marks.stamp());
        assert_eq!(marks.badge(&row("h2", 1, false)), Some(Badge::Unread), "a run only a history names is news");
        marks.listed(&[row("a", 4, false)], 3);
        assert_eq!(marks.badge(&row("a", 4, false)), None, "what came while it was on screen was seen");

        // A run only a history names: seen 4 messages, left it; the history says 2 so far.
        marks.viewing(Some("h"), &[row("h", 2, false)], idle, 4);
        marks.viewing(None, &[row("h", 2, false)], idle, 4);
        let sent = marks.stamp();
        // A list read comes back first, with that stale run: it cannot say what the run holds now.
        marks.listed_with(&[row("a", 4, false)], &[row("h", 2, false)], 4, false);
        // The history asked for after leaving says 4: all of it was on screen.
        marks.listed_apart(&[row("h", 4, false)], sent);
        assert_eq!(marks.badge(&row("h", 4, false)), None);

        // A history asked for before it was left tells of what was not seen yet.
        marks.viewing(Some("h"), &[row("h", 4, false)], idle, 5);
        let before = marks.stamp();
        marks.viewing(None, &[row("h", 4, false)], idle, 5);
        marks.listed_apart(&[row("h", 6, false)], before);
        assert_eq!(marks.badge(&row("h", 6, false)), Some(Badge::Unread));
    }
}
