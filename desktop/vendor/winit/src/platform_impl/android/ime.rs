//! PATCH (hermes-android): what the soft keyboard types, from GameActivity's text buffer
//! (GameTextInput) to winit's `Ime` events. See `PATCH.md`.
//!
//! The keyboard edits a buffer of its own, and the app's text field takes text only at its
//! caret. So the buffer is read as a record of typing: what is no longer being composed was
//! typed, and typed text that has gone from the buffer was deleted before the caret. The part
//! being composed is shown at the caret until it is typed. The buffer is emptied whenever typing
//! starts afresh (a field is focused, a finger comes down, the action key is pressed), so it
//! holds what was typed since.
//!
//! Nothing here uses winit, so the tests run with the desktop client's (`desktop/src/lib.rs`).

/// A change to what the app shows, in the order to make it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Edit {
    /// Remove this many characters before the caret (that many Backspace presses).
    Delete(usize),
    /// Insert this text at the caret.
    Commit(String),
    /// Show this text, still being composed, at the caret, with the keyboard's cursor in it as a
    /// byte range. Empty: show nothing.
    Preedit(String, Option<(usize, usize)>),
}

/// The keyboard's buffer as the app was last told about it.
#[derive(Debug, Default)]
pub(crate) struct Bridge {
    /// The buffer as last read.
    text: String,
    /// What the app has as typed text: the buffer without the part being composed.
    committed: String,
    /// The part being composed, and the keyboard's cursor in it.
    preedit: (String, Option<(usize, usize)>),
    /// The buffer before it was last emptied, and for how many more input passes a read of it
    /// is ignored: a read made before the emptying reached the keyboard still shows it.
    stale: Option<(String, u8)>,
}

impl Bridge {
    pub(crate) const fn new() -> Self {
        Self {
            text: String::new(),
            committed: String::new(),
            preedit: (String::new(), None),
            stale: None,
        }
    }

    /// Nothing typed since the buffer was last emptied.
    pub(crate) fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// The edits that follow from the buffer now holding `text`, with the keyboard's cursor at
    /// `selection` and `compose` being composed. Both are in UTF-16 units, as Java counts.
    pub(crate) fn update(
        &mut self,
        text: &str,
        selection: (usize, usize),
        compose: Option<(usize, usize)>,
    ) -> Vec<Edit> {
        if self.stale.as_ref().is_some_and(|(old, _)| old == text) {
            return Vec::new();
        }
        self.stale = None;
        let (from, to) = compose
            .map(|(start, end)| (byte(text, start.min(end)), byte(text, start.max(end))))
            .filter(|(from, to)| from < to)
            .unwrap_or((text.len(), text.len()));
        let committed = format!("{}{}", &text[..from], &text[to..]);
        let composed = &text[from..to];
        let cursor = (!composed.is_empty()).then(|| {
            let at = |unit| byte(text, unit).clamp(from, to) - from;
            let (start, end) = (at(selection.0), at(selection.1));
            (start.min(end), start.max(end))
        });

        let mut edits = Vec::new();
        let same = common_prefix(&self.committed, &committed);
        let removed = self.committed[same..].chars().count();
        let mut shown = std::mem::take(&mut self.preedit);
        // As winit does elsewhere: the composed text goes before the text changes.
        if (removed > 0 || same < committed.len()) && !shown.0.is_empty() {
            edits.push(Edit::Preedit(String::new(), None));
            shown = (String::new(), None);
        }
        if removed > 0 {
            edits.push(Edit::Delete(removed));
        }
        if same < committed.len() {
            edits.push(Edit::Commit(committed[same..].to_string()));
        }
        let preedit = (composed.to_string(), cursor);
        if preedit != shown {
            edits.push(Edit::Preedit(preedit.0.clone(), preedit.1));
        }
        self.text = text.to_string();
        self.committed = committed;
        self.preedit = preedit;
        edits
    }

    /// Takes what is being composed as typed and forgets the buffer, which the caller empties.
    pub(crate) fn finish(&mut self) -> Vec<Edit> {
        let (composed, _) = std::mem::take(&mut self.preedit);
        let edits = if composed.is_empty() {
            Vec::new()
        } else {
            vec![Edit::Preedit(String::new(), None), Edit::Commit(composed)]
        };
        let text = std::mem::take(&mut self.text);
        self.committed.clear();
        // This pass and the next: the emptying is done on the Java main thread meanwhile.
        self.stale = (!text.is_empty()).then_some((text, 2));
        edits
    }

    /// An input pass is over.
    pub(crate) fn end_pass(&mut self) {
        if let Some((_, passes)) = &mut self.stale {
            *passes -= 1;
            if *passes == 0 {
                self.stale = None;
            }
        }
    }
}

/// The byte offset of the UTF-16 offset `unit` in `text`, at most its length.
fn byte(text: &str, unit: usize) -> usize {
    let mut units = 0;
    for (at, c) in text.char_indices() {
        if units >= unit {
            return at;
        }
        units += c.len_utf16();
    }
    text.len()
}

