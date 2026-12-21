//! Changes to text as an operation list (retain / delete / insert), plus the
//! transaction that pairs a change with the resulting selection.

use crate::selection::{Range, Selection};
use ropey::Rope;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Assoc {
    /// Stay before text inserted at this position.
    Before,
    /// Move after text inserted at this position.
    After,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    Retain(usize),
    Delete(usize),
    Insert(String),
}

/// A change from one document to another, covering the whole document.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChangeSet {
    ops: Vec<Op>,
    len_before: usize,
    len_after: usize,
}

/// One contiguous edit, in the coordinates of the document *after* all
/// earlier edits of the same changeset were applied (what tree-sitter wants).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditSpan {
    pub start: usize,
    pub deleted: String,
    pub inserted_chars: usize,
}

fn char_len(s: &str) -> usize {
    s.chars().count()
}

impl ChangeSet {
    /// An identity change over a document of `len` chars.
    pub fn identity(len: usize) -> Self {
        Self {
            ops: if len > 0 {
                vec![Op::Retain(len)]
            } else {
                Vec::new()
            },
            len_before: len,
            len_after: len,
        }
    }

    /// Builds a changeset from sorted, non-overlapping `(from, to, insert)`
    /// replacements over a document of `doc_len` chars.
    pub fn from_changes(
        doc_len: usize,
        changes: impl IntoIterator<Item = (usize, usize, Option<String>)>,
    ) -> Self {
        let mut cs = Self {
            ops: Vec::new(),
            len_before: doc_len,
            len_after: doc_len,
        };
        let mut pos = 0;
        for (from, to, insert) in changes {
            assert!(
                from >= pos && from <= to && to <= doc_len,
                "changes must be sorted, non-overlapping and in bounds"
            );
            cs.retain(from - pos);
            cs.delete(to - from);
            if let Some(text) = insert {
                cs.insert(text);
            }
            pos = to;
        }
        cs.retain(doc_len - pos);
        cs
    }

    fn retain(&mut self, n: usize) {
        if n == 0 {
            return;
        }
        if let Some(Op::Retain(m)) = self.ops.last_mut() {
            *m += n;
        } else {
            self.ops.push(Op::Retain(n));
        }
    }

    fn delete(&mut self, n: usize) {
        if n == 0 {
            return;
        }
        self.len_after -= n;
        if let Some(Op::Delete(m)) = self.ops.last_mut() {
            *m += n;
        } else {
            self.ops.push(Op::Delete(n));
        }
    }

    fn insert(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        self.len_after += char_len(&text);
        // Canonical order: an insert always comes before an adjacent delete.
        let n = self.ops.len();
        match self.ops.last_mut() {
            Some(Op::Insert(s)) => s.push_str(&text),
            Some(Op::Delete(_)) => {
                if n >= 2 {
                    if let Op::Insert(s) = &mut self.ops[n - 2] {
                        s.push_str(&text);
                        return;
                    }
                }
                self.ops.insert(n - 1, Op::Insert(text));
            }
            _ => self.ops.push(Op::Insert(text)),
        }
    }

    pub fn ops(&self) -> &[Op] {
        &self.ops
    }

    pub fn len_before(&self) -> usize {
        self.len_before
    }

    pub fn len_after(&self) -> usize {
        self.len_after
    }

    pub fn is_empty(&self) -> bool {
        self.ops.iter().all(|op| matches!(op, Op::Retain(_)))
    }

    pub fn apply(&self, rope: &mut Rope) {
        debug_assert_eq!(
            rope.len_chars(),
            self.len_before,
            "changeset/doc length mismatch"
        );
        let mut pos = 0;
        for op in &self.ops {
            match op {
                Op::Retain(n) => pos += n,
                Op::Delete(n) => rope.remove(pos..pos + n),
                Op::Insert(s) => {
                    rope.insert(pos, s);
                    pos += char_len(s);
                }
            }
        }
    }

    /// Maps a position in the old document to the new one.
    pub fn map_pos(&self, pos: usize, assoc: Assoc) -> usize {
        let (mut old, mut new) = (0usize, 0usize);
        // Length of an insert directly before the current op (a replacement).
        let mut just_inserted = 0usize;
        for op in &self.ops {
            match op {
                Op::Retain(n) => {
                    if pos < old + n {
                        return new + (pos - old);
                    }
                    old += n;
                    new += n;
                    just_inserted = 0;
                }
                Op::Delete(n) => {
                    if pos < old + n {
                        // Inside a deletion (or a replaced region): `assoc`
                        // picks the start or end of any replacement text.
                        return match assoc {
                            Assoc::Before => new - just_inserted,
                            Assoc::After => new,
                        };
                    }
                    old += n;
                    just_inserted = 0;
                }
                Op::Insert(s) => {
                    if pos == old && assoc == Assoc::Before {
                        return new;
                    }
                    let len = char_len(s);
                    new += len;
                    just_inserted = len;
                }
            }
        }
        new
    }

