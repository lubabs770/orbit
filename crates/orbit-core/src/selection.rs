//! Helix-style selections: a non-empty, sorted, merged list of ranges.

use crate::graphemes::{next_grapheme, prev_grapheme};
use ropey::RopeSlice;

/// A range of char indices. `head` is where the cursor moves; `anchor` stays put.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Range {
    pub anchor: usize,
    pub head: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    ranges: Vec<Range>,
    primary: usize,
}

impl Range {
    pub fn new(anchor: usize, head: usize) -> Self {
        Self { anchor, head }
    }

    pub fn point(pos: usize) -> Self {
        Self::new(pos, pos)
    }

    pub fn from(&self) -> usize {
        self.anchor.min(self.head)
    }

    pub fn to(&self) -> usize {
        self.anchor.max(self.head)
    }

    pub fn len(&self) -> usize {
        self.to() - self.from()
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    /// True when the head is before the anchor.
    pub fn is_backward(&self) -> bool {
        self.head < self.anchor
    }

    /// Same span, pointing the same way as `self`.
    fn with_span(&self, from: usize, to: usize) -> Self {
        if self.is_backward() {
            Self::new(to, from)
        } else {
            Self::new(from, to)
        }
    }

    pub fn flip(&self) -> Self {
        Self::new(self.head, self.anchor)
    }

    /// The char the block cursor sits on.
    pub fn cursor(&self, text: RopeSlice) -> usize {
        if self.head > self.anchor {
            prev_grapheme(text, self.head)
        } else {
            self.head
        }
    }

    /// Moves the cursor to `pos`; with `extend`, keeps the anchor (Helix
    /// block-cursor semantics), otherwise collapses to one grapheme at `pos`.
    pub fn put_cursor(&self, text: RopeSlice, pos: usize, extend: bool) -> Self {
        if !extend {
            return Range::new(pos, next_grapheme(text, pos));
        }
        let anchor = if self.head >= self.anchor && pos < self.anchor {
            next_grapheme(text, self.anchor)
        } else if self.head < self.anchor && pos >= self.anchor {
            prev_grapheme(text, self.anchor)
        } else {
            self.anchor
        };
        if anchor <= pos {
            Range::new(anchor, next_grapheme(text, pos))
        } else {
            Range::new(anchor, pos)
        }
    }

    /// Snapped to grapheme boundaries and at least one grapheme wide. A
    /// cursor at the very end stays a bare point when `allow_eof_point`
    /// (insert mode), otherwise it covers the last grapheme.
    pub fn ensure_invariants(&self, text: RopeSlice, allow_eof_point: bool) -> Self {
        let len = text.len_chars();
        let snap = |p: usize| {
            let p = p.min(len);
            let b = prev_grapheme(text, next_grapheme(text, p));
            if b == p || p == len {
                p
            } else {
                b
            }
        };
        let (anchor, head) = (snap(self.anchor), snap(self.head));
        if anchor == head {
            if head >= len {
                if allow_eof_point {
                    return Range::point(len);
                }
                // At EOF: cover the last grapheme if there is one.
                let start = prev_grapheme(text, len);
                return Range::new(start, len);
            }
            // In insert mode the block points backwards, so text typed at
            // its cursor never lands past a neighbouring cursor's text.
            if allow_eof_point {
                return Range::new(next_grapheme(text, head), head);
            }
            return Range::new(head, next_grapheme(text, head));
        }
        Range::new(anchor, head)
    }
}

impl Selection {
    /// Builds a selection; empty input becomes a single cursor at 0.
    pub fn new(ranges: Vec<Range>, primary: usize) -> Self {
        if ranges.is_empty() {
            return Self::single(0, 0);
        }
        let primary = primary.min(ranges.len() - 1);
        let mut s = Self { ranges, primary };
        s.normalize();
        s
    }

    pub fn single(anchor: usize, head: usize) -> Self {
        Self {
            ranges: vec![Range::new(anchor, head)],
            primary: 0,
        }
    }

    pub fn point(pos: usize) -> Self {
        Self::single(pos, pos)
    }

    pub fn ranges(&self) -> &[Range] {
        &self.ranges
    }

    pub fn primary(&self) -> Range {
        self.ranges[self.primary]
    }

    pub fn primary_index(&self) -> usize {
        self.primary
    }

