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
