//! The shell merge (M2). Decisions: docs/superpowers/specs/M2-proposal.md
//! (decision log, 2026-12-21; the file kept its proposal name).
//!
//! - `!`: prompt for a command; insert its output before each selection
//!   (Helix-style).
//! - `<A-!>`: run the line (or each selection) as a command. Output goes
//!   where the `shell_output` option says: `inline` below the command
//!   (default; re-running replaces it), `buffer`, `buffer-background` or
//!   `replace`. `shell_stream = false` inserts it once at the end instead
//!   of live.
//! - `|`: prompt; pipe each selection through the command and replace it
//!   with stdout (a failing command changes nothing; stderr is a message).
//! - `<space>!`: run the line, output into a new buffer in a split.
//! - `<C-c>`: cancel this buffer's jobs; `:jobs` lists them.
//! - `:cd`: the buffer's working folder; a line `cd X` run with `<A-!>`
//!   does the same instead of spawning a shell.
//!
//! One process per selection, capped at the CPU count. A run is one undo
//! step when nothing else edited the buffer meanwhile.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use orbit_core::editor::{EditorEvent, PromptKind};
use orbit_core::movement::line_end;
use orbit_core::{BufferId, Editor, Transaction};
use orbit_lua::Runtime;

use crate::app::App;
use crate::jobs::{JobId, JobMsg, Jobs, Spec};

pub const COMMANDS: &[(&str, &str)] = &[
    (
        "shell.run_line",
        "run the line or selection as a shell command (output per shell_output)",
    ),
    (
        "shell.insert",
        "insert a command's output before each selection",
    ),
    (
        "shell.pipe",
        "pipe each selection through a command and replace it",
    ),
    (
        "shell.to_buffer",
        "run the line or selection, output into a new buffer",
    ),
    ("shell.cancel", "cancel this buffer's shell jobs"),
    ("shell.jobs", "list running shell jobs"),
    ("shell.cd", "show or set this buffer's working folder"),
    (
        "shell.run_command",
        "run COMMAND [TEMPFILE] [N TOTAL] into this buffer's *run* buffer",
    ),
    ("ai.edit", "rewrite each selection by an instruction (AI)"),
    ("ai.ask", "ask the AI about the selection or file; answer in *ai*"),
    ("ai.log", "show every AI request sent, with tokens"),
    ("ai.ghost", "ask the AI once for a suggestion at the cursor (Tab takes it)"),
    (
        "shell.stop_into",
        "stop streams going into lines FIRST..LAST of this buffer",
    ),
    (
        "shell.stream_into",
        "stream COMMAND's output in before LINE: shell.stream_into COMMAND LINE [TEMPFILE] [FOLD_OVER]",
    ),
];

/// Most output one job may add; past it the job is stopped.
const MAX_OUTPUT: usize = 8 << 20;
/// Longest one poll may spend applying output, so keys stay responsive
/// while a program floods (`yes`, `seq 1e9`).
const POLL_BUDGET: Duration = Duration::from_millis(10);

enum Target {
    /// Output appended at the end of a mark (live, or once at the end).
    Stream {
        buf: BufferId,
        mark: u64,
        command: String,
        live: bool,
        /// Output held back when not live.
        held: String,
        bytes: usize,
        /// Revisions made by this job's chunks, to squash at the end.
        revs: Vec<usize>,
        run: u64,
        ends_with_newline: bool,
        /// Deleted when the job ends (the runner's temporary file).
        cleanup: Option<PathBuf>,
        /// Fold the output, with the line above it, when it ends longer
        /// than this many lines (runbooks).
        fold_over: Option<usize>,
    },
    /// A linter: output parsed into diagnostics for `buf` at the end.
    Lint {
        buf: BufferId,
        name: String,
        pattern: Option<String>,
        out: String,
    },
    /// Output collected; applied with the rest of its batch at the end.
    Collect { batch: u64, slot: usize },
    /// An AI ghost-text reply for `buf` at `pos`, if it's still at `version`.
    Ghost {
        buf: BufferId,
        pos: usize,
        version: u64,
        format: String,
        out: String,
        /// Asked for with `<A-\\>` (errors shown), not by the idle timer.
        asked: bool,
    },
}

struct Slot {
    mark: u64,
    /// The range had text when the job started (not a bare insert point).
    had_text: bool,
    out: String,
    err: String,
    result: Option<Result<i32, String>>,
    /// Pipe: drop one trailing newline the selection didn't have.
    trim: bool,
}

struct Batch {
    buf: BufferId,
    slots: Vec<Slot>,
    command: String,
    /// AI replies: stdout is a JSON reply in this wire format (M5a).
    ai: Option<String>,
    /// An AI answer for `*ai*` (kept as written), not an edit.
    ask: bool,
}

#[derive(Default)]
pub struct Shell {
    pub jobs: Jobs,
    targets: HashMap<JobId, (BufferId, Target)>,
    batches: HashMap<u64, Batch>,
    next_batch: u64,
    /// Inline outputs: (buffer, command-line mark, output mark, running job).
    outputs: Vec<(BufferId, u64, u64, Option<JobId>)>,
    /// Source buffer -> its `*run*` output buffer.
    run_buffers: HashMap<BufferId, BufferId>,
    /// One run = the jobs one key press started: (jobs left, their revisions),
    /// squashed into one undo step when the last one ends.
    runs: HashMap<u64, (usize, Vec<usize>)>,
    next_run: u64,
    /// Streams that ended while their buffer was in insert mode.
    deferred: Vec<(JobId, Result<i32, String>)>,
    /// The ghost-text request out, if any (a new one replaces it).
    ghost_job: Option<JobId>,
}

impl Drop for Shell {
    /// The runner's temp files go with the editor (Jobs kills the processes).
    fn drop(&mut self) {
        for (_, t) in self.targets.values() {
            if let Target::Stream {
                cleanup: Some(p), ..
            } = t
            {
                let _ = std::fs::remove_file(p);
            }
        }
    }
}

