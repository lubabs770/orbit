//! Git through the `git` command: change markers, hunk jumps and resets,
//! blame. Every git run happens on a thread; results come back through a
//! channel and wake the loop, like language servers.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use orbit_core::diagnostics::{HunkKind, Popup};
use orbit_core::editor::BufferId;
use orbit_core::{Rope, Transaction};
use orbit_lua::Runtime;

pub const COMMANDS: &[(&str, &str)] = &[
    ("git.next_hunk", "next git change"),
    ("git.prev_hunk", "previous git change"),
    (
        "git.reset_hunk",
        "put back the index's text for this change",
    ),
    ("git.blame_line", "who changed this line (git blame)"),
    ("git.blame", "git blame of this file, in a buffer"),
    ("git.refresh", "re-read git changes for every buffer"),
];

type Hunks = Vec<(usize, usize, HunkKind, String)>;

enum Reply {
    Hunks(BufferId, u64, Hunks),
    Blame(BufferId, u64, Vec<String>),
    Popup(Vec<String>),
    View(String, String),
    Error(String),
}

pub struct Git {
    tx: Sender<Reply>,
    rx: Receiver<Reply>,
    wake: Arc<dyn Fn() + Send + Sync>,
    woken: Arc<AtomicBool>,
    available: bool,
    /// Buffers seen, with whether they were modified at the last look: a
    /// buffer going from modified to saved is refreshed.
    seen: HashMap<BufferId, bool>,
}

impl Default for Git {
    fn default() -> Self {
        let (tx, rx) = channel();
        Git {
            tx,
            rx,
            wake: Arc::new(|| {}),
            woken: Arc::new(AtomicBool::new(false)),
            available: crate::lsp::which("git").is_some(),
            seen: HashMap::new(),
        }
    }
}

impl Git {
    pub fn set_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        let woken = self.woken.clone();
        self.wake = Arc::new(move || {
            if !woken.swap(true, Ordering::AcqRel) {
                wake();
            }
        });
    }

    /// Runs `f` on a thread; its reply wakes the loop.
    fn spawn(&self, f: impl FnOnce() -> Option<Reply> + Send + 'static) {
        if !self.available {
            return;
        }
        let (tx, wake) = (self.tx.clone(), self.wake.clone());
        std::thread::spawn(move || {
            if let Some(r) = f() {
                let _ = tx.send(r);
                wake();
            }
        });
    }

    /// Refreshes buffers just opened or just saved.
    pub fn sync(&mut self, rt: &Runtime) {
        let ed = rt.editor.borrow();
        self.seen.retain(|id, _| ed.buffers.contains_key(id));
        let mut todo = Vec::new();
        for b in ed.buffers.values() {
            let Some(path) = b.path.as_ref() else {
                continue;
            };
            let was = self.seen.insert(b.id, b.modified);
            if (was.is_none() || (was == Some(true) && !b.modified)) && path.is_file() {
                todo.push((b.id, path.clone(), b.version, b.text.clone()));
            }
        }
        let blame = ed.options.git_blame_inline;
        drop(ed);
        for (id, path, version, text) in todo {
            self.refresh(id, path, version, text, blame);
        }
    }

    /// Re-reads the buffers on screen (on focus, or `git.refresh`).
    pub fn refresh_all(&mut self, rt: &Runtime) {
        let ed = rt.editor.borrow();
        let shown: std::collections::HashSet<BufferId> =
            ed.views.values().map(|v| v.buffer).collect();
        self.seen.retain(|id, _| !shown.contains(id));
    }

    fn refresh(&self, id: BufferId, path: PathBuf, version: u64, text: Rope, blame: bool) {
        let p = path.clone();
        self.spawn(move || {
            let out = run_git(
                &p,
                &[
                    "diff",
                    "--no-color",
                    "--no-ext-diff",
                    "--no-textconv",
                    "-U0",
                    "--",
                ],
                None,
            )
            .ok()?;
            Some(Reply::Hunks(id, version, parse_diff(&out)))
        });
        if blame {
            self.spawn(move || {
                let out = run_git(
                    &path,
                    &[
                        "blame",
                        "--no-textconv",
                        "--porcelain",
                        "--contents",
                        "-",
                        "--",
                    ],
                    Some(&text.to_string()),
                )
                .ok()?;
                Some(Reply::Blame(
                    id,
                    version,
                    parse_blame(&out).into_iter().map(|b| b.short()).collect(),
                ))
            });
        }
    }

    /// Applies what came back; true if anything changed on screen.
    pub fn poll(&mut self, rt: &Runtime) -> bool {
        self.woken.store(false, Ordering::Release);
        let mut any = false;
        while let Ok(r) = self.rx.try_recv() {
            any = true;
            let mut ed = rt.editor.borrow_mut();
            match r {
                Reply::Hunks(id, version, hunks) => {
                    if let Some(b) = ed.buffers.get_mut(&id).filter(|b| b.version == version) {
                        b.set_hunks(hunks);
                    }
                }
                Reply::Blame(id, version, lines) => {
                    if let Some(b) = ed.buffers.get_mut(&id).filter(|b| b.version == version) {
                        b.blame = lines;
                        b.blame_version = version;
                    }
                }
                Reply::Popup(lines) => {
                    ed.popup = Some(Popup {
                        title: "blame".into(),
                        lines,
                        selected: None,
                        above: false,
                        kind: "hover".into(),
                    })
                }
                Reply::View(name, text) => {
                    let b = ed.new_buffer(Rope::from_str(&text), None);
                    let buf = ed.buffers.get_mut(&b).expect("just made");
                    buf.title = Some(name);
                    buf.kind = Some("output".into());
                    ed.show_buffer(b);
                }
                Reply::Error(e) => ed.error(e),
            }
        }
        any
    }
}

