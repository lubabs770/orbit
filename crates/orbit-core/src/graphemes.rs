//! Grapheme-cluster helpers over ropes (char indices in, char indices out).

use ropey::RopeSlice;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

// ponytail: looks at a 32-char window; a single grapheme longer than that
// (pathological zalgo) is split. Widen the window if that ever matters.
const WINDOW: usize = 32;

/// Char index of the start of the next grapheme after `idx` (clamped to len).
pub fn next_grapheme(text: RopeSlice, idx: usize) -> usize {
    let len = text.len_chars();
    if idx >= len {
        return len;
    }
    let end = (idx + WINDOW).min(len);
    let s = text.slice(idx..end).to_string();
    let first = s
        .graphemes(true)
        .next()
        .map(|g| g.chars().count())
        .unwrap_or(1);
    idx + first
}

/// Char index of the start of the grapheme before `idx` (clamped to 0).
pub fn prev_grapheme(text: RopeSlice, idx: usize) -> usize {
    if idx == 0 {
        return 0;
    }
    let idx = idx.min(text.len_chars());
    let start = idx.saturating_sub(WINDOW);
    let s = text.slice(start..idx).to_string();
    let last = s
        .graphemes(true)
        .next_back()
        .map(|g| g.chars().count())
        .unwrap_or(1);
    idx - last
}

/// Display width of one grapheme starting at display column `x`: a tab
/// reaches the next multiple of `tab`, anything else is at least 1.
pub fn grapheme_width(g: &str, x: usize, tab: usize) -> usize {
    if g == "\t" {
        tab.max(1) - x % tab.max(1)
    } else {
        UnicodeWidthStr::width(g).max(1)
    }
}

pub fn is_line_ending(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r' | '\u{2028}' | '\u{2029}' | '\u{0B}' | '\u{0C}' | '\u{85}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ropey::Rope;

    #[test]
    fn steps_over_emoji_and_combining_marks() {
        let r = Rope::from_str("a👍🏽e\u{301}b");
        let s = r.slice(..);
        assert_eq!(next_grapheme(s, 0), 1);
        assert_eq!(next_grapheme(s, 1), 3, "emoji + skin tone is one grapheme");
        assert_eq!(next_grapheme(s, 3), 5, "e + combining acute");
        assert_eq!(prev_grapheme(s, 5), 3);
        assert_eq!(prev_grapheme(s, 3), 1);
        assert_eq!(next_grapheme(s, 6), 6);
        assert_eq!(grapheme_width("👍", 0, 4), 2);
        assert_eq!(grapheme_width("漢", 0, 4), 2);
        assert_eq!(grapheme_width("\t", 1, 4), 3);
    }
}