/// The folder a buffer's commands run in: its own `cwd`, else its file's
/// folder, else Orbit's.
pub fn buffer_cwd(ed: &Editor, buf: BufferId) -> PathBuf {
    let b = &ed.buffers[&buf];
    b.cwd
        .clone()
        .or_else(|| {
            b.path
                .as_ref()
                .and_then(|p| p.parent().map(Path::to_path_buf))
        })
        .filter(|p| !p.as_os_str().is_empty())
        .or_else(|| std::env::current_dir().ok())
        .map(|p| orbit_core::save::canonical(&p).unwrap_or(p))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Applies `txn` to `buf`; returns the revision that will hold it: a new
/// one, or (inside the running command's undo group) the one the group
/// becomes when the command ends.
fn apply_rev(ed: &mut Editor, buf: BufferId, txn: Transaction) -> Option<usize> {
    let before = ed.buffers.get(&buf)?.history.revision_count();
    ed.apply_to_buffer(buf, txn);
    let after = ed.buffers.get(&buf)?.history.revision_count();
    (after <= before + 1).then_some(before)
}

/// The folder `arg` names from `base`; with `zoxide`, a name that isn't one
/// is looked up there, and the folder found is added to it.
fn resolve_dir(base: &Path, arg: &str, zoxide: bool) -> Result<PathBuf, String> {
    let found = real_dir(base, arg)
        .or_else(|e| zoxide.then(|| crate::zoxide::query(arg)).flatten().ok_or(e))?;
    if zoxide {
        crate::zoxide::add(&found);
    }
    Ok(found)
}

fn real_dir(base: &Path, arg: &str) -> Result<PathBuf, String> {
    let arg = arg.trim();
    let p = match arg.strip_prefix('~') {
        Some(rest) => std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or("HOME is not set")?
            .join(rest.trim_start_matches(['/', '\\'])),
        None => base.join(arg),
    };
    let p = orbit_core::save::canonical(&p).map_err(|e| format!("{arg}: {e}"))?;
    if !p.is_dir() {
        return Err(format!("{arg}: not a folder"));
    }
    Ok(p)
}

/// `cd X` (or bare `cd`) as a whole command line.
/// A command cut to fit a message.
fn short_command(cmd: &str) -> String {
    let cmd = cmd.trim();
    if cmd.chars().count() <= 40 {
        return cmd.to_string();
    }
    format!("{}…", cmd.chars().take(39).collect::<String>())
}

/// The folder a `cd` line names, read the way a shell would: quotes,
/// backslash escapes and `$VAR` / `${VAR}`. `None` for anything else
/// (pipes, `;`, command substitution): those run in a shell.
fn as_cd(cmd: &str) -> Option<String> {
    let t = cmd.trim();
    if t == "cd" {
        return Some("~".into());
    }
    let arg = t.strip_prefix("cd ")?.trim();
    if arg.contains(['&', ';', '|', '`']) || arg.contains("$(") {
        return None;
    }
    let mut out = String::new();
    let mut chars = arg.chars().peekable();
    let mut quote: Option<char> = None;
    while let Some(c) = chars.next() {
        match (quote, c) {
            (None, '\'' | '"') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, '\\') | (Some('"'), '\\') => out.extend(chars.next()),
            (None, ' ') => return None, // two words: not a plain cd
            (None | Some('"'), '$') => {
                let braced = chars.peek() == Some(&'{');
                if braced {
                    chars.next();
                }
                let mut name = String::new();
                while let Some(&n) = chars.peek() {
                    if n.is_ascii_alphanumeric() || n == '_' {
                        name.push(n);
                        chars.next();
                    } else {
                        break;
                    }
                }
                if braced && chars.next() != Some('}') {
                    return None;
                }
                out.push_str(&std::env::var(&name).unwrap_or_default());
            }
            (_, c) => out.push(c),
        }
    }
    (quote.is_none()).then_some(out)
}

/// Runs a host command from this module; `None` if `name` isn't ours.
pub fn run(
    rt: &Runtime,
    shell: &RefCell<Shell>,
    name: &str,
    args: &orbit_core::Args,
) -> Option<Result<(), String>> {
    let arg = args.join(" ");
    Some(match name {
        "shell.run_line" => {
            let placement = rt.editor.borrow().options.shell_output.clone();
            run_line(rt, shell, &placement)
        }
        "shell.to_buffer" => run_line(rt, shell, "buffer"),
        "shell.insert" | "shell.pipe" if arg.trim().is_empty() => {
            let label = if name == "shell.pipe" {
                "pipe:"
            } else {
                "insert output of:"
            };
            rt.editor.borrow_mut().open_prompt(
                PromptKind::Input {
                    command: name.into(),
                },
                label,
            );
            Ok(())
        }
        "ai.edit" | "ai.ask" if arg.trim().is_empty() => {
            let label = if name == "ai.edit" { "ai:" } else { "ask ai:" };
            rt.editor.borrow_mut().open_prompt(
                PromptKind::Input {
                    command: name.into(),
                },
                label,
            );
            Ok(())
        }
        "ai.log" => {
            let mut ed = rt.editor.borrow_mut();
            let log = ed
                .buffers
                .values()
                .find(|b| b.title.as_deref() == Some("*ai-log*"))
                .map(|b| b.id);
            match log {
                Some(id) => {
                    ed.show_buffer(id);
                    Ok(())
                }
                None => Err("ai: nothing sent yet".into()),
            }
        }
        "ai.ghost" => ai_ghost(rt, shell, true),
        "ai.edit" => ai_start(rt, shell, arg.trim(), false),
        "ai.ask" => ai_start(rt, shell, arg.trim(), true),
        "shell.insert" => collect(rt, shell, &arg, Mode::Insert),
        "shell.pipe" => collect(rt, shell, &arg, Mode::Pipe),
        "shell.cancel" => {
            let buf = rt.editor.borrow().buffer().id;
            let mut sh = shell.borrow_mut();
            // this buffer's jobs, and the runner's for it
            let run_buf = sh.run_buffers.get(&buf).copied();
            let ids: Vec<JobId> = sh
                .targets
                .iter()
                .filter(|(_, (b, t))| {
                    // AI requests are cancelled from any buffer
                    let ai = matches!(t, Target::Collect { batch, .. }
                        if sh.batches.get(batch).is_some_and(|bt| bt.ai.is_some()));
                    *b == buf || Some(*b) == run_buf || ai
                })
                .map(|(id, _)| *id)
                .collect();
            for id in &ids {
                sh.jobs.kill(*id);
            }
            drop(sh);
            rt.editor
                .borrow_mut()
                .info(format!("cancelled {} job(s)", ids.len()));
            Ok(())
        }
        "shell.jobs" => {
            let list = shell.borrow().jobs.list();
            let text = if list.is_empty() {
                "no jobs running".to_string()
            } else {
                list.iter()
                    .map(|(id, c)| format!("[{id}] {c}"))
                    .collect::<Vec<_>>()
                    .join("  ")
            };
            rt.editor.borrow_mut().info(text);
            Ok(())
        }
        "shell.cd" => {
            let mut ed = rt.editor.borrow_mut();
            let buf = ed.buffer().id;
            let base = buffer_cwd(&ed, buf);
            if arg.trim().is_empty() {
                ed.info(base.display().to_string());
                return Some(Ok(()));
            }
            let z = ed.options.zoxide;
            resolve_dir(&base, &arg, z).map(|d| {
                ed.info(format!("cwd: {}", d.display()));
                ed.buffer_mut().cwd = Some(d);
            })
        }
        "shell.run_command" => run_command(rt, shell, args),
        "shell.stream_into" => stream_into(rt, shell, args),
        "shell.stop_into" => stop_into(rt, shell, args),
        _ => return None,
    })
}