    pub fn len(&self) -> usize {
        self.ranges.len()
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    pub fn iter(&self) -> impl Iterator<Item = &Range> {
        self.ranges.iter()
    }

    /// Adds a range and makes it primary.
    pub fn push(&mut self, range: Range) {
        self.ranges.push(range);
        self.primary = self.ranges.len() - 1;
        self.normalize();
    }

    pub fn transform(&self, mut f: impl FnMut(Range) -> Range) -> Self {
        Self::new(self.ranges.iter().map(|r| f(*r)).collect(), self.primary)
    }

    pub fn ensure_invariants(&self, text: RopeSlice, allow_eof_point: bool) -> Self {
        self.transform(|r| r.ensure_invariants(text, allow_eof_point))
    }

    /// Keeps only the primary range.
    pub fn into_primary(self) -> Self {
        let r = self.primary();
        Self::single(r.anchor, r.head)
    }

    /// Replaces ranges keeping the primary index (clamped).
    pub fn with_ranges(&self, ranges: Vec<Range>) -> Self {
        Self::new(ranges, self.primary)
    }

    /// Sorts by start and merges overlapping ranges; the primary follows its range.
    pub fn normalize(&mut self) {
        let primary = self.ranges[self.primary];
        let mut indexed: Vec<(usize, Range)> = self.ranges.drain(..).enumerate().collect();
        indexed.sort_by_key(|(_, r)| (r.from(), r.to()));
        let mut out: Vec<Range> = Vec::with_capacity(indexed.len());
        let mut new_primary = 0;
        let mut primary_found = false;
        for (i, r) in indexed {
            let is_primary = !primary_found && r == primary && i == self.primary;
            if let Some(last) = out.last_mut() {
                let overlaps = r.from() < last.to() || r.from() == last.from();
                if overlaps {
                    let (from, to) = (last.from().min(r.from()), last.to().max(r.to()));
                    *last = r.with_span(from, to);
                    if is_primary {
                        new_primary = out.len() - 1;
                        primary_found = true;
                    }
                    continue;
                }
            }
            out.push(r);
            if is_primary {
                new_primary = out.len() - 1;
                primary_found = true;
            }
        }
        self.ranges = out;
        self.primary = new_primary;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_overlapping() {
        let s = Selection::new(
            vec![Range::new(5, 8), Range::new(0, 3), Range::new(2, 6)],
            0,
        );
        assert_eq!(s.ranges(), &[Range::new(0, 8)]);
        assert_eq!(s.primary_index(), 0);
    }

    #[test]
    fn primary_follows_merge() {
        let s = Selection::new(
            vec![Range::new(0, 1), Range::new(10, 12), Range::new(11, 14)],
            2,
        );
        assert_eq!(s.ranges(), &[Range::new(0, 1), Range::new(10, 14)]);
        assert_eq!(s.primary_index(), 1);
    }

    #[test]
    fn never_empty() {
        let s = Selection::new(vec![], 0);
        assert_eq!(s.ranges(), &[Range::point(0)]);
    }

    #[test]
    fn sorted_after_push() {
        let mut s = Selection::single(10, 11);
        s.push(Range::new(0, 1));
        assert_eq!(s.ranges(), &[Range::new(0, 1), Range::new(10, 11)]);
        assert_eq!(
            s.primary(),
            Range::new(0, 1),
            "pushed range becomes primary"
        );
    }

    #[test]
    fn points_at_same_position_merge_but_adjacent_ranges_do_not() {
        let s = Selection::new(vec![Range::point(3), Range::point(3)], 1);
        assert_eq!(s.ranges().len(), 1);
        let s = Selection::new(vec![Range::new(0, 2), Range::new(2, 4)], 0);
        assert_eq!(s.ranges().len(), 2);
    }

    #[test]
    fn point_at_range_start_merges() {
        let s = Selection::new(vec![Range::point(3), Range::new(3, 5)], 0);
        assert_eq!(s.ranges(), &[Range::new(3, 5)]);
    }

    #[test]
    fn merged_range_keeps_direction_of_later_range() {
        let s = Selection::new(vec![Range::new(4, 0), Range::new(2, 6)], 0);
        assert_eq!(s.ranges(), &[Range::new(0, 6)]);
        let s = Selection::new(vec![Range::new(0, 4), Range::new(6, 2)], 0);
        assert_eq!(s.ranges(), &[Range::new(6, 0)]);
    }
}
