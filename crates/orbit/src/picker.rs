//! Fuzzy pickers: files, buffers, themes. Ranking by nucleo, or by the
//! host's `fzf --filter`.

use std::io::Write;
use std::process::{Command, Stdio};

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher};
use orbit_core::editor::PickerBackend;
use orbit_core::BufferId;

#[derive(Debug, Clone, PartialEq)]
pub enum PickerKind {
    Files,
    Buffers(Vec<BufferId>),
    Themes,
    /// Places to jump to: file, LSP position, UTF-8 positions.
    Locations(Vec<(std::path::PathBuf, serde_json::Value, bool)>),
    /// A server's code actions.
    Actions(usize, Vec<serde_json::Value>),
}

pub struct Picker {
    pub kind: PickerKind,
    pub title: String,
    pub items: Vec<String>,
    pub query: String,
    /// Indices into `items`, best first.
    pub matches: Vec<usize>,
    pub selected: usize,
}

struct Item<'a>(usize, &'a str);

impl AsRef<str> for Item<'_> {
    fn as_ref(&self) -> &str {
        self.1
    }
}

impl Picker {
    pub fn new(kind: PickerKind, title: &str, items: Vec<String>) -> Picker {
        let matches = (0..items.len()).collect();
        Picker {
            kind,
            title: title.into(),
            items,
            query: String::new(),
            matches,
            selected: 0,
        }
    }

    pub fn current(&self) -> Option<usize> {
        self.matches.get(self.selected).copied()
    }

    /// Re-ranks for the current query. Returns a message when fzf was asked
    /// for but couldn't be run (nucleo is used instead).
    pub fn refilter(&mut self, backend: &PickerBackend) -> Option<String> {
        self.selected = 0;
        if self.query.is_empty() {
            self.matches = (0..self.items.len()).collect();
            return None;
        }
        if *backend == PickerBackend::Fzf {
            match fzf_filter(&self.items, &self.query) {
                Ok(m) => {
                    self.matches = m;
                    return None;
                }
                Err(e) => {
                    self.matches = self.nucleo();
                    return Some(format!("fzf: {e}; using the built-in matcher"));
                }
            }
        }
        self.matches = self.nucleo();
        None
    }

    fn nucleo(&self) -> Vec<usize> {
        let config = if self.kind == PickerKind::Files {
            Config::DEFAULT.match_paths()
        } else {
            Config::DEFAULT
        };
        let mut matcher = Matcher::new(config);
        let pattern = Pattern::parse(&self.query, CaseMatching::Smart, Normalization::Smart);
        let items = self.items.iter().enumerate().map(|(i, s)| Item(i, s));
        let mut ranked = pattern.match_list(items, &mut matcher);
        // equal scores: shorter first (`main.rs` before `src/main.rs`)
        ranked.sort_by_key(|(it, score)| (std::cmp::Reverse(*score), it.1.len()));
        ranked.into_iter().map(|(it, _)| it.0).collect()
    }

    pub fn move_selection(&mut self, delta: isize) {
        if self.matches.is_empty() {
            return;
        }
        let n = self.matches.len() as isize;
        self.selected = (self.selected as isize + delta).rem_euclid(n) as usize;
    }
}

fn fzf_filter(items: &[String], query: &str) -> Result<Vec<usize>, String> {
    let mut child = Command::new(std::env::var("ORBIT_FZF").unwrap_or_else(|_| "fzf".into()))
        .arg("--filter")
        .arg(query)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "not installed".to_string()
            } else {
                e.to_string()
            }
        })?;
    let input = items.join("\n");
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    // write on a thread so a large list can't deadlock against stdout
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(input.as_bytes());
    });
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let _ = writer.join();
    let index: std::collections::HashMap<&str, usize> = items
        .iter()
        .enumerate()
        .map(|(i, s)| (s.as_str(), i))
        .collect();
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| index.get(l).copied())
        .collect())
}

/// Files under `root`, respecting .gitignore, hidden files skipped.
/// Stops at `cap` files or after `budget`; the bool says it stopped early.
// ponytail: walks on the main thread with a time budget; stream from a
// thread over the wake channel if big trees need full listings.
pub fn list_files(
    root: &std::path::Path,
    cap: usize,
    budget: std::time::Duration,
) -> (Vec<String>, bool) {
    let start = std::time::Instant::now();
    let mut out = Vec::new();
    let mut truncated = false;
    for entry in ignore::WalkBuilder::new(root).build().flatten() {
        if out.len() >= cap || start.elapsed() > budget {
            truncated = true;
            break;
        }
        if entry.file_type().is_some_and(|t| t.is_file()) {
            if let Ok(rel) = entry.path().strip_prefix(root) {
                out.push(rel.to_string_lossy().into_owned());
            }
        }
    }
    out.sort();
    (out, truncated)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items() -> Vec<String> {
        [
            "src/main.rs",
            "README.md",
            "crates/core/src/main_loop.rs",
            "main.rs",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }

    #[test]
    fn picker_nucleo_ranks_exact_first() {
        let mut p = Picker::new(PickerKind::Files, "files", items());
        p.query = "main.rs".into();
        p.refilter(&PickerBackend::Nucleo);
        assert_eq!(p.items[p.current().unwrap()], "main.rs");
        assert!(!p.matches.iter().any(|i| p.items[*i] == "README.md"));
    }

    #[test]
    fn list_files_respects_cap() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let (files, truncated) = list_files(root, 2, std::time::Duration::from_secs(5));
        assert_eq!(files.len(), 2);
        assert!(truncated);
        let (files, truncated) = list_files(root, 10_000, std::time::Duration::from_secs(5));
        assert!(!truncated && files.iter().any(|f| f == "Cargo.toml"));
    }

    #[test]
    fn picker_fzf_missing_falls_back() {
        std::env::set_var("ORBIT_FZF", "/nonexistent/fzf-orbit-test");
        let mut p = Picker::new(PickerKind::Files, "files", items());
        p.query = "readme".into();
        let msg = p.refilter(&PickerBackend::Fzf);
        std::env::remove_var("ORBIT_FZF");
        assert!(msg.unwrap().contains("not installed"));
        assert_eq!(p.items[p.current().unwrap()], "README.md");
    }
}
