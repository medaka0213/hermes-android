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

#[derive(Debug, Default)]
pub(super) struct Marks {
    path: Option<PathBuf>,
    /// By server, account and profile.
    all: HashMap<String, HashMap<String, Mark>>,
    scope: String,
    /// The conversation on screen.
    viewing: Option<String>,
    /// Just off screen: what a list read sent from then on says they hold was on screen. By the
    /// number of the first such read.
    left: HashMap<String, u64>,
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

    /// The list was read, by the read numbered `request`.
    pub fn listed(&mut self, rows: &[SessionRow], request: u64) {
        self.note(rows, Some(request));
    }

    /// Rows that another read brought than the list's (a cron job's run history). They say nothing
    /// of what the list read in flight will hold, so what was just left stays owed to that read,
    /// and the rows the list has not listed are not pruned. Before the first list there is nothing
    /// to compare with: these rows are noted along with it.
    pub fn listed_apart(&mut self, rows: &[SessionRow]) {
        if self.all.contains_key(&self.scope) {
            self.note(rows, None);
        }
    }

    /// Notes the rows; `request` is the number of the list read that brought them, if the list did.
    fn note(&mut self, rows: &[SessionRow], request: Option<u64>) {
        // The first list of a server, account or profile holds no news.
        let first = request.is_some() && !self.all.contains_key(&self.scope);
        let marks = self.all.entry(self.scope.clone()).or_default();
        for row in rows {
            let just_left = request.is_some_and(|request| self.left.get(&row.id).is_some_and(|&first| request >= first));
            let seen = self.viewing.as_deref() == Some(&row.id) || (just_left && !row.running);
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
        let Some(request) = request else { return };
        self.left.retain(|_, &mut first| request < first);
        if marks.len() > KEPT {
            let listed: HashSet<&str> = rows.iter().map(|r| r.id.as_str()).collect();
            marks.retain(|id, _| listed.contains(id.as_str()));
            self.dirty = true;
        }
        self.dirty |= first;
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
            self.left.insert(before, next);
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
    fn rows_from_another_read_leave_what_the_list_is_owed_alone() {
        let mut marks = Marks::default();
        marks.scope("server#me".into());
        let idle = |_: &str| false;
        // Before the first list there is nothing to compare with: the rows are noted with it.
        marks.listed_apart(&[row("h", 3, false)]);
        marks.listed(&[row("a", 2, false), row("h", 3, false)], 1);
        assert_eq!(marks.badge(&row("h", 3, false)), None, "the first list still holds no news");
        // Viewed 4 messages of "a", left it, and the list read numbered 3 is still in flight.
        marks.viewing(Some("a"), &[row("a", 2, false)], idle, 3);
        marks.viewing(None, &[row("a", 2, false)], idle, 3);
        // A run history arrives first: it must not use up the mark of the one just left.
        marks.listed_apart(&[row("h2", 1, false)]);
        assert_eq!(marks.badge(&row("h2", 1, false)), Some(Badge::Unread), "a run only the history names is news");
        marks.listed(&[row("a", 4, false)], 3);
        assert_eq!(marks.badge(&row("a", 4, false)), None, "what came while it was on screen was seen");
    }
}