/// `<A-!>` / `<space>!`: each selection (or its line, for a cursor) is a
/// command; `placement` is one of `SHELL_OUTPUTS`.
fn run_line(rt: &Runtime, shell: &RefCell<Shell>, placement: &str) -> Result<(), String> {
    let mut ed = rt.editor.borrow_mut();
    let src = ed.buffer().id;
    let live = ed.options.shell_stream;
    let text = ed.text().clone();
    let t = text.slice(..);
    // (command, its char range, last line of it)
    let mut cmds: Vec<(String, (usize, usize), usize)> = Vec::new();
    for r in ed.selection().iter() {
        let (from, to) = (r.from(), r.to());
        let bare = to - from <= 1;
        let (range, last_line) = if bare {
            let l = t.char_to_line(from);
            ((t.line_to_char(l), line_end(t, l)), l)
        } else {
            ((from, to), t.char_to_line(to.saturating_sub(1).max(from)))
        };
        let cmd = t.slice(range.0..range.1).to_string();
        // two bare cursors on one line mean that line once; real
        // selections each run, even side by side on one line
        let same_line_again = bare && cmds.iter().any(|c| c.2 == last_line);
        if !cmd.trim().is_empty() && !same_line_again {
            cmds.push((cmd, range, last_line));
        }
    }
    if cmds.is_empty() {
        return Err("nothing to run".into());
    }
    let cwd = buffer_cwd(&ed, src);
    // `cd X` changes the buffer's folder instead of running a shell
    if let [(c, _, _)] = cmds.as_slice() {
        if let Some(dir) = as_cd(c) {
            let d = resolve_dir(&cwd, &dir, ed.options.zoxide)?;
            ed.info(format!("cwd: {}", d.display()));
            ed.buffer_mut().cwd = Some(d);
            return Ok(());
        }
    }
    match placement {
        "buffer" | "buffer-background" => {
            let back = ed.focus;
            ed.split_for_output()?;
            let mut starts = Vec::new();
            for (cmd, _, _) in cmds {
                let out = ed.new_buffer(orbit_core::Rope::new(), None);
                let b = ed.buffers.get_mut(&out).unwrap();
                b.cwd = Some(cwd.clone());
                b.kind = Some("output".into());
                ed.show_buffer(out);
                let mark = ed.buffers.get_mut(&out).unwrap().marks.add(0, 0);
                starts.push((out, mark, cmd));
            }
            if placement == "buffer-background" {
                ed.focus = back;
            }
            drop(ed);
            for (out, mark, cmd) in starts {
                start_stream(shell, out, mark, cmd, cwd.clone(), live, None);
            }
            Ok(())
        }
        "replace" => {
            let mut slots = Vec::new();
            let mut cmd_list = Vec::new();
            for (cmd, (s, e), _) in cmds {
                slots.push(Slot {
                    had_text: e > s,
                    mark: ed.buffer_mut().marks.add(s, e),
                    out: String::new(),
                    err: String::new(),
                    result: None,
                    trim: true,
                });
                cmd_list.push(cmd);
            }
            drop(ed);
            let label = cmd_list.first().cloned().unwrap_or_default();
            let specs = cmd_list
                .into_iter()
                .map(|c| Spec {
                    command: c,
                    cwd: Some(cwd.clone()),
                    stdin: None,
                })
                .collect();
            start_batch(shell, src, slots, specs, label, None);
            Ok(())
        }
        _ => {
            let mut starts = Vec::new();
            // bottom first, so earlier lines' offsets stay valid while editing
            cmds.sort_by_key(|c| std::cmp::Reverse(c.2));
            for (cmd, _, line) in cmds {
                let line_start = ed.text().line_to_char(line);
                let mut sh = shell.borrow_mut();
                // revisions made here join the run's one undo step
                let mut prep = Vec::new();
                // the same command line run again (matched by line, so
                // editing the line's start still counts as the same one)
                let doc = ed.text().clone();
                let marks = &ed.buffers[&src].marks;
                // forget outputs whose command line was deleted
                sh.outputs.retain(|(b, cm, _, job)| {
                    *b != src || job.is_some() || marks.get(*cm).is_some_and(|m| m.1 > m.0)
                });
                let le = line_end(doc.slice(..), line);
                let previous = sh.outputs.iter().position(|(b, cm, om, _)| {
                    *b == src
                        && marks.get(*cm).is_some_and(|m| {
                            m.1 > m.0 && doc.char_to_line(m.0.min(doc.len_chars())) == line
                        })
                        && marks.get(*om).is_some_and(|m| m.0 > le)
                });
                let out_mark = match previous {
                    Some(i) => {
                        let (_, _, om, job) = sh.outputs[i];
                        if let Some(j) = job {
                            drop_target(&mut sh, j);
                        }
                        if let Some((s, e)) = ed.buffers[&src].marks.get(om) {
                            if e > s {
                                let txn = Transaction::change(&doc, [(s, e, None)]);
                                prep.extend(apply_rev(&mut ed, src, txn));
                            }
                            ed.buffer_mut().marks.set(om, s, s);
                        }
                        om
                    }
                    None => {
                        let next = line + 1;
                        let at = if next < doc.len_lines()
                            && doc.line_to_char(next) > line_end(doc.slice(..), line)
                        {
                            doc.line_to_char(next)
                        } else {
                            // the command is on the last line: give the output a line
                            let end = doc.len_chars();
                            let txn = Transaction::change(&doc, [(end, end, Some("\n".into()))]);
                            prep.extend(apply_rev(&mut ed, src, txn));
                            end + 1
                        };
                        let le = line_end(ed.text().slice(..), line);
                        let cm = ed.buffer_mut().marks.add(line_start, le);
                        let om = ed.buffer_mut().marks.add(at, at);
                        sh.outputs.push((src, cm, om, None));
                        om
                    }
                };
                prep.dedup();
                starts.push((out_mark, cmd, prep));
            }
            drop(ed);
            let run = new_run(&mut shell.borrow_mut(), starts.len());
            for (mark, cmd, prep) in starts {
                if let Some(r) = shell.borrow_mut().runs.get_mut(&run) {
                    // the old output's removal joins the run's undo step
                    r.1.extend(prep);
                }
                let id = start_stream(shell, src, mark, cmd, cwd.clone(), live, Some(run));
                let mut sh = shell.borrow_mut();
                if let Some(o) = sh.outputs.iter_mut().find(|o| o.0 == src && o.2 == mark) {
                    o.3 = Some(id);
                }
            }
            Ok(())
        }
    }
}

/// One job of `run` is over; its revisions join the run's. Returns all of
/// them once the run's last job is over.
fn leave_run(sh: &mut Shell, run: u64, revs: Vec<usize>) -> Option<Vec<usize>> {
    let (left, all) = sh.runs.get_mut(&run)?;
    *left -= 1;
    all.extend(revs);
    if *left > 0 {
        return None;
    }
    sh.runs.remove(&run).map(|(_, all)| all)
}

/// Forgets a job (re-run, new runner run) without waiting for its end.
fn drop_target(sh: &mut Shell, id: JobId) {
    sh.jobs.kill(id);
    if let Some((_, Target::Stream { run, cleanup, .. })) = sh.targets.remove(&id) {
        if let Some(p) = cleanup {
            let _ = std::fs::remove_file(p);
        }
        leave_run(sh, run, Vec::new());
    }
}

/// Runs a linter for `buf`; its findings replace its earlier diagnostics.
pub fn start_lint(
    shell: &RefCell<Shell>,
    buf: BufferId,
    command: String,
    cwd: PathBuf,
    name: String,
    pattern: Option<String>,
) {
    let mut sh = shell.borrow_mut();
    let id = sh.jobs.spawn(Spec {
        command,
        cwd: Some(cwd),
        stdin: None,
    });
    sh.targets.insert(
        id,
        (
            buf,
            Target::Lint {
                buf,
                name,
                pattern,
                out: String::new(),
            },
        ),
    );
}

