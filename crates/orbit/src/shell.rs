//! The shell merge (M2 prototype, branch m2-prototype only). Follows the
//! recommendations in docs/superpowers/specs/M2-proposal.md:
//!
//! - `!`: run the line (or selection) as a command; output streams in below
//!   it and replaces the previous output on re-run.
//! - `<A-!>`: prompt for a command; insert its output at each selection.
//! - `|`: prompt; pipe each selection through it and replace it (a failing
//!   command changes nothing).
//! - `<space>!`: run the line, output into a new buffer in a split.
//! - `<C-c>`: cancel this buffer's jobs; `:jobs` lists them.
//! - `:cd`: the buffer's working folder; a line `cd X` run with `!` does the
//!   same instead of spawning a shell.
//!
//! One process per selection, capped at the CPU count. A streamed run is
//! one undo step when nothing else edited the buffer meanwhile.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use orbit_core::editor::PromptKind;
use orbit_core::movement::line_end;
use orbit_core::{BufferId, Editor, Transaction};
use orbit_lua::Runtime;

use crate::app::App;
use crate::jobs::{JobId, JobMsg, Jobs, Spec};

pub const COMMANDS: &[(&str, &str)] = &[
    (
        "shell.run_line",
        "run the line or selection as a shell command, output below",
    ),
    (
        "shell.insert",
        "insert a command's output at each selection",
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
];

enum Target {
    /// Output appended at the end of a mark as it arrives.
    Stream {
        buf: BufferId,
        mark: u64,
        command: String,
        /// Revisions made by this job's chunks, to squash at the end.
        revs: Vec<usize>,
        ends_with_newline: bool,
        /// Deleted when the job ends (the runner's temporary file).
        cleanup: Option<PathBuf>,
    },
    /// Output collected; applied with the rest of its batch at the end.
    Collect { batch: u64, slot: usize },
}

/// A collect job: target mark, output so far, exit result once done.
type Slot = (u64, String, Option<Result<i32, String>>);

struct Batch {
    buf: BufferId,
    /// Per job: target mark, output, exit result.
    slots: Vec<Slot>,
    /// Pipe: drop one trailing newline the selection didn't have.
    trims: Vec<bool>,
    command: String,
}

#[derive(Default)]
pub struct Shell {
    pub jobs: Jobs,
    targets: HashMap<JobId, (BufferId, Target)>,
    batches: HashMap<u64, Batch>,
    next_batch: u64,
    /// `!` outputs: (buffer, command-line mark, output mark, running job).
    outputs: Vec<(BufferId, u64, u64, Option<JobId>)>,
    /// Source buffer -> its `*run*` output buffer.
    run_buffers: HashMap<BufferId, BufferId>,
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
        .unwrap_or_else(|| PathBuf::from("."))
}

fn resolve_dir(base: &Path, arg: &str) -> Result<PathBuf, String> {
    let arg = arg.trim();
    let p = match arg.strip_prefix('~') {
        Some(rest) => std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or("HOME is not set")?
            .join(rest.trim_start_matches(['/', '\\'])),
        None => base.join(arg),
    };
    let p = p.canonicalize().map_err(|e| format!("{arg}: {e}"))?;
    if !p.is_dir() {
        return Err(format!("{arg}: not a folder"));
    }
    Ok(p)
}

/// `cd X` (or bare `cd`) as a whole command line.
fn as_cd(cmd: &str) -> Option<&str> {
    let t = cmd.trim();
    if t == "cd" {
        return Some("~");
    }
    t.strip_prefix("cd ")
        .map(str::trim)
        .filter(|a| !a.contains(['&', ';', '|']))
}

/// Runs a host command from this module; `None` if `name` isn't ours.
pub fn run(
    app_rt: &Runtime,
    shell: &std::cell::RefCell<Shell>,
    name: &str,
    args: &orbit_core::Args,
) -> Option<Result<(), String>> {
    let arg = args.join(" ");
    let rt = app_rt;
    Some(match name {
        "shell.run_line" => run_line(rt, shell, false),
        "shell.to_buffer" => run_line(rt, shell, true),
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
        "shell.insert" => collect(rt, shell, &arg, false),
        "shell.pipe" => collect(rt, shell, &arg, true),
        "shell.cancel" => {
            let buf = rt.editor.borrow().buffer().id;
            let mut sh = shell.borrow_mut();
            let ids: Vec<JobId> = sh
                .targets
                .iter()
                .filter(|(_, (b, _))| *b == buf)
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
            match resolve_dir(&base, &arg) {
                Ok(d) => {
                    ed.info(format!("cwd: {}", d.display()));
                    ed.buffer_mut().cwd = Some(d);
                    Ok(())
                }
                Err(e) => Err(e),
            }
        }
        "shell.run_command" => run_command(rt, shell, args),
        _ => return None,
    })
}

/// The runner's back end: streams `args[0]` into the source buffer's
/// `*run*` buffer (cleared when a new run starts, i.e. for chunk "1"),
/// shown in a split, and deletes `args[1]` afterwards.
fn run_command(
    rt: &Runtime,
    shell: &std::cell::RefCell<Shell>,
    args: &orbit_core::Args,
) -> Result<(), String> {
    let cmd = args
        .first()
        .filter(|c| !c.trim().is_empty())
        .ok_or("usage: shell.run_command COMMAND [TEMPFILE] [N TOTAL]")?
        .clone();
    let cleanup = args.get(1).filter(|p| !p.is_empty()).map(PathBuf::from);
    let first_chunk = args.get(2).is_none_or(|n| n == "1");
    // several chunks run in parallel: each gets a header, so its output has
    // its own place and you can tell which selection printed what
    let header = match (args.get(2), args.get(3)) {
        (Some(n), Some(total)) if total != "1" => Some(format!("── {n}/{total} ──\n")),
        _ => None,
    };
    let mut ed = rt.editor.borrow_mut();
    let src = ed.buffer().id;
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
            let b = ed.new_buffer(orbit_core::Rope::new(), Some(PathBuf::from("*run*")));
            shell.borrow_mut().run_buffers.insert(src, b);
            b
        }
    };
    if ed.view_for_buffer(out).is_none() {
        // show it beside the source, but keep editing (and re-running) there
        let back = ed.focus;
        ed.run_native("window.split_v", &vec![])?;
        ed.show_buffer(out);
        ed.focus = back;
    }
    if first_chunk {
        let doc = ed.buffers[&out].text.clone();
        if doc.len_chars() > 0 {
            if let Some(v) = ed.view_for_buffer(out) {
                ed.apply_to(v, Transaction::change(&doc, [(0, doc.len_chars(), None)]));
            }
        }
    }
    if let (Some(h), Some(v)) = (&header, ed.view_for_buffer(out)) {
        let doc = ed.buffers[&out].text.clone();
        let end = doc.len_chars();
        ed.apply_to(v, Transaction::change(&doc, [(end, end, Some(h.clone()))]));
    }
    let end = ed.buffers[&out].text.len_chars();
    let mark = ed.buffers.get_mut(&out).unwrap().marks.add(end, end);
    drop(ed);
    let id = start_stream(shell, out, mark, cmd, cwd);
    if let Some((_, Target::Stream { cleanup: c, .. })) = shell.borrow_mut().targets.get_mut(&id) {
        *c = cleanup;
    }
    Ok(())
}