    /// The change that undoes `self`, given the document it applies to.
    pub fn invert(&self, original: &Rope) -> ChangeSet {
        let mut inv = Self {
            ops: Vec::new(),
            len_before: self.len_after,
            len_after: self.len_after,
        };
        let mut pos = 0;
        for op in &self.ops {
            match op {
                Op::Retain(n) => {
                    inv.retain(*n);
                    pos += n;
                }
                Op::Delete(n) => {
                    inv.insert(original.slice(pos..pos + n).to_string());
                    pos += n;
                }
                Op::Insert(s) => inv.delete(char_len(s)),
            }
        }
        inv
    }

    /// `self` followed by `other` as one changeset.
    pub fn compose(self, other: ChangeSet) -> ChangeSet {
        assert_eq!(self.len_after, other.len_before, "compose length mismatch");
        let mut out = Self {
            ops: Vec::new(),
            len_before: self.len_before,
            len_after: self.len_before,
        };
        let mut a_iter = self.ops.into_iter();
        let mut b_iter = other.ops.into_iter();
        let mut a = a_iter.next();
        let mut b = b_iter.next();
        loop {
            match (a.take(), b.take()) {
                (None, None) => break,
                (Some(Op::Delete(n)), bb) => {
                    out.delete(n);
                    a = a_iter.next();
                    b = bb;
                }
                (aa, Some(Op::Insert(s))) => {
                    out.insert(s);
                    a = aa;
                    b = b_iter.next();
                }
                (Some(Op::Retain(n)), Some(Op::Retain(m))) => {
                    let l = n.min(m);
                    out.retain(l);
                    a = if n > l {
                        Some(Op::Retain(n - l))
                    } else {
                        a_iter.next()
                    };
                    b = if m > l {
                        Some(Op::Retain(m - l))
                    } else {
                        b_iter.next()
                    };
                }
                (Some(Op::Retain(n)), Some(Op::Delete(m))) => {
                    let l = n.min(m);
                    out.delete(l);
                    a = if n > l {
                        Some(Op::Retain(n - l))
                    } else {
                        a_iter.next()
                    };
                    b = if m > l {
                        Some(Op::Delete(m - l))
                    } else {
                        b_iter.next()
                    };
                }
                (Some(Op::Insert(s)), Some(Op::Retain(m))) => {
                    let n = char_len(&s);
                    let l = n.min(m);
                    let (head, tail) = split_chars(&s, l);
                    out.insert(head);
                    a = if n > l {
                        Some(Op::Insert(tail))
                    } else {
                        a_iter.next()
                    };
                    b = if m > l {
                        Some(Op::Retain(m - l))
                    } else {
                        b_iter.next()
                    };
                }
                (Some(Op::Insert(s)), Some(Op::Delete(m))) => {
                    let n = char_len(&s);
                    let l = n.min(m);
                    let (_, tail) = split_chars(&s, l);
                    a = if n > l {
                        Some(Op::Insert(tail))
                    } else {
                        a_iter.next()
                    };
                    b = if m > l {
                        Some(Op::Delete(m - l))
                    } else {
                        b_iter.next()
                    };
                }
                (None, Some(op)) | (Some(op), None) => {
                    unreachable!("compose: unmatched op {op:?} (length invariant broken)")
                }
            }
        }
        out
    }

    /// Contiguous edits for incremental parsing, see [`EditSpan`].
    pub fn edits(&self, original: &Rope) -> Vec<EditSpan> {
        let mut out: Vec<EditSpan> = Vec::new();
        let (mut old, mut new) = (0usize, 0usize);
        let mut open = false;
        for op in &self.ops {
            match op {
                Op::Retain(n) => {
                    old += n;
                    new += n;
                    open = false;
                }
                Op::Delete(n) => {
                    let text = original.slice(old..old + n).to_string();
                    if open {
                        out.last_mut().unwrap().deleted.push_str(&text);
                    } else {
                        out.push(EditSpan {
                            start: new,
                            deleted: text,
                            inserted_chars: 0,
                        });
                        open = true;
                    }
                    old += n;
                }
                Op::Insert(s) => {
                    let len = char_len(s);
                    if open {
                        out.last_mut().unwrap().inserted_chars += len;
                    } else {
                        out.push(EditSpan {
                            start: new,
                            deleted: String::new(),
                            inserted_chars: len,
                        });
                        open = true;
                    }
                    new += len;
                }
            }
        }
        out
    }
}

fn split_chars(s: &str, n: usize) -> (String, String) {
    let idx = s.char_indices().nth(n).map(|(i, _)| i).unwrap_or(s.len());
    (s[..idx].to_string(), s[idx..].to_string())
}