fn new_run(sh: &mut Shell, jobs: usize) -> u64 {
    sh.next_run += 1;
    sh.runs.insert(sh.next_run, (jobs, Vec::new()));
    sh.next_run
}

fn start_stream(
    shell: &RefCell<Shell>,
    buf: BufferId,
    mark: u64,
    command: String,
    cwd: PathBuf,
    live: bool,
    run: Option<u64>,
) -> JobId {
    let mut sh = shell.borrow_mut();
    let run = run.unwrap_or_else(|| new_run(&mut sh, 1));
    let id = sh.jobs.spawn(Spec {
        command: command.clone(),
        cwd: Some(cwd),
        stdin: None,
    });
    let target = Target::Stream {
        buf,
        mark,
        command,
        live,
        held: String::new(),
        bytes: 0,
        revs: Vec::new(),
        run,
        ends_with_newline: true,
        cleanup: None,
        fold_over: None,
    };
    sh.targets.insert(id, (buf, target));
    id
}

fn start_batch(
    shell: &RefCell<Shell>,
    buf: BufferId,
    slots: Vec<Slot>,
    specs: Vec<Spec>,
    command: String,
    ai: Option<String>,
) {
    let mut sh = shell.borrow_mut();
    sh.next_batch += 1;
    let batch = sh.next_batch;
    sh.batches.insert(
        batch,
        Batch {
            buf,
            slots,
            ask: ai.as_deref().is_some_and(|_| command.starts_with("ai ask")),
            command,
            ai,
        },
    );
    for (slot, spec) in specs.into_iter().enumerate() {
        let id = sh.jobs.spawn(spec);
        sh.targets
            .insert(id, (buf, Target::Collect { batch, slot }));
    }
}

enum Mode {
    Insert,
    Pipe,
}

/// `!` and `|`: one job per selection, all applied together (one undo
/// step) when the last one finishes.
fn collect(rt: &Runtime, shell: &RefCell<Shell>, command: &str, mode: Mode) -> Result<(), String> {
    let mut ed = rt.editor.borrow_mut();
    let buf = ed.buffer().id;
    let cwd = buffer_cwd(&ed, buf);
    let text = ed.text().clone();
    let pipe = matches!(mode, Mode::Pipe);
    let ranges: Vec<(usize, usize)> = ed
        .selection()
        .iter()
        .map(|r| {
            if pipe {
                (r.from(), r.to())
            } else {
                (r.from(), r.from())
            }
        })
        .collect();
    let mut slots = Vec::new();
    let mut specs = Vec::new();
    for (s, e) in ranges {
        let input = text.slice(s..e).to_string();
        slots.push(Slot {
            had_text: e > s,
            mark: ed.buffer_mut().marks.add(s, e),
            out: String::new(),
            err: String::new(),
            result: None,
            trim: pipe && !input.ends_with('\n'),
        });
        specs.push(Spec {
            command: command.to_string(),
            cwd: Some(cwd.clone()),
            stdin: pipe.then_some(input),
        });
    }
    drop(ed);
    start_batch(shell, buf, slots, specs, command.to_string(), None);
    Ok(())
}

/// `<space>i` (`ask` false): one request per selection, each reply
/// replacing its selection (or going in at its cursor), all in one undo
/// step. `<space>I` (`ask` true): one question about the selections (or
/// the file), answered at the end of the `*ai*` buffer.
fn ai_start(
    rt: &Runtime,
    shell: &RefCell<Shell>,
    instruction: &str,
    ask: bool,
) -> Result<(), String> {
    use crate::ai::{body, curl_config, Request, Task};
    let p = crate::ai::provider(rt, if ask { "ask" } else { "edit" })?;
    let auth = crate::ai::resolve_auth(&p)?;
    let max_lines = crate::ai::file_lines(rt);
    let mut ed = rt.editor.borrow_mut();
    let src = ed.buffer().id;
    let cwd = buffer_cwd(&ed, src);
    let b = ed.buffer();
    let path = b
        .path
        .as_ref()
        .map_or("[scratch]".to_string(), |p| p.display().to_string());
    let language = b
        .syntax
        .as_ref()
        .map_or("text", |s| s.lang.name())
        .to_string();
    let text = b.text.clone();
    let ranges: Vec<(usize, usize)> = ed.selection().iter().map(|r| (r.from(), r.to())).collect();
    let primary = ed.selection().primary().from();
    // a cursor is a one-char range: anything longer is a real selection
    let real = |(s, e): (usize, usize)| e > s + 1;
    // the whole file, or `max_lines` around `pos` when it's longer
    let around = |pos: usize| -> String {
        let n = text.len_lines();
        if n <= max_lines {
            return text.to_string();
        }
        // 200 lines around the cursor, labelled so line numbers still mean
        // something
        let line = text.char_to_line(pos);
        let (a, z) = (line.saturating_sub(100), (line + 100).min(n));
        format!(
            "[lines {}-{} of {n}]\n{}",
            a + 1,
            z,
            text.slice(text.line_to_char(a)..text.line_to_char(z))
        )
    };
    let mut jobs: Vec<(String, (usize, usize), bool)> = Vec::new();
    let (target, label) = if ask {
        let sel: Vec<String> = ranges
            .iter()
            .filter(|r| real(**r))
            .map(|(s, e)| text.slice(*s..*e).to_string())
            .collect();
        let context = if sel.is_empty() {
            around(primary)
        } else {
            sel.join("\n...\n")
        };
        let r = Request {
            instruction,
            path: &path,
            language: &language,
            task: Task::Ask { context: &context },
        };
        jobs.push((body(&p, &r).to_string(), (0, 0), false));
        // the answer goes at the end of *ai*, shown beside this buffer
        let out = match ed
            .buffers
            .values()
            .find(|b| b.title.as_deref() == Some("*ai*"))
        {
            Some(b) => b.id,
            None => {
                let id = ed.new_buffer(orbit_core::Rope::new(), None);
                let b = ed.buffers.get_mut(&id).expect("just made");
                b.title = Some("*ai*".into());
                b.kind = Some("process".into());
                id
            }
        };
        if ed.view_for_buffer(out).is_none() {
            let back = ed.focus;
            ed.split_for_output()?;
            ed.show_buffer(out);
            ed.focus = back;
        }
        let doc = ed.buffers[&out].text.clone();
        let end = doc.len_chars();
        let sep = if end == 0 { "" } else { "\n" };
        let head = format!("{sep}## {instruction}\n\n");
        ed.apply_to_buffer(out, Transaction::change(&doc, [(end, end, Some(head))]));
        let b = ed.buffers.get_mut(&out).expect("exists");
        b.history.mark_saved();
        b.disk_mtime = b.path.as_deref().and_then(orbit_core::save::modified_time);
        b.modified = false;
        let end = ed.buffers[&out].text.len_chars();
        jobs[0].1 = (end, end);
        (out, format!("ai ask: {instruction}"))
    } else {
        for &(s, e) in &ranges {
            let (json, range, trim) = if real((s, e)) {
                let sel = text.slice(s..e).to_string();
                let r = Request {
                    instruction,
                    path: &path,
                    language: &language,
                    task: Task::Rewrite { selection: &sel },
                };
                (body(&p, &r).to_string(), (s, e), !sel.ends_with('\n'))
            } else {
                let line_no = text.char_to_line(s);
                let ls = text.line_to_char(line_no);
                let le = crate::shell::line_end_of(&text, line_no);
                let line = format!("{}<<CURSOR>>{}", text.slice(ls..s), text.slice(s..le));
                let file = around(s);
                let r = Request {
                    instruction,
                    path: &path,
                    language: &language,
                    task: Task::Insert {
                        file: &file,
                        line: &line,
                        line_no: line_no + 1,
                    },
                };
                // at the start of a non-empty line the reply goes on its own line
                (body(&p, &r).to_string(), (s, s), s != ls || le == ls)
            };
            jobs.push((json, range, trim));
        }
        (src, format!("ai: {instruction}"))
    };
    if let Some((json, ..)) = jobs.iter().find(|(j, ..)| j.len() > crate::ai::MAX_BODY) {
        return Err(format!(
            "ai: request too big ({} MiB, limit 8): select less",
            json.len() >> 20
        ));
    }
    let mut slots = Vec::new();
    let mut specs = Vec::new();
    for (json, (s, e), trim) in jobs {
        // ponytail: the log keeps the first 20k chars of each body; bigger
        // files would make it megabytes per action
        let shown: String = json.chars().take(20_000).collect();
        let more = if shown.len() < json.len() {
            format!(" … ({} bytes)", json.len())
        } else {
            String::new()
        };
        crate::ai::log(
            &mut ed,
            &format!("── {} / {} ({}): {shown}{more}", p.name, p.model, label),
        );
        let value: serde_json::Value = serde_json::from_str(&json).expect("we made it");
        slots.push(Slot {
            had_text: e > s,
            mark: ed.buffers.get_mut(&target).expect("exists").marks.add(s, e),
            out: String::new(),
            err: String::new(),
            result: None,
            trim,
        });
        specs.push(Spec {
            command: crate::ai::CURL.into(),
            cwd: Some(cwd.clone()),
            stdin: Some(curl_config(&p, &auth, &value)),
        });
    }
    let n = slots.len();
    ed.info(format!(
        "ai: asking {} ({n} request{})…",
        p.model,
        if n == 1 { "" } else { "s" }
    ));
    drop(ed);
    start_batch(shell, target, slots, specs, label, Some(p.format.clone()));
    Ok(())
}