/// Runs git in the file's folder, with `file` (its name) appended.
fn run_git(file: &Path, args: &[&str], stdin: Option<&str>) -> Result<String, String> {
    let dir = file
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = file.file_name().ok_or("no file name")?;
    let mut cmd = Command::new("git");
    cmd.current_dir(dir)
        .args(args)
        .arg(name)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("git: {e}"))?;
    if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
        let text = text.to_string();
        std::thread::spawn(move || {
            let _ = pipe.write_all(text.as_bytes());
        });
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("git: {}", err.lines().next().unwrap_or("failed")));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `git diff -U0` output → (first line 0-based, count, kind, old text).
fn parse_diff(out: &str) -> Hunks {
    let mut hunks: Hunks = Vec::new();
    let mut last_was_old = false;
    for raw in out.split_inclusive('\n') {
        let line = raw.trim_end_matches(['\n', '\r']);
        if let Some(h) = line.strip_prefix("@@ -") {
            let mut parts = h.split(' ');
            let range = |s: Option<&str>| -> (usize, usize) {
                let s = s.unwrap_or("0").trim_start_matches(['-', '+']);
                let mut it = s.split(',');
                let a = it.next().and_then(|x| x.parse().ok()).unwrap_or(0);
                let n = it.next().map_or(1, |x| x.parse().unwrap_or(1));
                (a, n)
            };
            let (_, old_n) = range(parts.next());
            let (new_a, new_n) = range(parts.next());
            let (first, kind) = match (old_n, new_n) {
                (0, _) => (new_a.saturating_sub(1), HunkKind::Added),
                // removed after line new_a: mark the line that follows
                (_, 0) => (new_a, HunkKind::Removed),
                _ => (new_a.saturating_sub(1), HunkKind::Changed),
            };
            hunks.push((first, new_n, kind, String::new()));
        } else if let (Some(old), Some(h)) = (raw.strip_prefix('-'), hunks.last_mut()) {
            // (the "--- a/file" header comes before the first hunk); each
            // line keeps its own ending, \r\n included
            h.3.push_str(old);
        } else if line.starts_with('\\') && last_was_old {
            // "\ No newline at end of file", about the removed line above
            if let Some(h) = hunks.last_mut() {
                if h.3.ends_with('\n') {
                    h.3.pop();
                }
            }
        }
        last_was_old = raw.starts_with('-') && !hunks.is_empty();
    }
    hunks
}

#[derive(Debug, Clone, Default)]
struct BlameLine {
    commit: String,
    author: String,
    time: i64,
    summary: String,
}

impl BlameLine {
    fn uncommitted(&self) -> bool {
        self.commit.bytes().all(|b| b == b'0')
    }
    fn short(&self) -> String {
        if self.uncommitted() {
            return "not committed yet".into();
        }
        format!("{}, {} · {}", self.author, date(self.time), self.summary)
    }
}

