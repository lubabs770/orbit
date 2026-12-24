//! Undo tree over whole transactions (one command = one step).
//!
//! Revisions are stored in creation order; each knows its parent. Undo
//! walks to the parent, redo to the most recently visited child, and
//! `:earlier` / `:later` move through creation order (or time), so a
//! branch abandoned by undo-then-edit is never lost.

use std::time::{Duration, Instant};

use crate::selection::Selection;
use crate::transaction::{ChangeSet, Transaction};

#[derive(Debug, Clone)]
struct Revision {
    parent: usize,
    /// Child redo goes to: the newest, or the last one walked through.
    last_child: Option<usize>,
    /// From the parent to this revision; carries the selection after it.
    forward: Transaction,
    /// From this revision back to the parent; carries the selection before.
    inverse: Transaction,
    at: Instant,
    /// Where the folds were before and after: undo and redo put them back
    /// (mapping alone can't tell text put back at a fold's first line from
    /// text put back just above it).
    folds: (FoldMarks, FoldMarks),
}

/// (mark, start, end) of each fold.
pub type FoldMarks = Vec<(u64, usize, usize)>;

#[derive(Debug, Clone)]
struct Pending {
    forward: ChangeSet,
    inverse: ChangeSet,
    before: Option<Selection>,
    after: Option<Selection>,
    folds: Option<(FoldMarks, FoldMarks)>,
}

#[derive(Debug, Clone)]
pub struct History {
    /// Index 0 is the root (the text as opened); its transactions are empty.
    revisions: Vec<Revision>,
    current: usize,
    /// Open undo-group nesting depth and the changes collected so far.
    depth: usize,
    pending: Option<Pending>,
    /// Revision at the last save.
    saved: usize,
    /// Saved mid-group: the save covers the pending changes.
    save_after_flush: bool,
    /// Fold positions for the editor to restore after an undo or redo.
    restore: Option<FoldMarks>,
}

impl Default for History {
    fn default() -> Self {
        let empty = Transaction {
            changes: ChangeSet::default(),
            selection: None,
        };
        History {
            revisions: vec![Revision {
                parent: 0,
                last_child: None,
                forward: empty.clone(),
                inverse: empty,
                at: Instant::now(),
                folds: Default::default(),
            }],
            current: 0,
            depth: 0,
            pending: None,
            saved: 0,
            save_after_flush: false,
            restore: None,
        }
    }
}

impl History {
    /// Records an applied change as a new child of the current revision.
    pub fn commit(&mut self, forward: Transaction, inverse: Transaction) {
        let id = self.revisions.len();
        self.revisions.push(Revision {
            parent: self.current,
            last_child: None,
            forward,
            inverse,
            at: Instant::now(),
            folds: Default::default(),
        });
        self.revisions[self.current].last_child = Some(id);
        self.current = id;
    }

    /// Records a change; inside an open group it is folded into one step.
    /// `None` selections (an edit no window made) leave undo to map the
    /// views' own selections instead of jumping.
    pub fn record(
        &mut self,
        forward: ChangeSet,
        inverse: ChangeSet,
        before: Option<Selection>,
        after: Option<Selection>,
    ) {
        if forward.is_empty() {
            if let Some(p) = &mut self.pending {
                p.after = after.or(p.after.take());
            }
            return;
        }
        if self.depth == 0 {
            self.commit(
                Transaction {
                    changes: forward,
                    selection: after,
                },
                Transaction {
                    changes: inverse,
                    selection: before,
                },
            );
            return;
        }
        self.pending = Some(match self.pending.take() {
            None => Pending {
                forward,
                inverse,
                before,
                after,
                folds: None,
            },
            Some(p) => Pending {
                forward: p.forward.compose(forward),
                inverse: inverse.compose(p.inverse),
                before: p.before.or(before),
                after: after.or(p.after),
                folds: p.folds,
            },
        });
    }

    pub fn begin_group(&mut self) {
        self.depth += 1;
    }

    pub fn end_group(&mut self) {
        self.depth = self.depth.saturating_sub(1);
        if self.depth == 0 {
            self.flush();
        }
    }

    /// Where folds were before and after the change just recorded (call
    /// right after [`record`](Self::record) with a non-empty change).
    pub fn note_folds(&mut self, before: FoldMarks, after: FoldMarks) {
        if before.is_empty() && after.is_empty() {
            return;
        }
        if let Some(p) = &mut self.pending {
            let first = p.folds.take().map_or(before, |f| f.0);
            p.folds = Some((first, after));
        } else if self.current > 0 {
            self.revisions[self.current].folds = (before, after);
        }
    }

