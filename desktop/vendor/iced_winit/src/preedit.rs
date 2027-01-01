// PATCH (hermes-android): Wayland/IME preedit selection ranges can arrive
// inverted (`start > end`), out of bounds, or off a UTF-8 char boundary.
// Normalize them before slicing so IME composition cannot panic.

use std::ops::Range;

/// Clamps `index` to `content.len()` and walks back to the nearest UTF-8 char boundary.
fn clamp_char_boundary(content: &str, index: usize) -> usize {
    let mut idx = index.min(content.len());
    while idx > 0 && !content.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

/// Normalizes an IME preedit byte range so that `start <= end <= content.len()`
/// and both bounds lie on UTF-8 character boundaries of `content`.
pub(crate) fn normalize_selection(
    content: &str,
    start: usize,
    end: usize,
) -> Range<usize> {
    let (lo, hi) = if start <= end {
        (start, end)
    } else {
        (end, start)
    };

    clamp_char_boundary(content, lo)..clamp_char_boundary(content, hi)
}

/// Splits `content` into `(before, selected, after)` using a normalized byte range.
pub(crate) fn split_selection(
    content: &str,
    start: usize,
    end: usize,
) -> (&str, &str, &str) {
    let range = normalize_selection(content, start, end);
    (
        &content[..range.start],
        &content[range.start..range.end],
        &content[range.end..],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_range_preserved() {
        assert_eq!(normalize_selection("日本語", 0, 3), 0..3);
        assert_eq!(split_selection("日本語", 0, 3), ("", "日", "本語"));
    }

    #[test]
    fn inverted_range_does_not_panic() {
        // Reproduces the Wayland IME crash: "byte range starts at 9 but ends at 3"
        assert_eq!(normalize_selection("日本語", 9, 3), 3..9);
        assert_eq!(split_selection("日本語", 9, 3), ("日", "本語", ""));
    }

    #[test]
    fn collapsed_caret_range() {
        assert_eq!(normalize_selection("日本語", 6, 6), 6..6);
        assert_eq!(split_selection("日本語", 6, 6), ("日本", "", "語"));
    }

    #[test]
    fn out_of_bounds_and_non_boundary_clamped() {
        assert_eq!(normalize_selection("日本語", 1, 99), 0..9);
        assert_eq!(split_selection("日本語", 1, 99), ("", "日本語", ""));
        assert_eq!(normalize_selection("日本語", 99, 4), 3..9);
        assert_eq!(split_selection("日本語", 99, 4), ("日", "本語", ""));
    }

    #[test]
    fn empty_content_is_safe() {
        assert_eq!(normalize_selection("", 9, 3), 0..0);
        assert_eq!(split_selection("", 9, 3), ("", "", ""));
    }
}
