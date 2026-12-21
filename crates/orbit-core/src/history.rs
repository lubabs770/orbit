//! Linear undo/redo over whole transactions (one command = one step).

use crate::transaction::Transaction;

#[derive(Debug, Clone)]
struct Revision {
    /// Re-applies the change; carries the selection after it.
    forward: Transaction,
    /// Undoes the change; carries the selection before it.
    inverse: Transaction,
}

#[derive(Debug, Clone, Default)]
pub struct History {
    revisions: Vec<Revision>,
    /// Number of revisions currently applied.
    current: usize,
}

impl History {
    /// Records an applied change. Drops anything that was undone.
    pub fn commit(&mut self, forward: Transaction, inverse: Transaction) {
        self.revisions.truncate(self.current);
        self.revisions.push(Revision { forward, inverse });
        self.current = self.revisions.len();
    }

    /// The transaction to apply to undo the latest change.
    pub fn undo(&mut self) -> Option<Transaction> {
        if self.current == 0 {
            return None;
        }
        self.current -= 1;
        Some(self.revisions[self.current].inverse.clone())
    }

    /// The transaction to apply to redo the next undone change.
    pub fn redo(&mut self) -> Option<Transaction> {
        let rev = self.revisions.get(self.current)?;
        self.current += 1;
        Some(rev.forward.clone())
    }

    pub fn can_undo(&self) -> bool {
        self.current > 0
    }

    pub fn can_redo(&self) -> bool {
        self.current < self.revisions.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Rope, Selection};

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
}