/// `!` / `<space>!`: each selection (or its line, for a cursor) is a
/// command; output streams below it, or into a new buffer.
fn run_line(
    rt: &Runtime,
    shell: &std::cell::RefCell<Shell>,
    to_buffer: bool,
) -> Result<(), String> {
    let mut ed = rt.editor.borrow_mut();
    let src = ed.buffer().id;
    let text = ed.text().clone();
    let t = text.slice(..);
    // (command, last line of it)
    let mut cmds: Vec<(String, usize)> = Vec::new();
    for r in ed.selection().iter() {
        let (from, to) = (r.from(), r.to());
        let (cmd, last_line) = if to - from <= 1 {
            let l = t.char_to_line(from);
            (t.slice(t.line_to_char(l)..line_end(t, l)).to_string(), l)
        } else {
            (
                t.slice(from..to).to_string(),
                t.char_to_line(to.saturating_sub(1).max(from)),
            )
        };
        if !cmd.trim().is_empty() && !cmds.iter().any(|(_, l)| *l == last_line) {
            cmds.push((cmd, last_line));
        }
    }
    if cmds.is_empty() {
        return Err("nothing to run".into());
    }
    let cwd = buffer_cwd(&ed, src);
    // `cd X` changes the buffer's folder instead of running a shell
    if let [(c, _)] = cmds.as_slice() {
        if let Some(dir) = as_cd(c) {
            let d = resolve_dir(&cwd, dir)?;
            ed.info(format!("cwd: {}", d.display()));
            ed.buffer_mut().cwd = Some(d);
            return Ok(());
        }
    }
    if to_buffer {
        let (cmd, _) = cmds.swap_remove(0);
        ed.run_native("window.split_v", &vec![])?;
        let out = ed.new_buffer(orbit_core::Rope::new(), None);
        ed.buffers.get_mut(&out).unwrap().cwd = Some(cwd.clone());
        ed.show_buffer(out);
        let mark = ed.buffers.get_mut(&out).unwrap().marks.add(0, 0);
        drop(ed);
        start_stream(shell, out, mark, cmd, cwd);
        return Ok(());
    }
    let mut starts = Vec::new();
    // bottom first, so earlier lines' offsets stay valid while editing
    cmds.sort_by_key(|(_, l)| std::cmp::Reverse(*l));
    for (cmd, line) in cmds {
        let line_start = ed.text().line_to_char(line);
        let mut sh = shell.borrow_mut();
        let previous = sh.outputs.iter().position(|(b, cm, _, _)| {
            *b == src && ed.buffers[&src].marks.get(*cm).map(|m| m.0) == Some(line_start)
        });
        let out_mark = match previous {
            Some(i) => {
                let (_, _, om, job) = sh.outputs[i];
                if let Some(j) = job {
                    sh.jobs.kill(j);
                    sh.targets.remove(&j);
                }
                // re-run: the old output goes, in this command's undo step
                if let Some((s, e)) = ed.buffers[&src].marks.get(om) {
                    if e > s {
                        let doc = ed.text().clone();
                        let view = ed.focus;
                        ed.apply_to(view, Transaction::change(&doc, [(s, e, None)]));
                    }
                    ed.buffer_mut().marks.set(om, s, s);
                }
                om
            }
            None => {
                let doc = ed.text().clone();
                let next = line + 1;
                let at = if next < doc.len_lines()
                    && doc.line_to_char(next) > line_end(doc.slice(..), line)
                {
                    doc.line_to_char(next)
                } else {
                    // the command is on the last line: give the output a line
                    let end = doc.len_chars();
                    let view = ed.focus;
                    ed.apply_to(
                        view,
                        Transaction::change(&doc, [(end, end, Some("\n".into()))]),
                    );
                    end + 1
                };
                let le = line_end(ed.text().slice(..), line);
                let cm = ed.buffer_mut().marks.add(line_start, le);
                let om = ed.buffer_mut().marks.add(at, at);
                sh.outputs.push((src, cm, om, None));
                om
            }
        };
        starts.push((out_mark, cmd));
    }
    drop(ed);
    for (mark, cmd) in starts {
        let id = start_stream(shell, src, mark, cmd, cwd.clone());
        let mut sh = shell.borrow_mut();
        if let Some(o) = sh.outputs.iter_mut().find(|o| o.0 == src && o.2 == mark) {
            o.3 = Some(id);
        }
    }
    Ok(())
}

