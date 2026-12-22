//! Diagnostics (errors and warnings from language servers and linters)
//! and the popup (completion list, hover text) shown at the cursor.

use crate::editor::{Buffer, Marks};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Info,
    Hint,
}

impl Severity {
    /// LSP's numbering: 1 error .. 4 hint.
    pub fn from_lsp(n: u64) -> Severity {
        match n {
            1 => Severity::Error,
            2 => Severity::Warning,
            3 => Severity::Info,
            _ => Severity::Hint,
        }
    }

    /// From a linter's word ("error", "warning", "note", ...).
    pub fn from_word(w: &str) -> Severity {
        match w.to_ascii_lowercase().as_str() {
            "error" | "fatal" | "e" => Severity::Error,
            "warning" | "warn" | "w" => Severity::Warning,
            "hint" => Severity::Hint,
            _ => Severity::Info,
        }
    }

    /// Theme scope, as in Helix themes.
    pub fn scope(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
            Severity::Hint => "hint",
        }
    }

    pub fn sign(self) -> &'static str {
        match self {
            Severity::Error => "●",
            Severity::Warning => "▲",
            Severity::Info => "■",
            Severity::Hint => "·",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Diagnostic {
    /// Range, a mark so it follows edits until the next report.
    pub mark: u64,
    pub severity: Severity,
    pub message: String,
    /// Who reported it ("rust-analyzer", "shellcheck"); each provider's
    /// report replaces only its own.
    pub provider: String,
}

/// One reported problem, char offsets.
pub struct Report {
    pub from: usize,
    pub to: usize,
    pub severity: Severity,
    pub message: String,
}

impl Buffer {
    /// Replaces `provider`'s diagnostics with `items`.
    pub fn set_diagnostics(&mut self, provider: &str, items: Vec<Report>) {
        let marks: &mut Marks = &mut self.marks;
        self.diagnostics.retain(|d| {
            let keep = d.provider != provider;
            if !keep {
                marks.remove(d.mark);
            }
            keep
        });
        let len = self.text.len_chars();
        for r in items {
            let (from, to) = (r.from.min(len), r.to.min(len));
            self.diagnostics.push(Diagnostic {
                mark: marks.add(from, to.max(from)),
                severity: r.severity,
                message: r.message,
                provider: provider.to_string(),
            });
        }
        self.diagnostics
            .sort_by_key(|d| (marks.get(d.mark), d.severity));
    }

    /// Diagnostics with their current ranges, in buffer order.
    pub fn diagnostic_ranges(&self) -> Vec<(usize, usize, &Diagnostic)> {
        let mut v: Vec<_> = self
            .diagnostics
            .iter()
            .filter_map(|d| self.marks.get(d.mark).map(|(a, b)| (a, b, d)))
            .collect();
        v.sort_by_key(|(a, _, d)| (*a, d.severity));
        v
    }

    /// The worst diagnostic on each line in `lines`: (line, diagnostic).
    pub fn worst_per_line(&self, lines: std::ops::Range<usize>) -> Vec<(usize, &Diagnostic)> {
        let t = self.text.slice(..);
        let mut out: Vec<(usize, &Diagnostic)> = Vec::new();
        for (from, _, d) in self.diagnostic_ranges() {
            let line = t.char_to_line(from.min(t.len_chars()));
            if !lines.contains(&line) {
                continue;
            }
            match out.iter_mut().find(|(l, _)| *l == line) {
                Some(slot) if d.severity < slot.1.severity => slot.1 = d,
                Some(_) => {}
                None => out.push((line, d)),
            }
        }
        out
    }
}

/// A small window at the cursor: the completion list, hover text,
/// signature help. Owned by whoever opened it; drawn by the TUI.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Popup {
    pub title: String,
    pub lines: Vec<String>,
    /// Highlighted line (a list), or `None` (plain text).
    pub selected: Option<usize>,
    /// Draw above the cursor line instead of below (signature help).
    pub above: bool,
    /// What it is ("completion", "hover", "signature"), for the owner.
    pub kind: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::editor;

    #[test]
    fn diagnostics_follow_edits_and_replace_per_provider() {
        let mut ed = editor("let x = 1;\nfoo();\n");
        let id = ed.buffer().id;
        let b = ed.buffers.get_mut(&id).unwrap();
        b.set_diagnostics(
            "lsp",
            vec![Report {
                from: 11,
                to: 14,
                severity: Severity::Error,
                message: "unknown".into(),
            }],
        );
        b.set_diagnostics(
            "lint",
            vec![Report {
                from: 4,
                to: 5,
                severity: Severity::Warning,
                message: "unused".into(),
            }],
        );
        assert_eq!(b.diagnostic_ranges().len(), 2);
        let doc = b.text.clone();
        ed.apply_to_buffer(
            id,
            crate::transaction::Transaction::change(&doc, [(0, 0, Some("// \n".into()))]),
        );
        let b = &ed.buffers[&id];
        let r = b.diagnostic_ranges();
        assert_eq!((r[0].0, r[0].1), (8, 9), "moved with the insert");
        assert_eq!((r[1].0, r[1].1), (15, 18));
        assert_eq!(b.worst_per_line(0..10).len(), 2);
        let b = ed.buffers.get_mut(&id).unwrap();
        b.set_diagnostics("lsp", vec![]);
        assert_eq!(b.diagnostic_ranges().len(), 1, "only lsp's were replaced");
    }
}