/// The length in bytes of the longest start `a` and `b` share, at a character boundary.
fn common_prefix(a: &str, b: &str) -> usize {
    a.char_indices()
        .zip(b.chars())
        .find(|((_, x), y)| x != y)
        .map_or(a.len().min(b.len()), |((at, _), _)| at)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(text: &str) -> Edit {
        Edit::Commit(text.into())
    }

    fn preedit(text: &str, cursor: Option<(usize, usize)>) -> Edit {
        Edit::Preedit(text.into(), cursor)
    }

    #[test]
    fn typing_without_composing_commits_each_new_character() {
        let mut ime = Bridge::new();
        assert_eq!(ime.update("h", (1, 1), None), [commit("h")]);
        assert_eq!(ime.update("htt", (3, 3), None), [commit("tt")]);
        // The same state again (a second read): nothing.
        assert_eq!(ime.update("htt", (3, 3), None), []);
        // Deleted from the buffer: deleted before the caret.
        assert_eq!(ime.update("h", (1, 1), None), [Edit::Delete(2)]);
        // A change in the middle: back to where it differs, then the rest again.
        assert_eq!(ime.update("hat", (3, 3), None), [commit("at")]);
        assert_eq!(
            ime.update("hut", (2, 2), None),
            [Edit::Delete(2), commit("ut")]
        );
    }

    #[test]
    fn composed_text_is_shown_until_it_is_typed() {
        let mut ime = Bridge::new();
        // Japanese: kana being composed, then converted, then committed.
        assert_eq!(
            ime.update("や", (1, 1), Some((0, 1))),
            [preedit("や", Some((3, 3)))]
        );
        assert_eq!(
            ime.update("やま", (2, 2), Some((0, 2))),
            [preedit("やま", Some((6, 6)))]
        );
        assert_eq!(
            ime.update("山", (1, 1), Some((0, 1))),
            [preedit("山", Some((3, 3)))]
        );
        assert_eq!(
            ime.update("山", (1, 1), None),
            [preedit("", None), commit("山")]
        );
        // The next word composes after it.
        assert_eq!(
            ime.update("山だ", (2, 2), Some((1, 2))),
            [preedit("だ", Some((3, 3)))]
        );
        // The keyboard's cursor moved inside the composed part.
        assert_eq!(
            ime.update("山だ", (1, 1), Some((1, 2))),
            [preedit("だ", Some((0, 0)))]
        );
        assert_eq!(
            ime.update("山田", (2, 2), None),
            [preedit("", None), commit("田")]
        );
        // Typed and composing again in one read (two reads were merged).
        assert_eq!(
            ime.update("山田さ", (3, 3), Some((2, 3))),
            [preedit("さ", Some((3, 3)))]
        );
        assert_eq!(
            ime.update("山田さん", (4, 4), Some((3, 4))),
            [preedit("", None), commit("さ"), preedit("ん", Some((3, 3)))]
        );
    }

    #[test]
    fn offsets_count_utf16_units() {
        let mut ime = Bridge::new();
        // An emoji is two UTF-16 units and four bytes.
        assert_eq!(
            ime.update("😀a", (3, 3), Some((2, 3))),
            [commit("😀"), preedit("a", Some((1, 1)))]
        );
        // Out of range: clamped to the text.
        assert_eq!(
            ime.update("😀ab", (9, 9), Some((2, 9))),
            [preedit("ab", Some((2, 2)))]
        );
    }

    #[test]
    fn a_word_composed_again_leaves_the_text_and_comes_back() {
        let mut ime = Bridge::new();
        assert_eq!(ime.update("hello", (5, 5), None), [commit("hello")]);
        // The keyboard takes the last word back to correct it.
        assert_eq!(
            ime.update("hello", (5, 5), Some((0, 5))),
            [Edit::Delete(5), preedit("hello", Some((5, 5)))]
        );
        assert_eq!(
            ime.update("help", (4, 4), None),
            [preedit("", None), commit("help")]
        );
    }

    #[test]
    fn finishing_types_the_composed_part_and_ignores_reads_from_before() {
        let mut ime = Bridge::new();
        assert_eq!(
            ime.update("ab", (2, 2), Some((1, 2))),
            [commit("a"), preedit("b", Some((1, 1)))]
        );
        assert_eq!(ime.finish(), [preedit("", None), commit("b")]);
        assert!(ime.is_empty());
        // A read made before the buffer was emptied: ignored for this pass and the next.
        assert_eq!(ime.update("ab", (2, 2), Some((1, 2))), []);
        ime.end_pass();
        assert_eq!(ime.update("ab", (2, 2), Some((1, 2))), []);
        // What the keyboard types into the emptied buffer counts.
        assert_eq!(ime.update("c", (1, 1), None), [commit("c")]);

        // After two passes the old text is typing like any other.
        assert_eq!(ime.finish(), []);
        ime.end_pass();
        ime.end_pass();
        assert_eq!(ime.update("c", (1, 1), None), [commit("c")]);
        // Nothing to finish: nothing to ignore either.
        let mut empty = Bridge::new();
        assert_eq!(empty.finish(), []);
        assert_eq!(empty.update("x", (1, 1), None), [commit("x")]);
    }
}