/// Asks for ghost text at the cursor; a request already out is dropped.
/// `asked` (the `<A-\\>` key) reports why it can't; the idle timer is quiet.
pub fn ai_ghost(rt: &Runtime, shell: &RefCell<Shell>, asked: bool) -> Result<(), String> {
    let quiet = |e: String| if asked { Err(e) } else { Ok(()) };
    let p = match crate::ai::provider(rt, "ghost") {
        Ok(p) => p,
        Err(e) => return quiet(e),
    };
    let mut ed = rt.editor.borrow_mut();
    let b = ed.buffer();
    let t = b.text.clone();
    let sel = ed.selection();
    if sel.len() != 1 || ed.mode != orbit_core::Mode::Insert {
        return quiet("ai: ghost text needs one cursor, in insert mode".into());
    }
    let pos = sel.primary().cursor(t.slice(..));
    let line = t.char_to_line(pos);
    // ponytail: only at the end of a line, or before closing brackets and
    // quotes (auto-pairs), so the suggestion can be drawn after the line's
    // text; drawing it inline anywhere would lift this
    let rest = t.slice(pos..line_end_of(&t, line)).to_string();
    if !rest.chars().all(|c| ")]}>\"'`;,".contains(c)) {
        return quiet("ai: ghost text only at the end of a line".into());
    }
    let auth = match crate::ai::resolve_auth(&p) {
        Ok(a) => a,
        Err(e) => return quiet(e),
    };
    let (buf, version) = (b.id, b.version);
    let path = b
        .path
        .as_ref()
        .map_or("[scratch]".to_string(), |p| p.display().to_string());
    let language = b
        .syntax
        .as_ref()
        .map_or("text", |s| s.lang.name())
        .to_string();
    let prefix = t.slice(pos.saturating_sub(6000)..pos).to_string();
    let suffix = t.slice(pos..(pos + 2000).min(t.len_chars())).to_string();
    let r = crate::ai::Request {
        instruction: "",
        path: &path,
        language: &language,
        task: crate::ai::Task::Ghost {
            prefix: &prefix,
            suffix: &suffix,
        },
    };
    let body = crate::ai::body(&p, &r);
    // one line per request: these come on every pause in typing
    crate::ai::log(
        &mut ed,
        &format!(
            "── {} / {} (ghost): {path}:{}, {} chars before, {} after",
            p.name,
            p.model,
            line + 1,
            prefix.chars().count(),
            suffix.chars().count()
        ),
    );
    let cwd = buffer_cwd(&ed, buf);
    drop(ed);
    cancel_ghost(shell);
    let mut sh = shell.borrow_mut();
    let id = sh.jobs.spawn(Spec {
        command: crate::ai::CURL.into(),
        cwd: Some(cwd),
        stdin: Some(crate::ai::curl_config(&p, &auth, &body)),
    });
    sh.ghost_job = Some(id);
    sh.targets.insert(
        id,
        (
            buf,
            Target::Ghost {
                buf,
                pos,
                version,
                format: p.format.clone(),
                out: String::new(),
                asked,
            },
        ),
    );
    Ok(())
}

/// Drops the ghost-text request out, if any.
pub fn cancel_ghost(shell: &RefCell<Shell>) {
    let mut sh = shell.borrow_mut();
    if let Some(old) = sh.ghost_job.take() {
        sh.targets.remove(&old);
        sh.jobs.kill(old);
    }
}

/// AI requests still waiting for a reply (the statusline spinner).
pub fn ai_pending(sh: &Shell) -> usize {
    sh.targets
        .values()
        .filter(|(_, t)| match t {
            Target::Collect { batch, .. } => sh.batches.get(batch).is_some_and(|b| b.ai.is_some()),
            _ => false,
        })
        .count()
}

/// The char offset at the end of `line`, before its line break.
pub(crate) fn line_end_of(text: &orbit_core::Rope, line: usize) -> usize {
    let start = text.line_to_char(line);
    let s = text.line(line);
    let mut n = s.len_chars();
    while n > 0 && matches!(s.char(n - 1), '\n' | '\r') {
        n -= 1;
    }
    start + n
}

