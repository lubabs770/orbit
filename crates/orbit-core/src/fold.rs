//! Folds (M4): ranges of lines shown as their first line plus a count.
//! Each is a tracked mark, so it follows edits. Runbooks fold long output;
//! `zf` folds the selected lines; Lua can add them too.

use crate::editor::Buffer;

#[derive(Debug, Clone)]
pub struct Fold {
    pub mark: u64,
    pub closed: bool,
}

impl Buffer {
    /// Folds lines `first..=last` (0-based); returns its mark.
    pub fn add_fold(&mut self, first: usize, last: usize, closed: bool) -> Option<u64> {
        let n = self.text.len_lines();
        if first >= last || last >= n {
            return None;
        }
        let start = self.text.line_to_char(first);
        let end = crate::movement::line_end(self.text.slice(..), last);
        let mark = self.marks.add(start, end);
        // folds whose text was deleted are gone for good: drop them
        let (marks, folds) = (&self.marks, &mut self.folds);
        folds.retain(|f| marks.get(f.mark).is_some_and(|(s, e)| s < e));
        self.folds.push(Fold { mark, closed });
        Some(mark)
    }

    /// Where each fold's mark is now, for undo to put back.
    pub fn fold_marks(&self) -> crate::history::FoldMarks {
        self.folds
            .iter()
            .filter_map(|f| self.marks.get(f.mark).map(|(s, e)| (f.mark, s, e)))
            .collect()
    }

    /// (first, last, closed) of every fold still spanning two lines or
    /// more, outermost first.
    pub fn fold_lines(&self) -> Vec<(usize, usize, bool)> {
        let t = &self.text;
        let mut v: Vec<_> = self
            .folds
            .iter()
            .filter_map(|f| {
                let (s, e) = self.marks.get(f.mark)?;
                let (a, b) = (t.char_to_line(s), t.char_to_line(e));
                (b > a).then_some((a, b, f.closed))
            })
            .collect();
        v.sort_by_key(|(a, b, _)| (*a, std::cmp::Reverse(*b)));
        v
    }

    /// Closed folds merged into sorted, disjoint `(first, last)` spans:
    /// lines `first+1..=last` are hidden. Take it once, then ask
    /// [`shown`], [`next_shown`], [`prev_shown`].
    pub fn closed_spans(&self) -> Vec<(usize, usize)> {
        let mut out: Vec<(usize, usize)> = Vec::new();
        for (a, b, closed) in self.fold_lines() {
            if !closed {
                continue;
            }
            match out.last_mut() {
                Some(l) if a <= l.1 => l.1 = l.1.max(b),
                _ => out.push((a, b)),
            }
        }
        out
    }

    /// Whether `line` is inside a closed fold (not its first line).
    pub fn hidden(&self, line: usize) -> bool {
        shown(&self.closed_spans(), line) != line
    }

    /// The last line of the closed fold that starts at `line`.
    pub fn closed_fold_at(&self, line: usize) -> Option<usize> {
        span_from(&self.closed_spans(), line)
    }

    /// The next line shown after `line`.
    pub fn next_visible(&self, line: usize) -> usize {
        next_shown(&self.closed_spans(), line)
    }

    /// The innermost fold containing `line`, as an index into `folds`.
    fn fold_index_at(&self, line: usize) -> Option<usize> {
        let t = &self.text;
        self.folds
            .iter()
            .enumerate()
            .filter_map(|(i, f)| {
                let (s, e) = self.marks.get(f.mark)?;
                let (a, b) = (t.char_to_line(s), t.char_to_line(e));
                (b > a && a <= line && line <= b).then_some((i, b - a))
            })
            .min_by_key(|(_, size)| *size)
            .map(|(i, _)| i)
    }

    /// Opens (`Some(false)`), closes (`Some(true)`) or toggles (`None`)
    /// the innermost fold at `line`; `false` if there is none.
    pub fn set_fold(&mut self, line: usize, closed: Option<bool>) -> bool {
        let Some(i) = self.fold_index_at(line) else {
            return false;
        };
        let f = &mut self.folds[i];
        f.closed = closed.unwrap_or(!f.closed);
        true
    }

    /// Opens every fold that hides `line`.
    pub fn reveal(&mut self, line: usize) {
        while self.hidden(line) {
            let t = &self.text;
            let hiding = self.folds.iter().position(|f| {
                f.closed
                    && self
                        .marks
                        .get(f.mark)
                        .is_some_and(|(s, e)| t.char_to_line(s) < line && line <= t.char_to_line(e))
            });
            match hiding {
                Some(i) => self.folds[i].closed = false,
                None => break,
            }
        }
    }

    /// Folds output that went in at chars `start..end`, closed and with
    /// the line above it, when it spans more than `over` lines.
    pub fn fold_if_long(&mut self, start: usize, end: usize, over: usize) {
        let (first, last) = (self.text.char_to_line(start), self.text.char_to_line(end));
        if last - first > over && first > 0 {
            self.add_fold(first - 1, last, true);
        }
    }

    /// Opens or closes every fold.
    pub fn set_all_folds(&mut self, closed: bool) {
        for f in &mut self.folds {
            f.closed = closed;
        }
    }
}

/// The line drawn for `line`: the first line of a closed fold hiding it,
/// or itself.
pub fn shown(spans: &[(usize, usize)], line: usize) -> usize {
    let i = spans.partition_point(|(a, _)| *a < line);
    match i.checked_sub(1).map(|i| spans[i]) {
        Some((a, b)) if line <= b => a,
        _ => line,
    }
}

/// The last line of the closed span starting at `line`.
pub fn span_from(spans: &[(usize, usize)], line: usize) -> Option<usize> {
    spans
        .binary_search_by_key(&line, |(a, _)| *a)
        .ok()
        .map(|i| spans[i].1)
}

/// The line shown after the shown line `line`.
pub fn next_shown(spans: &[(usize, usize)], line: usize) -> usize {
    span_from(spans, line).unwrap_or(line) + 1
}

/// The line shown before `line` (`0` stays `0`).
pub fn prev_shown(spans: &[(usize, usize)], line: usize) -> usize {
    shown(spans, line.saturating_sub(1))
}