/// `git blame --porcelain` → one entry per line of the file.
fn parse_blame(out: &str) -> Vec<BlameLine> {
    let mut known: HashMap<String, BlameLine> = HashMap::new();
    let mut lines = Vec::new();
    let mut cur = BlameLine::default();
    for l in out.lines() {
        if l.starts_with('\t') {
            known
                .entry(cur.commit.clone())
                .or_insert_with(|| cur.clone());
            lines.push(known[&cur.commit].clone());
        } else if let Some(a) = l.strip_prefix("author ") {
            cur.author = a.to_string();
        } else if let Some(t) = l.strip_prefix("author-time ") {
            cur.time = t.parse().unwrap_or(0);
        } else if let Some(s) = l.strip_prefix("summary ") {
            cur.summary = s.to_string();
        } else if l.len() >= 40 && l.as_bytes()[..40].iter().all(u8::is_ascii_hexdigit) {
            let sha = l[..40].to_string();
            cur = known.get(&sha).cloned().unwrap_or(BlameLine {
                commit: sha,
                ..Default::default()
            });
        }
    }
    lines
}

/// Unix seconds → YYYY-MM-DD (UTC).
fn date(secs: i64) -> String {
    // days to civil date (Howard Hinnant's algorithm)
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// The commands in COMMANDS.
pub fn run(rt: &Runtime, git: &RefCell<Git>, name: &str) -> Option<Result<(), String>> {
    Some(match name {
        "git.next_hunk" => jump(rt, true),
        "git.prev_hunk" => jump(rt, false),
        "git.reset_hunk" => reset(rt),
        "git.refresh" => {
            git.borrow_mut().refresh_all(rt);
            Ok(())
        }
        "git.blame_line" => {
            let Some((path, text, line)) = current(rt) else {
                return Some(Err("not a file".into()));
            };
            let l = format!("{},{}", line + 1, line + 1);
            git.borrow().spawn(move || {
                let args = [
                    "blame",
                    "--no-textconv",
                    "--porcelain",
                    "-L",
                    &l,
                    "--contents",
                    "-",
                    "--",
                ];
                Some(match run_git(&path, &args, Some(&text)) {
                    Ok(out) => Reply::Popup(match parse_blame(&out).first() {
                        Some(b) if b.uncommitted() => vec!["not committed yet".into()],
                        Some(b) => vec![
                            format!("{} {}", &b.commit[..8], b.author),
                            date(b.time),
                            b.summary.clone(),
                        ],
                        None => vec!["no blame".into()],
                    }),
                    Err(e) => Reply::Error(e),
                })
            });
            Ok(())
        }
        "git.blame" => {
            let Some((path, text, _)) = current(rt) else {
                return Some(Err("not a file".into()));
            };
            git.borrow().spawn(move || {
                let args = [
                    "blame",
                    "--no-textconv",
                    "--date=short",
                    "--contents",
                    "-",
                    "--",
                ];
                Some(match run_git(&path, &args, Some(&text)) {
                    Ok(out) => {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        Reply::View(format!("*blame {name}*"), out)
                    }
                    Err(e) => Reply::Error(e),
                })
            });
            Ok(())
        }
        _ => return None,
    })
}

/// The current buffer's path, text and cursor line.
fn current(rt: &Runtime) -> Option<(PathBuf, String, usize)> {
    let ed = rt.editor.borrow();
    let b = ed.buffer();
    let path = b.path.clone().filter(|p| p.is_file())?;
    let t = b.text.slice(..);
    let line = t.char_to_line(ed.selection().primary().cursor(t));
    Some((path, b.text.to_string(), line))
}

fn jump(rt: &Runtime, forward: bool) -> Result<(), String> {
    let mut ed = rt.editor.borrow_mut();
    let t = ed.text().slice(..);
    let line = t.char_to_line(ed.selection().primary().cursor(t));
    let hunks = ed.buffer().hunk_lines();
    let target = if forward {
        hunks.iter().map(|h| h.0).find(|f| *f > line)
    } else {
        hunks.iter().map(|h| h.0).rev().find(|f| *f < line)
    };
    let Some(l) = target else {
        return Err(if hunks.is_empty() {
            "no git changes"
        } else {
            "no more changes"
        }
        .into());
    };
    let c = ed.text().line_to_char(l);
    ed.set_selection(orbit_core::selection::Selection::point(c));
    Ok(())
}

fn reset(rt: &Runtime) -> Result<(), String> {
    let mut ed = rt.editor.borrow_mut();
    let t = ed.text().slice(..);
    let line = t.char_to_line(ed.selection().primary().cursor(t));
    let b = ed.buffer();
    let Some(h) = b
        .hunk_lines()
        .into_iter()
        .find(|(f, l, _)| *f <= line && line <= *l)
        .map(|(_, _, h)| h.clone())
    else {
        return Err("no git change on this line".into());
    };
    let (a, z) = b.marks.get(h.mark).ok_or("no git change on this line")?;
    // a Removed hunk is an empty range: the old lines go back in front of it
    let doc = ed.text().clone();
    let txn = Transaction::change(&doc, [(a, z, Some(h.old.clone()))]);
    ed.apply(txn);
    let b = ed.buffer_mut();
    b.marks.remove(h.mark);
    b.git_hunks.retain(|x| x.mark != h.mark);
    Ok(())
}

/// `orbit.git.hunks()` and `orbit.git.blame(line)` for Lua.
pub fn lua_api(rt: &Runtime) -> mlua::Result<()> {
    let lua = &rt.lua;
    let t = lua.create_table()?;
    let ed = Rc::downgrade(&rt.editor);
    t.set(
        "hunks",
        lua.create_function(move |lua, ()| {
            let ed = ed
                .upgrade()
                .ok_or_else(|| mlua::Error::runtime("editor gone"))?;
            let ed = ed.borrow();
            let out = lua.create_table()?;
            for (f, l, h) in ed.buffer().hunk_lines() {
                let e = lua.create_table()?;
                e.set("kind", h.kind.name())?;
                e.set("first", f + 1)?;
                e.set("last", l + 1)?;
                e.set("old", h.old.clone())?;
                out.push(e)?;
            }
            Ok(out)
        })?,
    )?;
    let ed = Rc::downgrade(&rt.editor);
    t.set(
        "blame",
        lua.create_function(move |lua, line: Option<usize>| {
            let ed = ed
                .upgrade()
                .ok_or_else(|| mlua::Error::runtime("editor gone"))?;
            let (path, text, cur) = {
                let ed = ed.borrow();
                let b = ed.buffer();
                let t = b.text.slice(..);
                let cur = t.char_to_line(ed.selection().primary().cursor(t)) + 1;
                (b.path.clone(), b.text.to_string(), cur)
            };
            let path = path.ok_or_else(|| mlua::Error::runtime("not a file"))?;
            let n = line.unwrap_or(cur);
            let l = format!("{n},{n}");
            let args = [
                "blame",
                "--no-textconv",
                "--porcelain",
                "-L",
                &l,
                "--contents",
                "-",
                "--",
            ];
            let out = run_git(&path, &args, Some(&text)).map_err(mlua::Error::runtime)?;
            let Some(b) = parse_blame(&out).into_iter().next() else {
                return Ok(mlua::Value::Nil);
            };
            let e = lua.create_table()?;
            e.set("commit", b.commit.clone())?;
            e.set("author", b.author.clone())?;
            e.set("date", date(b.time))?;
            e.set("summary", b.summary.clone())?;
            e.set("committed", !b.uncommitted())?;
            Ok(mlua::Value::Table(e))
        })?,
    )?;
    let orbit: mlua::Table = lua.globals().get("orbit")?;
    orbit.set("git", t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_hunks_parse() {
        let out = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -2 +2 @@\n-old\n+new\n@@ -5,0 +6,2 @@\n+a\n+b\n@@ -9,2 +10,0 @@\n-x\n-y\n";
        let h = parse_diff(out);
        assert_eq!(h[0], (1, 1, HunkKind::Changed, "old\n".into()));
        assert_eq!(h[1], (5, 2, HunkKind::Added, String::new()));
        assert_eq!(h[2], (10, 0, HunkKind::Removed, "x\ny\n".into()));
        // line endings survive: CRLF, and no newline at the end
        let h = parse_diff(
            "@@ -1 +1 @@\n-a\r\n+b\r\n@@ -3 +3 @@\n-c\n\\ No newline at end of file\n+d\n",
        );
        assert_eq!(h[0].3, "a\r\n");
        assert_eq!(h[1].3, "c");
    }

    #[test]
    fn blame_parses_and_dates() {
        let sha = "a".repeat(40);
        let out = format!(
            "{sha} 1 1 2\nauthor Ada\nauthor-time 86400\nsummary first\nfilename x\n\tline1\n{sha} 2 2\n\tline2\n"
        );
        let b = parse_blame(&out);
        assert_eq!(b.len(), 2);
        assert_eq!(b[1].short(), "Ada, 1970-01-02 · first");
        assert_eq!(date(1_766_361_600), "2025-12-22");
    }
}