/// The runner's back end: streams `args[0]` into the source buffer's
/// `*run*` buffer (cleared when a new run starts, i.e. for chunk "1"),
/// shown in a split, and deletes `args[1]` afterwards. With several
/// chunks, each output goes under a `── n/total ──` header.
fn run_command(
    rt: &Runtime,
    shell: &RefCell<Shell>,
    args: &orbit_core::Args,
) -> Result<(), String> {
    let cmd = args
        .first()
        .filter(|c| !c.trim().is_empty())
        .ok_or("usage: shell.run_command COMMAND [TEMPFILE] [N TOTAL]")?
        .clone();
    let cleanup = args.get(1).filter(|p| !p.is_empty()).map(PathBuf::from);
    let first_chunk = args.get(2).is_none_or(|n| n == "1");
    let header = match (args.get(2), args.get(3)) {
        (Some(n), Some(total)) if total != "1" => Some(format!("── {n}/{total} ──\n")),
        _ => None,
    };
    let mut ed = rt.editor.borrow_mut();
    let src = ed.buffer().id;
    let live = ed.options.shell_stream;
    let cwd = buffer_cwd(&ed, src);
    let existing = shell
        .borrow()
        .run_buffers
        .get(&src)
        .copied()
        .filter(|b| ed.buffers.contains_key(b));
    let out = match existing {
        Some(b) => b,
        None => {
            let b = ed.new_buffer(orbit_core::Rope::new(), None);
            let buf = ed.buffers.get_mut(&b).expect("just made");
            buf.title = Some("*run*".into());
            buf.kind = Some("output".into());
            shell.borrow_mut().run_buffers.insert(src, b);
            b
        }
    };
    if ed.view_for_buffer(out).is_none() {
        // show it beside the source, but keep editing (and re-running) there
        let back = ed.focus;
        ed.split_for_output()?;
        ed.show_buffer(out);
        ed.focus = back;
    }
    if first_chunk {
        // a new run replaces the last one: stop what is still streaming
        let mut sh = shell.borrow_mut();
        let old: Vec<JobId> = sh
            .targets
            .iter()
            .filter(|(_, (b, _))| *b == out)
            .map(|(id, _)| *id)
            .collect();
        for id in old {
            drop_target(&mut sh, id);
        }
    }
    if first_chunk {
        let doc = ed.buffers[&out].text.clone();
        if doc.len_chars() > 0 {
            ed.apply_to_buffer(out, Transaction::change(&doc, [(0, doc.len_chars(), None)]));
        }
    }
    if let Some(h) = header {
        let doc = ed.buffers[&out].text.clone();
        let end = doc.len_chars();
        ed.apply_to_buffer(out, Transaction::change(&doc, [(end, end, Some(h))]));
    }
    let end = ed.buffers[&out].text.len_chars();
    let mark = ed.buffers.get_mut(&out).unwrap().marks.add(end, end);
    drop(ed);
    let id = start_stream(shell, out, mark, cmd, cwd, live, None);
    if let Some((_, Target::Stream { cleanup: c, .. })) = shell.borrow_mut().targets.get_mut(&id) {
        *c = cleanup;
    }
    Ok(())
}

/// Runbooks' back end: streams `args[0]` into this buffer before line
/// `args[1]` (1-based), deletes `args[2]` afterwards, and folds the output
/// with the line above it when it ends longer than `args[3]` lines.
fn stream_into(
    rt: &Runtime,
    shell: &RefCell<Shell>,
    args: &orbit_core::Args,
) -> Result<(), String> {
    let usage = "usage: shell.stream_into COMMAND LINE [TEMPFILE] [FOLD_OVER]";
    let cmd = args
        .first()
        .filter(|c| !c.trim().is_empty())
        .ok_or(usage)?
        .clone();
    let line: usize = args.get(1).and_then(|l| l.parse().ok()).ok_or(usage)?;
    let cleanup = args.get(2).filter(|p| !p.is_empty()).map(PathBuf::from);
    let fold_over = args.get(3).and_then(|n| n.parse().ok());
    let mut ed = rt.editor.borrow_mut();
    let buf = ed.buffer().id;
    let cwd = buffer_cwd(&ed, buf);
    let b = ed.buffers.get_mut(&buf).expect("current buffer");
    let line = line.clamp(1, b.text.len_lines()) - 1;
    let at = b.text.line_to_char(line);
    let mark = b.marks.add(at, at);
    drop(ed);
    let id = start_stream(shell, buf, mark, cmd, cwd, true, None);
    if let Some((
        _,
        Target::Stream {
            cleanup: c,
            fold_over: f,
            ..
        },
    )) = shell.borrow_mut().targets.get_mut(&id)
    {
        *c = cleanup;
        *f = fold_over;
    }
    Ok(())
}

/// Stops what still streams into lines `args[0]..=args[1]` (1-based) of
/// this buffer: a runbook block run again replaces its output.
fn stop_into(rt: &Runtime, shell: &RefCell<Shell>, args: &orbit_core::Args) -> Result<(), String> {
    let usage = "usage: shell.stop_into FIRST LAST";
    let line = |i: usize| {
        args.get(i)
            .and_then(|l| l.parse::<usize>().ok())
            .ok_or(usage)
    };
    let (first, last) = (line(0)?, line(1)?);
    let ed = rt.editor.borrow();
    let b = ed.buffer();
    let n = b.text.len_lines();
    let from = b.text.line_to_char(first.saturating_sub(1).min(n - 1));
    let to = b.text.line_to_char(last.min(n - 1));
    let mut sh = shell.borrow_mut();
    let old: Vec<JobId> = sh
        .targets
        .iter()
        .filter(|(_, (_, t))| match t {
            Target::Stream { buf, mark, .. } => {
                *buf == b.id
                    && b.marks
                        .get(*mark)
                        .is_some_and(|(s, _)| from <= s && s <= to)
            }
            _ => false,
        })
        .map(|(id, _)| *id)
        .collect();
    for id in old {
        drop_target(&mut sh, id);
    }
    Ok(())
}

impl App {
    /// Applies output from shell jobs. Call from the main loop on every
    /// wake-up; returns whether anything changed. Spends at most
    /// `POLL_BUDGET` gathering and wakes the loop again if work is left,
    /// so a flooding program can't starve the keyboard.
    pub fn poll_jobs(&self) -> bool {
        let start = Instant::now();
        self.shell.borrow().jobs.begin_poll();
        let mut any = self.flush_held();
        let deferred = std::mem::take(&mut self.shell.borrow_mut().deferred);
        any |= !deferred.is_empty();
        for (id, result) in deferred {
            self.job_done(id, result);
        }
        let mut msgs: Vec<JobMsg> = Vec::new();
        let mut more = false;
        loop {
            if start.elapsed() > POLL_BUDGET {
                more = true;
                break;
            }
            let Some(m) = self.shell.borrow_mut().jobs.try_recv() else {
                break;
            };
            // merge consecutive chunks from one job and stream into one edit
            if let (Some(JobMsg::Out(a, s, e)), JobMsg::Out(b, t, f)) = (msgs.last_mut(), &m) {
                if a == b && e == f {
                    s.push_str(t);
                    continue;
                }
            }
            msgs.push(m);
        }
        any |= !msgs.is_empty();
        for m in msgs {
            match m {
                JobMsg::Out(id, chunk, is_err) => self.job_output(id, chunk, is_err),
                JobMsg::Done(id, result) => self.job_done(id, result),
            }
        }
        if more {
            self.shell.borrow().jobs.wake();
        }
        if any {
            // job.finished hooks, and anything output edits trigger
            self.rt.fire_events();
        }
        any
    }

    fn in_group(&self, buf: BufferId) -> bool {
        let ed = self.rt.editor.borrow();
        ed.buffers.get(&buf).is_some_and(|b| b.history.in_group())
    }