/// A git change against the index, anchored to a mark so it follows edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HunkKind {
    Added,
    Changed,
    /// Lines deleted just before the mark's line.
    Removed,
}

impl HunkKind {
    pub fn scope(self) -> &'static str {
        match self {
            HunkKind::Added => "diff.plus",
            HunkKind::Changed => "diff.delta",
            HunkKind::Removed => "diff.minus",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            HunkKind::Added => "added",
            HunkKind::Changed => "changed",
            HunkKind::Removed => "removed",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Hunk {
    pub mark: u64,
    pub kind: HunkKind,
    /// The index's text for these lines (what a reset puts back).
    pub old: String,
}

impl Buffer {
    /// Replaces the git hunks. Each is (first line, line count, kind, old
    /// text), lines 0-based in the current text; Removed has count 0.
    pub fn set_hunks(&mut self, hunks: Vec<(usize, usize, HunkKind, String)>) {
        for h in self.git_hunks.drain(..) {
            self.marks.remove(h.mark);
        }
        let n = self.text.len_lines();
        for (first, count, kind, old) in hunks {
            let first = first.min(n.saturating_sub(1));
            let a = self.text.line_to_char(first);
            let z = self.text.line_to_char((first + count).min(n));
            let mark = self.marks.add(a, z);
            self.git_hunks.push(Hunk { mark, kind, old });
        }
    }

    /// (first line, last line, hunk) for each hunk, in order.
    pub fn hunk_lines(&self) -> Vec<(usize, usize, &Hunk)> {
        // a deletion at the very end shows on the last line
        let max = crate::movement::line_count(self.text.slice(..)).saturating_sub(1);
        let mut v: Vec<_> = self
            .git_hunks
            .iter()
            .filter_map(|h| {
                let (a, z) = self.marks.get(h.mark)?;
                let first = self.text.char_to_line(a.min(self.text.len_chars()));
                let last = if z > a {
                    self.text.char_to_line((z - 1).min(self.text.len_chars()))
                } else {
                    first
                };
                Some((first.min(max), last.min(max), h))
            })
            .collect();
        v.sort_by_key(|(f, _, _)| *f);
        v
    }
}

#[cfg(test)]
mod hunk_tests {
    use super::*;
    use crate::testing::editor;

    #[test]
    fn hunks_follow_edits() {
        let mut ed = editor("#[a|]#\nb\nc\n");
        ed.buffer_mut()
            .set_hunks(vec![(1, 1, HunkKind::Changed, "B\n".into())]);
        assert_eq!(ed.buffer().hunk_lines()[0].0, 1);
        ed.insert_text("x\n");
        let h = ed.buffer().hunk_lines();
        assert_eq!((h[0].0, h[0].1), (2, 2));
    }
}