fn start_stream(
    shell: &std::cell::RefCell<Shell>,
    buf: BufferId,
    mark: u64,
    command: String,
    cwd: PathBuf,
) -> JobId {
    let mut sh = shell.borrow_mut();
    let id = sh.jobs.spawn(Spec {
        command: command.clone(),
        cwd: Some(cwd),
        stdin: None,
    });
    sh.targets.insert(
        id,
        (
            buf,
            Target::Stream {
                buf,
                mark,
                command,
                revs: Vec::new(),
                ends_with_newline: true,
                cleanup: None,
            },
        ),
    );
    id
}

/// `<A-!>` and `|`: one job per selection, all applied together when the
/// last one finishes.
fn collect(
    rt: &Runtime,
    shell: &std::cell::RefCell<Shell>,
    command: &str,
    pipe: bool,
) -> Result<(), String> {
    let mut ed = rt.editor.borrow_mut();
    let buf = ed.buffer().id;
    let cwd = buffer_cwd(&ed, buf);
    let text = ed.text().clone();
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
    let mut trims = Vec::new();
    let mut inputs = Vec::new();
    for (s, e) in ranges {
        let input = text.slice(s..e).to_string();
        trims.push(pipe && !input.ends_with('\n'));
        slots.push((ed.buffer_mut().marks.add(s, e), String::new(), None));
        inputs.push(pipe.then_some(input));
    }
    drop(ed);
    let mut sh = shell.borrow_mut();
    sh.next_batch += 1;
    let batch = sh.next_batch;
    for (slot, stdin) in inputs.into_iter().enumerate() {
        let id = sh.jobs.spawn(Spec {
            command: command.to_string(),
            cwd: Some(cwd.clone()),
            stdin,
        });
        sh.targets
            .insert(id, (buf, Target::Collect { batch, slot }));
    }
    sh.batches.insert(
        batch,
        Batch {
            buf,
            slots,
            trims,
            command: command.to_string(),
        },
    );
    Ok(())
}