    /// Streams output held back while its buffer was in insert mode, so it
    /// never joins the typing's undo step.
    fn flush_held(&self) -> bool {
        let ready: Vec<(JobId, BufferId, u64, String)> = {
            let mut sh = self.shell.borrow_mut();
            let held: Vec<(JobId, BufferId, u64)> = sh
                .targets
                .iter()
                .filter_map(|(id, (_, t))| match t {
                    Target::Stream {
                        buf,
                        mark,
                        live: true,
                        held,
                        ..
                    } if !held.is_empty() => Some((*id, *buf, *mark)),
                    _ => None,
                })
                .collect();
            let ed = self.rt.editor.borrow();
            held.into_iter()
                .filter(|(_, b, _)| !ed.buffers.get(b).is_some_and(|b| b.history.in_group()))
                .filter_map(|(id, b, m)| match sh.targets.get_mut(&id) {
                    Some((_, Target::Stream { held, .. })) => {
                        Some((id, b, m, std::mem::take(held)))
                    }
                    _ => None,
                })
                .collect()
        };
        let any = !ready.is_empty();
        for (id, buf, mark, text) in ready {
            if let Some(rev) = self.append_to_mark(buf, mark, &text) {
                if let Some((_, Target::Stream { revs, .. })) =
                    self.shell.borrow_mut().targets.get_mut(&id)
                {
                    revs.push(rev);
                }
            }
        }
        any
    }