    /// Fold positions to put back after the undo or redo just taken.
    pub fn take_fold_restore(&mut self) -> Option<FoldMarks> {
        self.restore.take()
    }

    fn flush(&mut self) {
        if let Some(p) = self.pending.take() {
            self.commit(
                Transaction {
                    changes: p.forward,
                    selection: p.after,
                },
                Transaction {
                    changes: p.inverse,
                    selection: p.before,
                },
            );
            if let Some(f) = p.folds {
                self.revisions[self.current].folds = f;
            }
        }
        if std::mem::take(&mut self.save_after_flush) {
            self.saved = self.current;
        }
    }

    /// Marks the current text (including changes still in an open group)
    /// as saved.
    pub fn mark_saved(&mut self) {
        if self.pending.is_some() {
            self.save_after_flush = true;
        } else {
            self.saved = self.current;
        }
    }

    /// Whether the text differs from the last save, judged by history.
    pub fn is_modified(&self) -> bool {
        if self.save_after_flush {
            return false;
        }
        self.pending.as_ref().is_some_and(|p| !p.forward.is_empty()) || self.saved != self.current
    }

    /// The transaction to apply to undo the latest change.
    pub fn undo(&mut self) -> Option<Transaction> {
        self.flush();
        if self.current == 0 {
            return None;
        }
        let rev = &self.revisions[self.current];
        let txn = rev.inverse.clone();
        self.restore = Some(rev.folds.0.clone());
        self.current = rev.parent;
        Some(txn)
    }

    /// The transaction to apply to redo the next undone change.
    pub fn redo(&mut self) -> Option<Transaction> {
        self.flush();
        let child = self.revisions[self.current].last_child?;
        self.current = child;
        self.restore = Some(self.revisions[child].folds.1.clone());
        Some(self.revisions[child].forward.clone())
    }

    /// Id of the current revision (0 = as opened).
    pub fn current_revision(&self) -> usize {
        self.current
    }

    /// Number of revisions ever made, plus the root.
    pub fn revision_count(&self) -> usize {
        self.revisions.len()
    }

    pub fn can_undo(&self) -> bool {
        self.current > 0 || self.pending.is_some()
    }

    pub fn can_redo(&self) -> bool {
        self.revisions[self.current].last_child.is_some()
    }

    /// Merges the newest `n` revisions into one undo step, if they are a
    /// plain chain ending at the current revision (nothing else happened
    /// in between). Used for a streamed command: many chunks, one undo.
    /// True while an undo group (insert mode, a running command) is open.
    pub fn in_group(&self) -> bool {
        self.depth > 0 || self.pending.is_some()
    }

    pub fn squash_last(&mut self, n: usize) -> bool {
        // an open group (insert mode) holds someone else's changes: the
        // newest revisions may not be what the caller counted
        if self.depth > 0 || self.pending.is_some() {
            return false;
        }
        let len = self.revisions.len();
        if n < 2 || n >= len || self.current != len - 1 {
            return n == 1 && self.current == len - 1;
        }
        let first = len - n;
        if (first + 1..len).any(|r| self.revisions[r].parent != r - 1) {
            return false;
        }
        let base = self.revisions[first].parent;
        let tail = self.revisions.split_off(first);
        let mut forward = tail[0].forward.clone();
        let mut inverse = tail[0].inverse.clone();
        for r in &tail[1..] {
            forward = Transaction {
                changes: forward.changes.compose(r.forward.changes.clone()),
                selection: r.forward.selection.clone().or(forward.selection),
            };
            inverse = Transaction {
                changes: r.inverse.changes.clone().compose(inverse.changes),
                selection: inverse.selection.or(r.inverse.selection.clone()),
            };
        }
        if self.saved >= first {
            // the save was mid-stream: no revision matches it any more
            self.saved = if self.saved == len - 1 {
                first
            } else {
                usize::MAX
            };
        }
        self.revisions[base].last_child = None;
        self.current = base;
        self.commit(forward, inverse);
        true
    }

    /// Moves to revision `to`: undo up to the common ancestor, redo down.
    /// Returns the transactions to apply, in order.
    pub fn jump_to(&mut self, to: usize) -> Vec<Transaction> {
        self.flush();
        let to = to.min(self.revisions.len() - 1);
        let ancestors = |mut r: usize| {
            let mut v = vec![r];
            while r != 0 {
                r = self.revisions[r].parent;
                v.push(r);
            }
            v
        };
        let up = ancestors(self.current);
        let mut down = ancestors(to);
        let lca = *up.iter().find(|r| down.contains(r)).unwrap_or(&0);
        let mut out = Vec::new();
        for &r in up.iter().take_while(|&&r| r != lca) {
            out.push(self.revisions[r].inverse.clone());
        }
        down.truncate(down.iter().position(|&r| r == lca).unwrap_or(down.len()));
        for &r in down.iter().rev() {
            let parent = self.revisions[r].parent;
            self.revisions[parent].last_child = Some(r);
            out.push(self.revisions[r].forward.clone());
        }
        self.current = to;
        out
    }