impl App {
    /// Applies finished output from shell jobs. Call from the main loop on
    /// every wake-up; returns whether anything changed.
    pub fn poll_jobs(&self) -> bool {
        let mut any = false;
        loop {
            let msg = self.shell.borrow_mut().jobs.try_recv();
            let Some(msg) = msg else { break };
            any = true;
            match msg {
                JobMsg::Out(id, chunk) => self.job_output(id, chunk),
                JobMsg::Done(id, result) => self.job_done(id, result),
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
            if self.shell.borrow().jobs.is_idle() && self.shell.borrow().targets.is_empty() {
                return true;
            }
            if Instant::now() > end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn job_output(&self, id: JobId, chunk: String) {
        let mut sh = self.shell.borrow_mut();
        let Some((_, target)) = sh.targets.get_mut(&id) else {
            return;
        };
        match target {
            Target::Collect { batch, slot } => {
                let (b, s) = (*batch, *slot);
                if let Some(bt) = sh.batches.get_mut(&b) {
                    bt.slots[s].1.push_str(&chunk);
                }
            }
            Target::Stream {
                buf,
                mark,
                ends_with_newline,
                ..
            } => {
                let (buf, mark) = (*buf, *mark);
                *ends_with_newline = chunk.ends_with('\n');
                drop(sh);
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
            let view = ed.view_for_buffer(buf)?;
            let (s, e) = ed.buffers[&buf].marks.get(mark)?;
            let doc = ed.buffers[&buf].text.clone();
            ed.apply_to(
                view,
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
        let Some((_, target)) = self.shell.borrow_mut().targets.remove(&id) else {
            return;
        };
        match target {
            Target::Stream {
                buf,
                mark,
                command,
                mut revs,
                ends_with_newline,
                cleanup,
            } => {
                if let Some(p) = cleanup {
                    let _ = std::fs::remove_file(p);
                }
                if !ends_with_newline && !revs.is_empty() {
                    if let Some(r) = self.append_to_mark(buf, mark, "\n") {
                        revs.push(r);
                    }
                }
                {
                    let mut ed = self.rt.editor.borrow_mut();
                    let is_output_buffer =
                        self.shell.borrow().run_buffers.values().any(|b| *b == buf);
                    if let Some(b) = ed.buffers.get_mut(&buf) {
                        // one undo step, only if the chunks are the newest revisions
                        let n = revs.len();
                        let count = b.history.revision_count();
                        if n > 1 && revs.iter().copied().eq(count - n..count) {
                            b.history.squash_last(n);
                        }
                        if is_output_buffer {
                            // output buffers never hold work to lose: :q won't nag
                            b.history.mark_saved();
                            b.modified = false;
                        }
                    }
                    match &result {
                        Ok(0) => ed.info(format!("`{command}` done")),
                        Ok(c) => ed.error(format!("`{command}` exited {c}")),
                        Err(e) => ed.error(format!("`{command}`: {e}")),
                    }
                }
                let mut sh = self.shell.borrow_mut();
                for o in sh.outputs.iter_mut().filter(|o| o.3 == Some(id)) {
                    o.3 = None;
                }
            }
            Target::Collect { batch, slot } => {
                let finished = {
                    let mut sh = self.shell.borrow_mut();
                    let Some(bt) = sh.batches.get_mut(&batch) else {
                        return;
                    };
                    bt.slots[slot].2 = Some(result);
                    if bt.slots.iter().all(|s| s.2.is_some()) {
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

    /// Replaces each successful job's mark with its output, all in one
    /// command (one undo step). Failed jobs leave their text alone.
    fn apply_batch(&self, bt: Batch) {
        let mut failed = Vec::new();
        self.rt.as_command(|| {
            let mut ed = self.rt.editor.borrow_mut();
            let Some(view) = ed.view_for_buffer(bt.buf) else {
                return;
            };
            let doc = ed.buffers[&bt.buf].text.clone();
            let mut changes = Vec::new();
            for ((mark, out, res), trim) in bt.slots.iter().zip(&bt.trims) {
                let Some((s, e)) = ed.buffers[&bt.buf].marks.get(*mark) else {
                    continue;
                };
                match res {
                    Some(Ok(0)) => {
                        let mut out = out.clone();
                        if *trim && out.ends_with('\n') {
                            out.pop();
                        }
                        changes.push((s, e, Some(out)));
                    }
                    Some(Ok(c)) => {
                        failed.push(format!("exit {c}: {}", out.lines().next().unwrap_or("")))
                    }
                    Some(Err(err)) => failed.push(err.clone()),
                    None => {}
                }
            }
            changes.sort_by_key(|c| (c.0, c.1));
            if !changes.is_empty() {
                ed.apply_to(view, Transaction::change(&doc, changes));
            }
            for (mark, _, _) in &bt.slots {
                if let Some(b) = ed.buffers.get_mut(&bt.buf) {
                    b.marks.remove(*mark);
                }
            }
        });
        let mut ed = self.rt.editor.borrow_mut();
        if failed.is_empty() {
            ed.info(format!("`{}` done", bt.command));
        } else {
            ed.error(format!(
                "`{}` failed for {} selection(s), left unchanged: {}",
                bt.command,
                failed.len(),
                failed.join("; ")
            ));
        }
    }
}
