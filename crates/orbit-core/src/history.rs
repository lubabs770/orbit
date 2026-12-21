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

#[derive(Debug, Clone, Default)]
pub struct History {
    revisions: Vec<Revision>,
    /// Number of revisions currently applied.
    current: usize,
    /// Open undo-group nesting depth and the changes collected so far.
    depth: usize,
    pending: Option<Pending>,
}

impl History {
    /// Records an applied change. Drops anything that was undone.
    pub fn commit(&mut self, forward: Transaction, inverse: Transaction) {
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