    /// Polls until every job has finished or `timeout` passes (tests, and
    /// anything that needs the output now).
    pub fn wait_jobs(&self, timeout: Duration) -> bool {
        let end = Instant::now() + timeout;
        loop {
            self.poll_jobs();
            {
                let sh = self.shell.borrow();
                if sh.jobs.is_idle() && sh.targets.is_empty() {
                    return true;
                }
            }
            if Instant::now() > end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn job_output(&self, id: JobId, chunk: String, is_err: bool) {
        let mut sh = self.shell.borrow_mut();
        let Some((_, target)) = sh.targets.get_mut(&id) else {
            return;
        };
        match target {
            Target::Lint { out, .. } | Target::Ghost { out, .. } => {
                if out.len() < MAX_OUTPUT {
                    out.push_str(&chunk);
                }
            }
            Target::Collect { batch, slot } => {
                let (b, s) = (*batch, *slot);
                let mut over = false;
                if let Some(bt) = sh.batches.get_mut(&b) {
                    let slot = &mut bt.slots[s];
                    if is_err {
                        slot.err.push_str(&chunk);
                    } else {
                        slot.out.push_str(&chunk);
                    }
                    over = slot.out.len() + slot.err.len() > MAX_OUTPUT;
                }
                if over {
                    sh.jobs.kill(id);
                }
            }
            Target::Stream {
                buf,
                mark,
                live,
                held,
                bytes,
                ends_with_newline,
                ..
            } => {
                *bytes += chunk.len();
                if *bytes > MAX_OUTPUT {
                    sh.jobs.kill(id);
                    return;
                }
                *ends_with_newline = chunk.ends_with('\n');
                let (buf, mark) = (*buf, *mark);
                if !*live || !held.is_empty() {
                    held.push_str(&chunk);
                    return;
                }
                drop(sh);
                if self.in_group(buf) {
                    if let Some((_, Target::Stream { held, .. })) =
                        self.shell.borrow_mut().targets.get_mut(&id)
                    {
                        held.push_str(&chunk);
                    }
                    return;
                }
                if let Some(rev) = self.append_to_mark(buf, mark, &chunk) {
                    if let Some((_, Target::Stream { revs, .. })) =
                        self.shell.borrow_mut().targets.get_mut(&id)
                    {
                        revs.push(rev);
                    }
                }
            }
        }
    }

    /// Inserts `text` at the end of `mark` as its own command; returns the
    /// revision it made, if it made exactly one.
    fn append_to_mark(&self, buf: BufferId, mark: u64, text: &str) -> Option<usize> {
        let before = self
            .rt
            .editor
            .borrow()
            .buffers
            .get(&buf)?
            .history
            .revision_count();
        self.rt.as_command(|| {
            let mut ed = self.rt.editor.borrow_mut();
            let (s, e) = ed.buffers.get(&buf)?.marks.get(mark)?;
            let doc = ed.buffers[&buf].text.clone();
            ed.apply_to_buffer(
                buf,
                Transaction::change(&doc, [(e, e, Some(text.to_string()))]),
            );
            ed.buffers
                .get_mut(&buf)?
                .marks
                .set(mark, s, e + text.chars().count());
            Some(())
        })?;
        let ed = self.rt.editor.borrow();
        let h = &ed.buffers.get(&buf)?.history;
        (h.revision_count() == before + 1 && h.current_revision() == before).then_some(before)
    }

    fn job_done(&self, id: JobId, result: Result<i32, String>) {
        let stream_buf = match self.shell.borrow().targets.get(&id) {
            Some((
                _,
                Target::Stream {
                    buf, live: true, ..
                },
            )) => Some(*buf),
            _ => None,
        };
        if stream_buf.is_some_and(|b| self.in_group(b)) {
            // finish once insert mode ends, so the output stays its own step
            self.shell.borrow_mut().deferred.push((id, result));
            return;
        }
        let Some((_, target)) = self.shell.borrow_mut().targets.remove(&id) else {
            return;
        };
        match target {
            Target::Stream {
                buf,
                mark,
                command,
                held,
                bytes,
                mut revs,
                run,
                ends_with_newline,
                cleanup,
                fold_over,
                ..
            } => {
                if let Some(p) = cleanup {
                    let _ = std::fs::remove_file(p);
                }

                let mut tail = held;
                if bytes > MAX_OUTPUT {
                    tail.push_str("\n[output stopped at 8 MiB]\n");
                } else if !ends_with_newline && bytes > 0 {
                    tail.push('\n');
                }
                if !tail.is_empty() {
                    if let Some(r) = self.append_to_mark(buf, mark, &tail) {
                        revs.push(r);
                    }
                }
                if let Some(n) = fold_over {
                    let mut ed = self.rt.editor.borrow_mut();
                    if let Some(b) = ed.buffers.get_mut(&buf) {
                        if let Some((s, e)) = b.marks.get(mark) {
                            b.fold_if_long(s, e, n);
                        }
                    }
                }
                let run_revs = leave_run(&mut self.shell.borrow_mut(), run, revs);
                {
                    let is_output_buffer =
                        self.shell.borrow().run_buffers.values().any(|b| *b == buf);
                    let mut ed = self.rt.editor.borrow_mut();
                    if let Some(b) = ed.buffers.get_mut(&buf) {
                        // the whole run (every selection) is one undo step,
                        // if its revisions are the newest ones
                        if let Some(mut all) = run_revs {
                            all.sort_unstable();
                            all.dedup();
                            let n = all.len();
                            let count = b.history.revision_count();
                            if n > 1 && n <= count && all.iter().copied().eq(count - n..count) {
                                b.history.squash_last(n);
                            }
                        }
                        if is_output_buffer {
                            // output buffers never hold work to lose: :q won't nag
                            b.history.mark_saved();
                            b.disk_mtime =
                                b.path.as_deref().and_then(orbit_core::save::modified_time);
                            b.modified = false;
                        }
                    }
                    let code = *result.as_ref().unwrap_or(&-1);
                    ed.events.push(EditorEvent::JobFinished {
                        buffer: buf,
                        command: command.clone(),
                        code,
                    });
                    // a long command (the runner's temp path) would push
                    // the result off the statusline
                    let shown = short_command(&command);
                    match &result {
                        Ok(0) => ed.info(format!("`{shown}` done")),
                        Ok(c) => ed.error(format!("`{shown}` exited {c}")),
                        Err(e) => ed.error(format!("`{shown}`: {e}")),
                    }
                }
                let mut sh = self.shell.borrow_mut();
                for o in sh.outputs.iter_mut().filter(|o| o.3 == Some(id)) {
                    o.3 = None;
                }
            }
            Target::Lint {
                buf,
                name,
                pattern,
                out,
            } => {
                let mut ed = self.rt.editor.borrow_mut();
                if let Some(b) = ed.buffers.get_mut(&buf) {
                    let reports = crate::lsp::parse_lint(&out, pattern.as_deref(), &b.text);
                    b.set_diagnostics(&name, reports);
                }
            }
            Target::Ghost {
                buf,
                pos,
                version,
                format,
                out,
                asked,
            } => {
                let mut sh = self.shell.borrow_mut();
                if sh.ghost_job == Some(id) {
                    sh.ghost_job = None;
                }
                drop(sh);
                let mut ed = self.rt.editor.borrow_mut();
                let reply = match result {
                    Ok(0) => crate::ai::parse_reply(&format, &out),
                    Ok(n) => Err(format!("ai: curl exited {n}")),
                    Err(e) => Err(format!("ai: {e}")),
                };
                match reply {
                    Ok((text, usage)) => {
                        crate::ai::log(&mut ed, &format!("   ghost: {}", usage.note(&self.rt)));
                        let text = crate::ai::strip_fences(&text)
                            .replace("\r\n", "\n")
                            .trim_end()
                            .to_string();
                        let typing = ed.mode == orbit_core::Mode::Insert;
                        if let Some(b) = ed
                            .buffers
                            .get_mut(&buf)
                            .filter(|b| typing && b.version == version)
                        {
                            b.ghost = (!text.is_empty()).then_some(orbit_core::editor::Ghost {
                                pos,
                                text,
                                version,
                            });
                        }
                    }
                    Err(e) => {
                        crate::ai::log(&mut ed, &format!("   ghost failed: {e}"));
                        // the idle timer stays quiet (it'd repeat on every pause)
                        if asked {
                            ed.error(e);
                        }
                    }
                }
            }
            Target::Collect { batch, slot } => {
                let finished = {
                    let mut sh = self.shell.borrow_mut();
                    let Some(bt) = sh.batches.get_mut(&batch) else {
                        return;
                    };
                    bt.slots[slot].result = Some(result);
                    if bt.slots.iter().all(|s| s.result.is_some()) {
                        sh.batches.remove(&batch)
                    } else {
                        None
                    }
                };
                if let Some(bt) = finished {
                    self.apply_batch(bt);
                }
            }
        }
    }

    /// Replaces each successful job's mark with its stdout, all in one
    /// command (one undo step). Failed jobs leave their text alone.
    fn apply_batch(&self, bt: Batch) {
        let mut failed = Vec::new();
        let mut stderr = Vec::new();
        let mut notes = Vec::new();
        self.rt.as_command(|| {
            let mut ed = self.rt.editor.borrow_mut();
            let Some(b) = ed.buffers.get(&bt.buf) else {
                return;
            };
            let doc = b.text.clone();
            let crlf = doc.len_lines() > 1 && doc.line(0).to_string().ends_with("\r\n");
            let mut changes = Vec::new();
            for s in &bt.slots {
                let Some((from, to)) = ed.buffers[&bt.buf].marks.get(s.mark) else {
                    continue;
                };
                // an AI rewrite whose text you deleted while it ran: the
                // reply has nothing left to replace
                if bt.ai.is_some() && !bt.ask && s.had_text && from == to {
                    notes.push("selection deleted meanwhile: reply dropped".into());
                    continue;
                }
                match &s.result {
                    Some(Ok(0)) if s.out.len() + s.err.len() <= MAX_OUTPUT => {
                        let mut out = s.out.clone();
                        if let Some(format) = &bt.ai {
                            match crate::ai::parse_reply(format, &out) {
                                Ok((text, usage)) => {
                                    notes.push(usage.note(&self.rt));
                                    out = if bt.ask {
                                        text
                                    } else {
                                        crate::ai::strip_fences(&text)
                                    };
                                    out = out.replace("\r\n", "\n");
                                    // a selection that ended a line still ends one
                                    if !s.trim && !out.ends_with('\n') {
                                        out.push('\n');
                                    }
                                    if crlf {
                                        out = out.replace('\n', "\r\n");
                                    }
                                }
                                Err(e) => {
                                    failed.push(e);
                                    continue;
                                }
                            }
                        }
                        if s.trim && out.ends_with('\n') {
                            out.pop();
                            if crlf && out.ends_with('\r') {
                                out.pop();
                            }
                        }
                        changes.push((from, to, Some(out)));
                        if let Some(l) = s.err.lines().next() {
                            stderr.push(l.to_string());
                        }
                    }
                    Some(Ok(0)) => failed.push("output over 8 MiB".to_string()),
                    Some(Ok(c)) => failed.push(format!(
                        "exit {c}: {}",
                        s.err.lines().chain(s.out.lines()).next().unwrap_or("")
                    )),
                    Some(Err(e)) => failed.push(e.clone()),
                    None => {}
                }
            }
            changes.sort_by_key(|c| (c.0, c.1));
            if !changes.is_empty() {
                ed.apply_to_buffer(bt.buf, Transaction::change(&doc, changes));
            }
            if let Some(b) = ed.buffers.get_mut(&bt.buf) {
                for s in &bt.slots {
                    b.marks.remove(s.mark);
                }
            }
        });
        let mut ed = self.rt.editor.borrow_mut();
        if bt.ai.is_some() {
            let mut log = format!("   reply: {}", notes.join("; "));
            if !failed.is_empty() {
                log.push_str(&format!("\n   failed: {}", failed.join("; ")));
            }
            crate::ai::log(&mut ed, &log);
            if let Some(b) = ed
                .buffers
                .get_mut(&bt.buf)
                .filter(|b| b.kind.as_deref() == Some("process"))
            {
                // the *ai* answers buffer never holds work to lose
                b.history.mark_saved();
                b.disk_mtime = b.path.as_deref().and_then(orbit_core::save::modified_time);
                b.modified = false;
            }
        }
        ed.events.push(EditorEvent::JobFinished {
            buffer: bt.buf,
            command: bt.command.clone(),
            code: if failed.is_empty() { 0 } else { 1 },
        });
        if !failed.is_empty() {
            ed.error(format!(
                "`{}` failed for {} selection(s), left unchanged: {}",
                bt.command,
                failed.len(),
                failed.join("; ")
            ));
        } else if let Some(first) = stderr.first() {
            ed.info(format!("`{}` done (stderr: {first})", bt.command));
        } else {
            ed.info(format!("`{}` done", bt.command));
        }
    }
}