    /// `n` revisions back in creation order (`:earlier n`).
    pub fn earlier(&mut self, n: usize) -> Vec<Transaction> {
        self.flush();
        self.jump_to(self.current.saturating_sub(n))
    }

    /// `n` revisions forward in creation order (`:later n`).
    pub fn later(&mut self, n: usize) -> Vec<Transaction> {
        self.flush();
        self.jump_to(self.current.saturating_add(n))
    }

    /// The newest revision made at least `d` before the current one.
    pub fn earlier_by(&mut self, d: Duration) -> Vec<Transaction> {
        self.flush();
        let Some(t) = self.revisions[self.current].at.checked_sub(d) else {
            return self.jump_to(0);
        };
        let to = self.revisions.iter().rposition(|r| r.at <= t).unwrap_or(0);
        self.jump_to(to)
    }

    /// The newest revision made within `d` after the current one.
    pub fn later_by(&mut self, d: Duration) -> Vec<Transaction> {
        self.flush();
        // A time past what Instant can hold means "the newest".
        let to = match self.revisions[self.current].at.checked_add(d) {
            Some(t) => self
                .revisions
                .iter()
                .rposition(|r| r.at <= t)
                .unwrap_or(0)
                .max(self.current),
            None => self.revisions.len() - 1,
        };
        self.jump_to(to)
    }
}

#[cfg(test)]
mod saved_tests {
    use super::*;

    #[test]
    fn later_by_a_huge_time_does_not_panic() {
        let mut h = History::default();
        h.later_by(Duration::from_secs(u64::MAX / 2));
    }
    use crate::{ChangeSet, Rope, Selection};

    fn change(h: &mut History, text: &mut Rope, at: usize) {
        let cs = ChangeSet::from_changes(text.len_chars(), [(at, at, Some("x".to_string()))]);
        let inv = cs.invert(text);
        cs.apply(text);
        h.record(
            cs,
            inv,
            Some(Selection::point(0)),
            Some(Selection::point(0)),
        );
    }

    #[test]
    fn undo_back_to_save_is_unmodified() {
        let mut h = History::default();
        let mut t = Rope::from_str("ab");
        assert!(!h.is_modified());
        change(&mut h, &mut t, 0);
        assert!(h.is_modified());
        h.mark_saved();
        assert!(!h.is_modified());
        change(&mut h, &mut t, 0);
        assert!(h.is_modified());
        h.undo();
        assert!(!h.is_modified(), "back at the saved revision");
        h.undo();
        assert!(h.is_modified());
        // a new edit after undoing past the save branches; the saved
        // revision is still reachable through the tree
        change(&mut h, &mut t, 0);
        h.undo();
        h.redo();
        assert!(h.is_modified());
        h.jump_to(1);
        assert!(!h.is_modified(), "jumped back to the saved branch");
    }

