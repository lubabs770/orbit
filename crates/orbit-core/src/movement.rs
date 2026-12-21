//! Motions with Helix semantics. Behaviour follows Helix; code is Orbit's own.

use ropey::RopeSlice;

use crate::graphemes::{is_line_ending, next_grapheme, prev_grapheme};
use crate::selection::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cat {
    Eol,
    Space,
    Word,
    Punct,
}

fn cat(c: char) -> Cat {
    if is_line_ending(c) {
        Cat::Eol
    } else if c.is_whitespace() {
        Cat::Space
    } else if c.is_alphanumeric() || c == '_' {
        Cat::Word
    } else {
        Cat::Punct
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WordTarget {
    NextStart,
    NextEnd,
    PrevStart,
    NextLongStart,
    NextLongEnd,
    PrevLongStart,
}

impl WordTarget {
    fn is_prev(self) -> bool {
        matches!(self, WordTarget::PrevStart | WordTarget::PrevLongStart)
    }

    fn is_long(self) -> bool {
        matches!(
            self,
            WordTarget::NextLongStart | WordTarget::NextLongEnd | WordTarget::PrevLongStart
        )
    }

    fn reached(self, prev: char, next: char) -> bool {
        let boundary = if self.is_long() {
            match (cat(prev), cat(next)) {
                (Cat::Word, Cat::Punct) | (Cat::Punct, Cat::Word) => false,
                (a, b) => a != b,
            }
        } else {
            cat(prev) != cat(next)
        };
        if !boundary {
            return false;
        }
        match self {
            WordTarget::NextStart | WordTarget::NextLongStart => {
                is_line_ending(next) || !next.is_whitespace()
            }
            WordTarget::NextEnd
            | WordTarget::NextLongEnd
            | WordTarget::PrevStart
            | WordTarget::PrevLongStart => !prev.is_whitespace() || is_line_ending(next),
        }
    }
}

/// Word motion: returns the range the motion selects.
pub fn word_move(text: RopeSlice, range: Range, count: usize, target: WordTarget) -> Range {
    let len = text.len_chars();
    let prev = target.is_prev();
    if (prev && range.head == 0) || (!prev && range.head >= len) {
        return range;
    }
    // Normalise for block-cursor semantics; the anchor doesn't matter.
    let mut r = if prev {
        if range.anchor < range.head {
            Range::new(range.head, prev_grapheme(text, range.head))
        } else {
            Range::new(next_grapheme(text, range.head), range.head)
        }
    } else if range.anchor < range.head {
        Range::new(prev_grapheme(text, range.head), range.head)
    } else {
        Range::new(range.head, next_grapheme(text, range.head))
    };
    for _ in 0..count {
        let next = step_word(text, r, target);
        if next == r {
            break;
        }
        r = next;
    }
    r
}

fn step_word(text: RopeSlice, origin: Range, target: WordTarget) -> Range {
    let len = text.len_chars();
    let prev = target.is_prev();
    // `head` is a position between chars; for backward motions the char
    // "ahead" is the one before `head`.
    let char_ahead = |h: usize| -> Option<char> {
        if prev {
            (h > 0).then(|| text.char(h - 1))
        } else {
            (h < len).then(|| text.char(h))
        }
    };
    let char_behind = |h: usize| -> Option<char> {
        if prev {
            (h < len).then(|| text.char(h))
        } else {
            (h > 0).then(|| text.char(h - 1))
        }
    };
    let advance = |h: &mut usize| {
        if prev {
            *h = h.saturating_sub(1)
        } else {
            *h += 1
        }
    };
    let mut anchor = origin.anchor;
    let mut head = origin.head;
    let mut prev_ch = char_behind(head);
    // Skip leading line endings.
    while let Some(c) = char_ahead(head) {
        if is_line_ending(c) {
            prev_ch = Some(c);
            advance(&mut head);
        } else {
            break;
        }
    }
    if prev_ch.is_some_and(is_line_ending) {
        anchor = head;
    }
    let head_start = head;
    while let Some(next_ch) = char_ahead(head) {
        if prev_ch.is_none() || target.reached(prev_ch.unwrap(), next_ch) {
            if head == head_start {
                anchor = head;
            } else {
                break;
            }
        }
        prev_ch = Some(next_ch);
        advance(&mut head);
    }
    Range::new(anchor, head)
}

/// Finds the `count`-th `ch` from `pos` on the same line. `till` stops one
/// short (t/T). Returns the char index the cursor should land on.
pub fn find_char(
    text: RopeSlice,
    pos: usize,
    ch: char,
    forward: bool,
    till: bool,
    count: usize,
) -> Option<usize> {
    let len = text.len_chars();
    let mut found = None;
    let mut remaining = count.max(1);
    if forward {
        let mut i = pos + 1 + usize::from(till);
        while i < len {
            let c = text.char(i);
            if is_line_ending(c) && ch != '\n' {
                break;
            }
            if c == ch {
                remaining -= 1;
                if remaining == 0 {
                    found = Some(if till { i - 1 } else { i });
                    break;
                }
            }
            i += 1;
        }
    } else {
        let mut i = pos.checked_sub(1 + usize::from(till))?;
        loop {
            let c = text.char(i);
            if is_line_ending(c) && ch != '\n' {
                break;
            }
            if c == ch {
                remaining -= 1;
                if remaining == 0 {
                    found = Some(if till { i + 1 } else { i });
                    break;
                }
            }
            if i == 0 {
                break;
            }
            i -= 1;
        }
    }
    found
}

/// Char index of the end of `line`'s content (before its line ending).
pub fn line_end(text: RopeSlice, line: usize) -> usize {
    let start = text.line_to_char(line);
    let slice = text.line(line);
    let mut n = slice.len_chars();
    while n > 0 && is_line_ending(slice.char(n - 1)) {
        n -= 1;
    }
    start + n
}

pub fn first_nonblank(text: RopeSlice, line: usize) -> usize {
    let start = text.line_to_char(line);
    let end = line_end(text, line);
    (start..end)
        .find(|&i| !text.char(i).is_whitespace())
        .unwrap_or(start)
}

/// Number of lines, not counting an empty last line after a final newline.
/// Display width of one grapheme starting at display column `x`.
fn grapheme_cols(g: &str, x: usize, tab: usize) -> usize {
    if g == "\t" {
        tab.max(1) - x % tab.max(1)
    } else {
        unicode_width::UnicodeWidthStr::width(g).max(1)
    }
}

/// Display column of char `pos` within its line (tabs and wide chars
/// counted by width, as the screen shows them).
pub fn display_col(text: RopeSlice, pos: usize, tab: usize) -> usize {
    use unicode_segmentation::UnicodeSegmentation;
    let pos = pos.min(text.len_chars());
    let start = text.line_to_char(text.char_to_line(pos));
    let s = text.slice(start..pos).to_string();
    s.graphemes(true)
        .fold(0, |x, g| x + grapheme_cols(g, x, tab))
}

/// Char index at display column `col` of `line`, clamped to the line end.
pub fn char_at_col(text: RopeSlice, line: usize, col: usize, tab: usize) -> usize {
    use unicode_segmentation::UnicodeSegmentation;
    let line = line.min(line_count(text).saturating_sub(1));
    let start = text.line_to_char(line);
    let end = line_end(text, line);
    let s = text.slice(start..end).to_string();
    let (mut x, mut c) = (0usize, start);
    for g in s.graphemes(true) {
        let w = grapheme_cols(g, x, tab);
        if col < x + w {
            return c;
        }
        x += w;
        c += g.chars().count();
    }
    end
}

pub fn line_count(text: RopeSlice) -> usize {
    let n = text.len_lines();
    if n > 1 && text.line(n - 1).len_chars() == 0 {
        n - 1
    } else {
        n
    }
}

pub fn move_horizontal(
    text: RopeSlice,
    range: Range,
    forward: bool,
    count: usize,
    extend: bool,
) -> Range {
    let mut pos = range.cursor(text);
    for _ in 0..count {
        let next = if forward {
            next_grapheme(text, pos)
        } else {
            prev_grapheme(text, pos)
        };
        if next == pos {
            break;
        }
        pos = next;
    }
    // Never land on the phantom position past the final newline.
    pos = pos.min(text.len_chars());
    range.put_cursor(text, pos, extend)
}

pub fn move_vertical(
    text: RopeSlice,
    range: Range,
    down: bool,
    count: usize,
    extend: bool,
) -> Range {
    // ponytail: no sticky column; add a per-range "preferred column" if it
    // annoys (Helix keeps one).
    let pos = range.cursor(text);
    let line = text.char_to_line(pos);
    let col = pos - text.line_to_char(line);
    let last = line_count(text).saturating_sub(1);
    let target = if down {
        (line + count).min(last)
    } else {
        line.saturating_sub(count)
    };
    let start = text.line_to_char(target);
    let end = line_end(text, target);
    let new_pos = (start + col).min(end.max(start));
    range.put_cursor(text, new_pos, extend)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ropey::Rope;

    #[test]
    fn next_word_start_selects_word_and_trailing_space() {
        let r = Rope::from_str("foo bar baz");
        let s = r.slice(..);
        let got = word_move(s, Range::new(0, 1), 1, WordTarget::NextStart);
        assert_eq!(got, Range::new(0, 4));
        let got = word_move(s, got, 1, WordTarget::NextStart);
        assert_eq!(got, Range::new(4, 8));
    }

    #[test]
    fn next_word_end_and_prev_start() {
        let r = Rope::from_str("foo bar");
        let s = r.slice(..);
        assert_eq!(
            word_move(s, Range::new(0, 1), 1, WordTarget::NextEnd),
            Range::new(0, 3)
        );
        assert_eq!(
            word_move(s, Range::new(5, 6), 1, WordTarget::PrevStart),
            Range::new(6, 4)
        );
    }

    #[test]
    fn find_char_on_line() {
        let r = Rope::from_str("a,b,c\nd,e");
        let s = r.slice(..);
        assert_eq!(find_char(s, 0, ',', true, false, 2), Some(3));
        assert_eq!(
            find_char(s, 0, ',', true, true, 1),
            Some(2),
            "till skips the adjacent match"
        );
        assert_eq!(
            find_char(s, 0, 'd', true, false, 1),
            None,
            "stops at line end"
        );
        assert_eq!(find_char(s, 4, 'a', false, false, 1), Some(0));
    }

    #[test]
    fn vertical_clamps_column() {
        let r = Rope::from_str("hello\nhi\nworld");
        let s = r.slice(..);
        let got = move_vertical(s, Range::new(4, 5), true, 1, false);
        assert_eq!(got, Range::new(8, 9), "clamped onto the newline after 'hi'");
    }
}
