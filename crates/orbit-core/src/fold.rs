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
        self.folds.push(Fold { mark, closed });
        Some(mark)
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

    /// Whether `line` is inside a closed fold (not its first line).
    pub fn hidden(&self, line: usize) -> bool {
        self.fold_lines()
            .iter()
            .any(|(a, b, c)| *c && *a < line && line <= *b)
    }

    /// The last line of the outermost closed fold that starts at `line`
    /// and isn't itself hidden.
    pub fn closed_fold_at(&self, line: usize) -> Option<usize> {
        self.fold_lines()
            .into_iter()
            .filter(|(a, _, c)| *c && *a == line)
            .map(|(_, b, _)| b)
            .max()
    }

    /// The next line shown after `line`.
    pub fn next_visible(&self, line: usize) -> usize {
        self.closed_fold_at(line).unwrap_or(line) + 1
    }

    /// Lines shown in `from..to`.
    pub fn visible_rows(&self, from: usize, to: usize) -> usize {
        let mut n = 0;
        let mut l = from;
        while l < to {
            n += 1;
            l = self.next_visible(l);
        }
        n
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

    /// Opens or closes every fold.
    pub fn set_all_folds(&mut self, closed: bool) {
        for f in &mut self.folds {
            f.closed = closed;
        }
    }
}