    #[test]
    fn save_inside_group_covers_pending() {
        let mut h = History::default();
        let mut t = Rope::from_str("ab");
        h.begin_group();
        change(&mut h, &mut t, 0);
        h.mark_saved();
        assert!(!h.is_modified());
        h.end_group();
        assert!(!h.is_modified());
        h.undo();
        assert!(h.is_modified());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Rope;

    fn step(doc: &mut Rope, h: &mut History, from: usize, to: usize, text: &str) {
        let before = Selection::point(from);
        let fwd = Transaction::change(doc, [(from, to, Some(text.to_string()))])
            .with_selection(Selection::point(from + text.chars().count()));
        let inv = Transaction {
            changes: fwd.changes.invert(doc),
            selection: Some(before),
        };
        fwd.changes.apply(doc);
        h.commit(fwd, inv);
    }

    #[test]
    fn history_undo_redo_truncate() {
        let mut doc = Rope::from_str("abc");
        let mut h = History::default();
        step(&mut doc, &mut h, 0, 0, "1");
        step(&mut doc, &mut h, 4, 4, "2");
        assert_eq!(doc.to_string(), "1abc2");

        let u = h.undo().unwrap();
        u.changes.apply(&mut doc);
        assert_eq!(doc.to_string(), "1abc");
        assert_eq!(u.selection, Some(Selection::point(4)));

        let r = h.redo().unwrap();
        r.changes.apply(&mut doc);
        assert_eq!(doc.to_string(), "1abc2");
        assert!(h.redo().is_none());

        h.undo().unwrap().changes.apply(&mut doc);
        step(&mut doc, &mut h, 0, 1, "X");
        assert_eq!(doc.to_string(), "Xabc");
        assert!(
            !h.can_redo(),
            "redo follows the new branch, which has no child"
        );
        h.undo().unwrap().changes.apply(&mut doc);
        h.undo().unwrap().changes.apply(&mut doc);
        assert_eq!(doc.to_string(), "abc");
        assert!(h.undo().is_none());
    }

    #[test]
    fn group_folds_into_one_step_with_selection_before() {
        let mut doc = Rope::from_str("abc");
        let mut h = History::default();
        h.begin_group();
        for (i, ch) in ["x", "y", "z"].iter().enumerate() {
            let before = Selection::point(i);
            let fwd = ChangeSet::from_changes(doc.len_chars(), [(i, i, Some(ch.to_string()))]);
            let inv = fwd.invert(&doc);
            fwd.apply(&mut doc);
            h.record(fwd, inv, Some(before), Some(Selection::point(i + 1)));
        }
        h.end_group();
        assert_eq!(doc.to_string(), "xyzabc");
        let u = h.undo().unwrap();
        u.changes.apply(&mut doc);
        assert_eq!(doc.to_string(), "abc");
        assert_eq!(u.selection, Some(Selection::point(0)));
        assert!(h.undo().is_none());
        h.redo().unwrap().changes.apply(&mut doc);
        assert_eq!(doc.to_string(), "xyzabc");
    }

    #[test]
    fn earlier_later_cross_branches() {
        let mut doc = Rope::from_str("abc");
        let mut h = History::default();
        step(&mut doc, &mut h, 0, 0, "1"); // rev 1: 1abc
        step(&mut doc, &mut h, 4, 4, "2"); // rev 2: 1abc2
        h.undo().unwrap().changes.apply(&mut doc);
        step(&mut doc, &mut h, 0, 1, "X"); // rev 3 (branch): Xabc
        assert_eq!(doc.to_string(), "Xabc");
        let apply = |doc: &mut Rope, txns: Vec<Transaction>| {
            txns.into_iter().for_each(|t| t.changes.apply(doc))
        };
        apply(&mut doc, h.earlier(1));
        assert_eq!(
            doc.to_string(),
            "1abc2",
            "earlier reaches the abandoned branch"
        );
        apply(&mut doc, h.earlier(5));
        assert_eq!(doc.to_string(), "abc");
        apply(&mut doc, h.later(3));
        assert_eq!(doc.to_string(), "Xabc");
        apply(&mut doc, h.jump_to(2));
        h.undo().unwrap().changes.apply(&mut doc);
        h.redo().unwrap().changes.apply(&mut doc);
        assert_eq!(
            doc.to_string(),
            "1abc2",
            "redo follows the branch last walked"
        );
        apply(&mut doc, h.earlier_by(Duration::from_secs(3600)));
        assert_eq!(doc.to_string(), "abc");
        apply(&mut doc, h.later_by(Duration::from_secs(3600)));
        assert_eq!(doc.to_string(), "Xabc");
    }

    #[test]
    fn squash_last_makes_one_undo_step() {
        let mut doc = Rope::from_str("abc");
        let mut h = History::default();
        step(&mut doc, &mut h, 0, 0, "1");
        step(&mut doc, &mut h, 4, 4, "x");
        step(&mut doc, &mut h, 5, 5, "y");
        step(&mut doc, &mut h, 6, 6, "z");
        assert!(h.squash_last(3));
        assert_eq!(doc.to_string(), "1abcxyz");
        h.undo().unwrap().changes.apply(&mut doc);
        assert_eq!(doc.to_string(), "1abc", "the three chunks undo together");
        h.redo().unwrap().changes.apply(&mut doc);
        assert_eq!(doc.to_string(), "1abcxyz");
        h.undo().unwrap().changes.apply(&mut doc);
        h.undo().unwrap().changes.apply(&mut doc);
        assert_eq!(doc.to_string(), "abc");
        // not a chain ending at current: refused
        let mut h2 = History::default();
        let mut d2 = Rope::from_str("ab");
        step(&mut d2, &mut h2, 0, 0, "1");
        step(&mut d2, &mut h2, 0, 0, "2");
        h2.undo().unwrap().changes.apply(&mut d2);
        assert!(!h2.squash_last(2));
    }
}