impl Range {
    /// Maps through a change. Text inserted at a range's edges stays outside
    /// it; an empty range (cursor) moves after inserted text.
    pub fn map(&self, cs: &ChangeSet) -> Range {
        if self.is_empty() {
            let p = cs.map_pos(self.head, Assoc::After);
            return Range::point(p);
        }
        let from = cs.map_pos(self.from(), Assoc::After);
        let to = cs.map_pos(self.to(), Assoc::Before).max(from);
        if self.is_backward() {
            Range::new(to, from)
        } else {
            Range::new(from, to)
        }
    }
}

impl Selection {
    pub fn map(&self, cs: &ChangeSet) -> Selection {
        self.transform(|r| r.map(cs))
    }
}

/// A change plus, optionally, the selection to use afterwards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transaction {
    pub changes: ChangeSet,
    pub selection: Option<Selection>,
}

impl Transaction {
    pub fn change(
        doc: &Rope,
        changes: impl IntoIterator<Item = (usize, usize, Option<String>)>,
    ) -> Self {
        Self {
            changes: ChangeSet::from_changes(doc.len_chars(), changes),
            selection: None,
        }
    }

    /// A transaction that changes only the selection.
    pub fn select(doc: &Rope, selection: Selection) -> Self {
        Self {
            changes: ChangeSet::identity(doc.len_chars()),
            selection: Some(selection),
        }
    }

    pub fn with_selection(mut self, selection: Selection) -> Self {
        self.selection = Some(selection);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Change<'a> = (usize, usize, Option<&'a str>);

    fn cs(doc: &str, changes: &[Change]) -> ChangeSet {
        ChangeSet::from_changes(
            doc.chars().count(),
            changes
                .iter()
                .map(|(f, t, s)| (*f, *t, s.map(String::from))),
        )
    }

    fn applied(doc: &str, c: &ChangeSet) -> String {
        let mut r = Rope::from_str(doc);
        c.apply(&mut r);
        r.to_string()
    }

    #[test]
    fn apply_insert_delete() {
        let c = cs("hello world", &[(0, 0, Some(">")), (5, 11, Some("!"))]);
        assert_eq!(applied("hello world", &c), ">hello!");
        assert_eq!(c.len_after(), 7);
    }

    #[test]
    fn map_pos_assoc() {
        let c = cs("abc", &[(1, 1, Some("XY"))]);
        assert_eq!(c.map_pos(1, Assoc::Before), 1);
        assert_eq!(c.map_pos(1, Assoc::After), 3);
        assert_eq!(c.map_pos(2, Assoc::Before), 4);
        // position inside a replaced region
        let c = cs("abcdef", &[(1, 4, Some("Z"))]);
        assert_eq!(c.map_pos(2, Assoc::Before), 1);
        assert_eq!(c.map_pos(2, Assoc::After), 2);
        assert_eq!(c.map_pos(5, Assoc::After), 3);
        assert_eq!(c.map_pos(6, Assoc::After), 4);
    }

    #[test]
    fn invert_roundtrip() {
        let cases: &[(&str, &[Change])] = &[
            ("hello world", &[(0, 0, Some(">")), (5, 11, Some("!"))]),
            ("a\nb\nc\n", &[(0, 2, None), (4, 4, Some("x\ny\n"))]),
            ("👍é漢字", &[(1, 3, Some("ü")), (4, 4, Some("🚀"))]),
        ];
        for (doc, ch) in cases {
            let c = cs(doc, ch);
            let mut r = Rope::from_str(doc);
            let inv = c.invert(&r);
            c.apply(&mut r);
            inv.apply(&mut r);
            assert_eq!(r.to_string(), *doc);
        }
    }

    #[test]
    fn compose_equals_sequential() {
        let doc = "hello world";
        let a = cs(doc, &[(0, 0, Some(">>")), (6, 11, Some("there"))]);
        let mid = applied(doc, &a);
        let b = cs(&mid, &[(1, 4, None), (8, 8, Some(" you"))]);
        let expected = applied(&mid, &b);
        let composed = a.compose(b);
        assert_eq!(applied(doc, &composed), expected);
    }

    #[test]
    fn edits_are_sequential_coordinates() {
        let doc = "abcdef";
        let c = cs(doc, &[(0, 1, Some("XYZ")), (4, 6, None)]);
        let e = c.edits(&Rope::from_str(doc));
        assert_eq!(
            e,
            vec![
                EditSpan {
                    start: 0,
                    deleted: "a".into(),
                    inserted_chars: 3
                },
                EditSpan {
                    start: 6,
                    deleted: "ef".into(),
                    inserted_chars: 0
                },
            ]
        );
    }

    #[test]
    fn range_map_keeps_edge_inserts_outside() {
        let c = cs("abcdef", &[(1, 1, Some("X")), (3, 3, Some("Y"))]);
        assert_eq!(Range::new(1, 3).map(&c), Range::new(2, 4));
        assert_eq!(Range::point(1).map(&c), Range::point(2));
    }
}
