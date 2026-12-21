//! Linear undo/redo over whole transactions (one command = one step).

use crate::selection::Selection;
use crate::transaction::{ChangeSet, Transaction};

#[derive(Debug, Clone)]
struct Revision {
    /// Re-applies the change; carries the selection after it.
    forward: Transaction,
    /// Undoes the change; carries the selection before it.
    inverse: Transaction,
}

#[derive(Debug, Clone)]
struct Pending {
    forward: ChangeSet,
    inverse: ChangeSet,
    before: Selection,
    after: Selection,
}

#[derive(Debug, Clone)]
pub struct History {
    revisions: Vec<Revision>,
    /// Number of revisions currently applied.
    current: usize,
    /// Open undo-group nesting depth and the changes collected so far.
    depth: usize,
    pending: Option<Pending>,
    /// `current` when the buffer was last saved; `None` once that revision
    /// is gone (undone, then overwritten by a new edit).
    saved: Option<usize>,
    /// Saved mid-group: the save covers the pending changes.
    save_after_flush: bool,
}

impl Default for History {
    fn default() -> Self {
        History {
            revisions: Vec::new(),
            current: 0,
            depth: 0,
            pending: None,
            saved: Some(0),
            save_after_flush: false,
        }
    }
}

impl History {
    /// Records an applied change. Drops anything that was undone.
    pub fn commit(&mut self, forward: Transaction, inverse: Transaction) {
        if self.saved.is_some_and(|s| s > self.current) {
            self.saved = None;
        }
        self.revisions.truncate(self.current);
        self.revisions.push(Revision { forward, inverse });
        self.current = self.revisions.len();
    }

    /// Records a change; inside an open group it is folded into one step.
    pub fn record(
        &mut self,
        forward: ChangeSet,
        inverse: ChangeSet,
        before: Selection,
        after: Selection,
    ) {
        if forward.is_empty() {
            if let Some(p) = &mut self.pending {
                p.after = after;
            }
            return;
        }
        if self.depth == 0 {
            self.commit(
                Transaction {
                    changes: forward,
                    selection: Some(after),
                },
                Transaction {
                    changes: inverse,
                    selection: Some(before),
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
            },
            Some(p) => Pending {
                forward: p.forward.compose(forward),
                inverse: inverse.compose(p.inverse),
                before: p.before,
                after,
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

    pub fn in_group(&self) -> bool {
        self.depth > 0
    }

    fn flush(&mut self) {
        if let Some(p) = self.pending.take() {
            self.commit(
                Transaction {
                    changes: p.forward,
                    selection: Some(p.after),
                },
                Transaction {
                    changes: p.inverse,
                    selection: Some(p.before),
                },
            );
        }
        if std::mem::take(&mut self.save_after_flush) {
            self.saved = Some(self.current);
        }
    }

    /// Marks the current text (including changes still in an open group)
    /// as saved.
    pub fn mark_saved(&mut self) {
        if self.pending.is_some() {
            self.save_after_flush = true;
        } else {
            self.saved = Some(self.current);
        }
    }

    /// Whether the text differs from the last save, judged by history.
    pub fn is_modified(&self) -> bool {
        if self.save_after_flush {
            return false;
        }
        self.pending.as_ref().is_some_and(|p| !p.forward.is_empty())
            || self.saved != Some(self.current)
    }

    /// The transaction to apply to undo the latest change.
    pub fn undo(&mut self) -> Option<Transaction> {
        self.flush();
        if self.current == 0 {
            return None;
        }
        self.current -= 1;
        Some(self.revisions[self.current].inverse.clone())
    }

    /// The transaction to apply to redo the next undone change.
    pub fn redo(&mut self) -> Option<Transaction> {
        self.flush();
        let rev = self.revisions.get(self.current)?;
        self.current += 1;
        Some(rev.forward.clone())
    }

    pub fn can_undo(&self) -> bool {
        self.current > 0 || self.pending.is_some()
    }

    pub fn can_redo(&self) -> bool {
        self.current < self.revisions.len()
    }
}

#[cfg(test)]
mod saved_tests {
    use super::*;
    use crate::{ChangeSet, Rope, Selection};

    fn change(h: &mut History, text: &mut Rope, at: usize) {
        let cs = ChangeSet::from_changes(text.len_chars(), [(at, at, Some("x".to_string()))]);
        let inv = cs.invert(text);
        cs.apply(text);
        h.record(cs, inv, Selection::point(0), Selection::point(0));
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
        // a new edit after undoing past the save loses the saved revision
        change(&mut h, &mut t, 0);
        h.undo();
        h.redo();
        assert!(h.is_modified());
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
        assert!(!h.can_redo(), "new commit after undo truncates redo");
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
            h.record(fwd, inv, before, Selection::point(i + 1));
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
}
