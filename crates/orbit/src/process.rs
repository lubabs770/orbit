//! Process buffers (M4a): REPLs, servers and `tail -f` live in buffers.
//! Decisions: docs/superpowers/specs/M4-proposal.md (Sam, 2026-12-22).
//!
//! - On Unix the program gets a real terminal (a PTY from `openpty`), so
//!   REPLs prompt and don't buffer their output. The buffer stays plain
//!   text: colour and cursor codes are stripped. On Windows it gets pipes
//!   for now (like M2 jobs), so REPLs may need their interactive flag
//!   (`python -i`).
//! - Comint style: everything after the last output is your input line.
//!   `Enter` (insert mode) sends it, `Alt-p`/`Alt-n` walk the history,
//!   `Ctrl-c`/`Ctrl-d` go to the program.
//! - Closing the buffer kills the process group; `:q` with live ones asks
//!   once.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender, SyncSender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use orbit_core::editor::BufferId;
use orbit_core::selection::{Range, Selection};
use orbit_core::{Editor, Key, KeyCode, Mode, Rope, Transaction};
use orbit_lua::Runtime;

pub const COMMANDS: &[(&str, &str)] = &[
    (
        "process.open",
        "run a program in a process buffer: process.open [command] (default: your shell)",
    ),
    (
        "process.send_input",
        "send the input line to this buffer's program",
    ),
    ("process.history_prev", "previous input line"),
    ("process.history_next", "next input line"),
    ("process.interrupt", "send Ctrl-c to this buffer's program"),
    (
        "process.eof",
        "send Ctrl-d (end of input) to this buffer's program",
    ),
    ("process.kill", "stop this buffer's program"),
];

/// Lines a process buffer keeps; older ones are dropped as output arrives.
// ponytail: fixed cap; an option if someone needs longer transcripts
const MAX_LINES: usize = 20_000;
/// Longest one poll may spend applying output.
const POLL_BUDGET: Duration = Duration::from_millis(10);
/// How long after sending an echo of it is expected.
const ECHO_WAIT: Duration = Duration::from_secs(1);
/// Chunks buffered before reader threads wait.
const BACKLOG: usize = 1024;

enum Msg {
    /// Output, and when it arrived (the echo window counts from then, not
    /// from when the editor got round to it).
    Out(BufferId, Vec<u8>, Instant),
    Exit(BufferId, Result<i32, String>),
}

struct Proc {
    command: String,
    pid: u32,
    /// Bytes for the program's input, written by a thread (a program that
    /// isn't reading must never block the editor); `None` after Ctrl-d on
    /// pipes.
    input: Option<Sender<Vec<u8>>>,
    /// The PTY, for asking which process group is in the foreground.
    #[cfg(unix)]
    master: std::os::fd::OwnedFd,
    pty: bool,
    /// Set once the program has been waited for: its pid may be reused.
    reaped: Arc<AtomicBool>,
    /// Insertion point for output; the text after it is the input line.
    mark: u64,
    strip: Strip,
    /// What the terminal will echo back for the last input sent.
    echo: String,
    /// When `echo` was set: an echo comes back at once or not at all.
    echo_at: Instant,
    /// An incomplete UTF-8 sequence from the last chunk.
    partial: Vec<u8>,
    history: Vec<String>,
    hist: Option<usize>,
    exited: bool,
    /// Output wanted elsewhere (runbook sessions), in order.
    captures: std::collections::VecDeque<Capture>,
}

/// What a capture got, waiting for its buffer to leave insert mode.
type Held = (Capture, String);

/// Output to collect until a line ending in `sentinel`, then insert at
/// `mark` in `target` (folded with the line above when longer than
/// `fold_over` lines).
struct Capture {
    sentinel: String,
    text: String,
    target: BufferId,
    mark: u64,
    fold_over: usize,
    /// Deleted once delivered (the block's temporary file).
    cleanup: Option<std::path::PathBuf>,
}

/// Splits `text` at the first line ending in `sentinel`: (the output
/// before it, what came after). Output with no final newline (`printf
/// hi`) shares the sentinel's line; it's kept, with a newline added.
fn split_at_sentinel(text: &str, sentinel: &str) -> Option<(String, String)> {
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let body = line.trim_end();
        if line.ends_with('\n') && body.ends_with(sentinel) {
            let mut out = text[..start].to_string();
            let before = &body[..body.len() - sentinel.len()];
            if !before.is_empty() {
                out.push_str(before);
                out.push('\n');
            }
            return Some((out, text[start + line.len()..].to_string()));
        }
        start += line.len();
    }
    None
}

pub struct Procs {
    procs: HashMap<BufferId, Proc>,
    tx: SyncSender<Msg>,
    rx: Receiver<Msg>,
    wake: Arc<dyn Fn() + Send + Sync>,
    woken: Arc<AtomicBool>,
    held: Vec<Held>,
}

impl Default for Procs {
    fn default() -> Self {
        let (tx, rx) = sync_channel(BACKLOG);
        Procs {
            procs: HashMap::new(),
            tx,
            rx,
            wake: Arc::new(|| {}),
            woken: Arc::new(AtomicBool::new(false)),
            held: Vec::new(),
        }
    }
}

impl Drop for Procs {
    /// Nothing outlives the editor: hang up, give programs a moment, then
    /// kill what is left.
    fn drop(&mut self) {
        let live: Vec<&Proc> = self.procs.values().filter(|p| !p.exited).collect();
        for p in &live {
            hang_up(p);
        }
        if !live.is_empty() {
            std::thread::sleep(GRACE);
        }
        for p in live {
            if !p.reaped.load(Ordering::Acquire) {
                crate::jobs::kill_tree(p.pid);
            }
        }
    }
}

/// How long a hung-up program gets before it is killed.
const GRACE: Duration = Duration::from_millis(300);

/// The terminal's foreground process group (the job you'd Ctrl-c).
#[cfg(unix)]
fn foreground(p: &Proc) -> Option<i32> {
    use std::os::fd::AsRawFd;
    // SAFETY: plain ioctl wrapper on an fd we own.
    let g = unsafe { libc::tcgetpgrp(p.master.as_raw_fd()) };
    (g > 0).then_some(g)
}

/// SIGHUP to the foreground job and the program's own group, as a closing
/// terminal does: shells pass it on to their background jobs.
fn hang_up(p: &Proc) {
    if p.reaped.load(Ordering::Acquire) {
        return;
    }
    #[cfg(unix)]
    // SAFETY: plain syscalls; negative pids target process groups.
    unsafe {
        if let Some(g) = foreground(p) {
            libc::kill(-g, libc::SIGHUP);
        }
        libc::kill(-(p.pid as i32), libc::SIGHUP);
    }
    #[cfg(not(unix))]
    crate::jobs::kill_tree(p.pid);
}

/// Hangs up, then kills the group if the program is still there.
fn stop(p: &Proc) {
    hang_up(p);
    let (pid, reaped) = (p.pid, p.reaped.clone());
    std::thread::spawn(move || {
        std::thread::sleep(GRACE);
        if !reaped.load(Ordering::Acquire) {
            crate::jobs::kill_tree(pid);
        }
    });
}

/// Removes terminal control sequences and control characters, keeping
/// state across chunks. `\r\n` becomes `\n`; a lone `\r` (a progress bar
/// redrawing its line) is kept for `insert_output` to start the line over.
#[derive(Default)]
pub struct Strip {
    state: StripState,
    /// A carriage return waiting to see if a newline follows.
    cr: bool,
}

#[derive(Default, PartialEq)]
enum StripState {
    #[default]
    Text,
    Esc,
    /// `ESC [`: parameters until a final byte.
    Csi,
    /// `ESC ]`, `ESC P`...: a string until BEL or `ESC \`.
    Str,
    StrEsc,
}

impl Strip {
    pub fn feed(&mut self, s: &str) -> String {
        use StripState::*;
        let mut out = String::with_capacity(s.len());
        for c in s.chars() {
            if self.state == Text {
                if c == '\r' {
                    self.cr = true;
                    continue;
                }
                if std::mem::take(&mut self.cr) && c != '\n' {
                    out.push('\r');
                }
            }
            self.state = match (&self.state, c) {
                (Text, '\x1b') => Esc,
                (Text, '\x08') => {
                    out.pop();
                    Text
                }
                (Text, '\n' | '\t') => {
                    out.push(c);
                    Text
                }
                (Text, c) if c.is_control() => Text,
                (Text, c) => {
                    out.push(c);
                    Text
                }
                (Esc, '[') => Csi,
                (Esc, ']' | 'P' | '_' | '^' | 'X') => Str,
                (Esc, _) => Text,
                (Csi, '\x40'..='\x7e') => Text,
                (Csi, _) => Csi,
                (Str, '\x07') => Text,
                (Str, '\x1b') => StrEsc,
                (Str, _) => Str,
                (StrEsc, '\\') => Text,
                (StrEsc, _) => Str,
            };
        }
        out
    }
}

/// Drops the start of `out` that repeats input we just sent (the
/// terminal's echo), consuming `echo` as it matches.
pub fn eat_echo(echo: &mut String, out: &str) -> String {
    if echo.is_empty() {
        return out.to_string();
    }
    if let Some(rest) = out.strip_prefix(echo.as_str()) {
        echo.clear();
        return rest.to_string();
    }
    if echo.starts_with(out) {
        echo.drain(..out.len());
        return String::new();
    }
    // the program said something else first: stop looking for the echo
    echo.clear();
    out.to_string()
}

/// Splits off the longest valid UTF-8 prefix, keeping an incomplete
/// trailing sequence in `partial` for the next chunk.
fn decode(partial: &mut Vec<u8>, bytes: &[u8]) -> String {
    partial.extend_from_slice(bytes);
    let cut = match std::str::from_utf8(partial) {
        Ok(_) => partial.len(),
        Err(e) if e.error_len().is_none() => e.valid_up_to(),
        Err(_) => partial.len(),
    };
    let rest = partial.split_off(cut);
    let s = String::from_utf8_lossy(partial).into_owned();
    *partial = rest;
    s
}

/// A running program: its pid, input, and output as readers.
struct Spawned {
    pid: u32,
    writer: Box<dyn Write + Send>,
    readers: Vec<Box<dyn Read + Send>>,
    child: std::process::Child,
    #[cfg(unix)]
    master: std::os::fd::OwnedFd,
    pty: bool,
}

#[cfg(unix)]
fn spawn(command: &str, cwd: &std::path::Path) -> Result<Spawned, String> {
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;

    let (mut master, mut slave) = (0, 0);
    let mut size = libc::winsize {
        ws_row: 40,
        ws_col: 120,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: openpty writes two fds into the given ints; null name and
    // termios ask for defaults.
    let r = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::addr_of_mut!(size),
        )
    };
    if r != 0 {
        return Err(format!("openpty: {}", std::io::Error::last_os_error()));
    }
    // SAFETY: openpty just returned these fds; we own them from here on.
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    // nothing else we spawn may inherit them (a stray copy of the slave
    // keeps the reader from ever seeing the end); the child's 0/1/2 are
    // dups, which don't carry the flag
    for fd in [&master, &slave] {
        use std::os::fd::AsRawFd;
        // SAFETY: plain fcntl on an fd we own.
        if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(format!("pty: {}", std::io::Error::last_os_error()));
        }
    }
    let dup = |fd: &OwnedFd| fd.try_clone().map_err(|e| e.to_string());
    let mut cmd = command_for(command);
    cmd.current_dir(cwd)
        .stdin(Stdio::from(dup(&slave)?))
        .stdout(Stdio::from(dup(&slave)?))
        .stderr(Stdio::from(dup(&slave)?));
    // SAFETY: setsid and ioctl are async-signal-safe; this runs in the
    // child between fork and exec.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            // the PTY becomes the controlling terminal: Ctrl-c reaches the
            // foreground program
            #[allow(clippy::useless_conversion)]
            if libc::ioctl(0, libc::TIOCSCTTY.into(), 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = cmd.spawn().map_err(|e| format!("{command}: {e}"))?;
    drop(slave);
    let reader = std::fs::File::from(dup(&master)?);
    let writer = std::fs::File::from(dup(&master)?);
    Ok(Spawned {
        pid: child.id(),
        writer: Box::new(writer),
        readers: vec![Box::new(reader)],
        child,
        master,
        pty: true,
    })
}

#[cfg(not(unix))]
fn spawn(command: &str, cwd: &std::path::Path) -> Result<Spawned, String> {
    use std::process::Stdio;
    let mut child = command_for(command)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{command}: {e}"))?;
    let writer = Box::new(child.stdin.take().expect("piped"));
    let readers: Vec<Box<dyn Read + Send>> = vec![
        Box::new(child.stdout.take().expect("piped")),
        Box::new(child.stderr.take().expect("piped")),
    ];
    Ok(Spawned {
        pid: child.id(),
        writer,
        readers,
        child,
        pty: false,
    })
}

/// The shell command for a process buffer: plain output, and a variable
/// a shell config can test (like Emacs's `INSIDE_EMACS`) to skip plugins
/// that redraw the line.
fn command_for(command: &str) -> std::process::Command {
    let mut c = crate::jobs::shell_command(command);
    c.env("INSIDE_ORBIT", "1").env("PYTHON_BASIC_REPL", "1");
    c
}

/// The interactive shell: `$SHELL` (Unix), `cmd` (Windows).
fn default_shell() -> String {
    if cfg!(windows) {
        return "cmd".into();
    }
    std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/sh".into())
}

impl Procs {
    pub fn set_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        let woken = self.woken.clone();
        self.wake = Arc::new(move || {
            if !woken.swap(true, Ordering::AcqRel) {
                wake();
            }
        });
    }

    /// Starts `command` in a new process buffer and returns it. The buffer
    /// is shown in a split, focused when `focus`.
    pub fn open(
        &mut self,
        ed: &mut Editor,
        command: &str,
        cwd: Option<PathBuf>,
        focus: bool,
    ) -> Result<BufferId, String> {
        let command = match command.trim() {
            "" => default_shell(),
            c => c.to_string(),
        };
        let cwd = cwd.unwrap_or_else(|| {
            let cur = ed.buffer().id;
            crate::shell::buffer_cwd(ed, cur)
        });
        let s = spawn(&command, &cwd)?;
        let buf = ed.new_buffer(Rope::new(), None);
        let back = ed.focus;
        ed.run_native("window.split_v", &vec![])?;
        ed.show_buffer(buf);
        if !focus {
            ed.focus = back;
        }
        let b = ed.buffers.get_mut(&buf).expect("just made");
        b.kind = Some("process".into());
        b.title = Some(format!("*{command}*"));
        b.live = true;
        b.cwd = Some(cwd);
        let mark = b.marks.add(0, 0);
        let Spawned {
            pid,
            mut writer,
            readers,
            mut child,
            #[cfg(unix)]
            master,
            pty,
        } = s;
        let (input, input_rx) = channel::<Vec<u8>>();
        std::thread::spawn(move || {
            for bytes in input_rx {
                if writer
                    .write_all(&bytes)
                    .and_then(|_| writer.flush())
                    .is_err()
                {
                    break;
                }
            }
        });
        let left = Arc::new(AtomicUsize::new(readers.len()));
        for mut r in readers {
            let (tx, wake, left) = (self.tx.clone(), self.wake.clone(), left.clone());
            std::thread::spawn(move || {
                let mut chunk = [0u8; 8192];
                loop {
                    match r.read(&mut chunk) {
                        Ok(n) if n > 0 => {
                            if tx
                                .send(Msg::Out(buf, chunk[..n].to_vec(), Instant::now()))
                                .is_err()
                            {
                                break;
                            }
                            wake();
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                        // end, or EIO: a PTY says that once nobody holds it
                        _ => break,
                    }
                }
                left.fetch_sub(1, Ordering::AcqRel);
            });
        }
        // the exit is noticed even when a background job still holds the
        // terminal (`sleep 300 & exit`)
        let reaped = Arc::new(AtomicBool::new(false));
        let (tx, wake, done) = (self.tx.clone(), self.wake.clone(), reaped.clone());
        std::thread::spawn(move || {
            let code = child
                .wait()
                .map(|s| s.code().unwrap_or(-1))
                .map_err(|e| e.to_string());
            done.store(true, Ordering::Release);
            // let the last output arrive before the exit line
            let end = Instant::now() + Duration::from_millis(300);
            while left.load(Ordering::Acquire) > 0 && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(5));
            }
            let _ = tx.send(Msg::Exit(buf, code));
            wake();
        });
        self.procs.insert(
            buf,
            Proc {
                command,
                pid,
                input: Some(input),
                #[cfg(unix)]
                master,
                pty,
                reaped,
                mark,
                strip: Strip::default(),
                echo: String::new(),
                echo_at: Instant::now(),
                partial: Vec::new(),
                history: Vec::new(),
                hist: None,
                exited: false,
                captures: Default::default(),
            },
        );
        Ok(buf)
    }

    /// (buffer, command, running) for every process buffer still open.
    pub fn list(&self) -> Vec<(BufferId, String, bool)> {
        let mut v: Vec<_> = self
            .procs
            .iter()
            .map(|(b, p)| (*b, p.command.clone(), !p.exited))
            .collect();
        v.sort();
        v
    }

    pub fn is_process(&self, buf: BufferId) -> bool {
        self.procs.contains_key(&buf)
    }

    /// A process buffer whose program still runs.
    pub fn is_running(&self, buf: BufferId) -> bool {
        self.procs.get(&buf).is_some_and(|p| !p.exited)
    }

    fn write(&mut self, buf: BufferId, bytes: &[u8]) -> Result<(), String> {
        let p = self.procs.get_mut(&buf).ok_or("not a process buffer")?;
        if p.exited {
            return Err("the program has exited".into());
        }
        let w = p.input.as_ref().ok_or("input is closed")?;
        w.send(bytes.to_vec()).map_err(|_| "input is closed".into())
    }

    /// Sends the input line (everything after the last output) and keeps
    /// it in the transcript.
    pub fn send_input(&mut self, ed: &mut Editor, buf: BufferId) -> Result<(), String> {
        let p = self.procs.get(&buf).ok_or("not a process buffer")?;
        let b = &ed.buffers[&buf];
        let (start, _) = b.marks.get(p.mark).ok_or("process buffer lost its mark")?;
        let len = b.text.len_chars();
        let input = b.text.slice(start..len).to_string();
        let line = input.strip_suffix('\n').unwrap_or(&input).to_string();
        self.send_text(ed, buf, &line, false)
    }

    /// Sends `text` as one or more input lines: it replaces the input line
    /// in the transcript, then goes to the program.
    pub fn send_text(
        &mut self,
        ed: &mut Editor,
        buf: BufferId,
        text: &str,
        keep_input: bool,
    ) -> Result<(), String> {
        let p = self.procs.get(&buf).ok_or("not a process buffer")?;
        if p.exited {
            return Err("the program has exited".into());
        }
        let b = &ed.buffers[&buf];
        let (start, _) = b.marks.get(p.mark).ok_or("process buffer lost its mark")?;
        let len = b.text.len_chars();
        // text sent from elsewhere goes in before what you were typing
        let keep = if keep_input {
            b.text.slice(start..len).to_string()
        } else {
            String::new()
        };
        let shown = format!("{text}\n");
        let txn = Transaction::change(&b.text, [(start, len, Some(format!("{shown}{keep}")))]);
        ed.apply_to_buffer(buf, txn);
        let end = start + shown.chars().count();
        let b = ed.buffers.get_mut(&buf).expect("exists");
        b.marks.set(p.mark, end, end);
        let total = b.text.len_chars();
        put_cursor(ed, buf, if keep_input { total } else { end });
        let p = self.procs.get_mut(&buf).expect("exists");
        if !text.trim().is_empty() && p.history.last().map(String::as_str) != Some(text) {
            p.history.push(text.to_string());
        }
        p.hist = None;
        let (pty, newline) = if p.pty { (true, "\r") } else { (false, "\n") };
        if pty {
            p.echo.push_str(&shown);
            p.echo_at = Instant::now();
        }
        let bytes: String = text.split('\n').map(|l| format!("{l}{newline}")).collect();
        self.write(buf, bytes.as_bytes())
    }

    /// Replaces the input line with the previous (`back`) or next history
    /// entry.
    pub fn history(&mut self, ed: &mut Editor, buf: BufferId, back: bool) -> Result<(), String> {
        let p = self.procs.get_mut(&buf).ok_or("not a process buffer")?;
        if p.history.is_empty() {
            return Ok(());
        }
        let n = p.history.len();
        p.hist = match (p.hist, back) {
            (None, true) => Some(n - 1),
            (None, false) => return Ok(()),
            (Some(i), true) => Some(i.saturating_sub(1)),
            (Some(i), false) if i + 1 < n => Some(i + 1),
            (Some(_), false) => None,
        };
        let line = p.hist.map(|i| p.history[i].clone()).unwrap_or_default();
        let b = &ed.buffers[&buf];
        let (start, _) = b.marks.get(p.mark).ok_or("process buffer lost its mark")?;
        let len = b.text.len_chars();
        let end = start + line.chars().count();
        let txn = Transaction::change(&b.text, [(start, len, Some(line))]);
        ed.apply_to_buffer(buf, txn);
        put_cursor(ed, buf, end);
        Ok(())
    }

    /// Collects `buf`'s next output up to a line ending in `sentinel` and
    /// inserts it in the current buffer before line `line` (0-based).
    pub fn capture(
        &mut self,
        ed: &mut Editor,
        buf: BufferId,
        sentinel: &str,
        line: usize,
        fold_over: usize,
        cleanup: Option<std::path::PathBuf>,
    ) -> Result<(), String> {
        let p = self.procs.get_mut(&buf).ok_or("not a process buffer")?;
        if p.exited {
            return Err("the program has exited".into());
        }
        let target = ed.buffer_mut();
        let at = target
            .text
            .line_to_char(line.min(target.text.len_lines() - 1));
        let mark = target.marks.add(at, at);
        p.captures.push_back(Capture {
            sentinel: sentinel.to_string(),
            text: String::new(),
            target: target.id,
            mark,
            fold_over,
            cleanup,
        });
        Ok(())
    }

    /// Forgets captures waiting to go in `target` between chars `from` and
    /// `to` (a block run again replaces its output).
    pub fn cancel_captures(&mut self, ed: &Editor, target: BufferId, from: usize, to: usize) {
        let Some(b) = ed.buffers.get(&target) else {
            return;
        };
        let inside = |c: &Capture| {
            c.target == target
                && b.marks
                    .get(c.mark)
                    .is_some_and(|(s, _)| from <= s && s <= to)
        };
        for p in self.procs.values_mut() {
            p.captures.retain(|c| {
                let drop = inside(c);
                if drop {
                    if let Some(f) = &c.cleanup {
                        let _ = std::fs::remove_file(f);
                    }
                }
                !drop
            });
        }
        self.held.retain(|(c, _)| !inside(c));
    }

    /// Ctrl-c (`interrupt`) or Ctrl-d.
    pub fn control(&mut self, buf: BufferId, interrupt: bool) -> Result<(), String> {
        let p = self.procs.get_mut(&buf).ok_or("not a process buffer")?;
        #[cfg(unix)]
        if interrupt && !p.exited {
            // straight to the foreground job, even while input is queued
            if let Some(g) = foreground(p) {
                // SAFETY: plain syscall to a process group.
                unsafe { libc::kill(-g, libc::SIGINT) };
                return Ok(());
            }
        }
        if p.pty {
            return self.write(buf, if interrupt { b"\x03" } else { b"\x04" });
        }
        if interrupt {
            return Err(
                "Ctrl-c needs a terminal (not on Windows yet): :process-kill stops it".into(),
            );
        }
        p.input = None; // end of input
        Ok(())
    }

    pub fn kill(&mut self, buf: BufferId) -> Result<(), String> {
        let p = self.procs.get(&buf).ok_or("not a process buffer")?;
        if !p.exited {
            stop(p);
        }
        Ok(())
    }

    /// Applies output that arrived; kills the programs of closed buffers.
    /// Returns whether anything changed.
    pub fn poll(&mut self, ed: &mut Editor) -> bool {
        self.woken.store(false, Ordering::Release);
        let closed: Vec<BufferId> = self
            .procs
            .keys()
            .filter(|b| !ed.buffers.contains_key(b))
            .copied()
            .collect();
        for b in &closed {
            if let Some(p) = self.procs.remove(b) {
                if !p.exited {
                    stop(&p);
                }
            }
        }
        let mut any = !closed.is_empty();
        // output held while you typed goes in once insert mode ends
        for (c, out) in std::mem::take(&mut self.held) {
            any |= place(ed, &mut self.held, c, out);
        }
        let start = Instant::now();
        while start.elapsed() < POLL_BUDGET {
            let Ok(msg) = self.rx.try_recv() else {
                return any;
            };
            any = true;
            match msg {
                Msg::Out(buf, bytes, at) => {
                    let Some(p) = self.procs.get_mut(&buf) else {
                        continue;
                    };
                    let text = decode(&mut p.partial, &bytes);
                    let text = p.strip.feed(&text);
                    if at.saturating_duration_since(p.echo_at) > ECHO_WAIT {
                        p.echo.clear();
                    }
                    let text = eat_echo(&mut p.echo, &text);
                    insert_output(ed, buf, p.mark, &text);
                    let mut more = text;
                    while let Some(c) = p.captures.front_mut() {
                        c.text.push_str(&more);
                        let Some((out, rest)) = split_at_sentinel(&c.text, &c.sentinel) else {
                            break;
                        };
                        let c = p.captures.pop_front().expect("front exists");
                        place(ed, &mut self.held, c, out);
                        more = rest;
                    }
                }
                Msg::Exit(buf, code) => {
                    let Some(p) = self.procs.get_mut(&buf) else {
                        continue;
                    };
                    p.exited = true;
                    // what sessions were waiting for won't come now
                    for mut c in std::mem::take(&mut p.captures) {
                        let mut out = std::mem::take(&mut c.text);
                        if !out.is_empty() && !out.ends_with('\n') {
                            out.push('\n');
                        }
                        out.push_str("[session ended]\n");
                        place(ed, &mut self.held, c, out);
                    }
                    let note = match code {
                        Ok(c) => format!("[exited {c}]\n"),
                        Err(e) => format!("[exited: {e}]\n"),
                    };
                    let at_line_start = ed.buffers.get(&buf).is_some_and(|b| {
                        let (pos, _) = b.marks.get(p.mark).unwrap_or((0, 0));
                        pos == 0 || b.text.char(pos - 1) == '\n'
                    });
                    let note = if at_line_start {
                        note
                    } else {
                        format!("\n{note}")
                    };
                    insert_output(ed, buf, p.mark, &note);
                    if let Some(b) = ed.buffers.get_mut(&buf) {
                        b.live = false;
                    }
                }
            }
        }
        // more waiting: come back after the redraw
        (self.wake)();
        any
    }
}

/// Puts captured output in its place now, or holds it while its buffer
/// is in the middle of an insert (so it doesn't join your undo step).
/// Returns whether it went in.
fn place(ed: &mut Editor, held: &mut Vec<Held>, c: Capture, out: String) -> bool {
    if ed
        .buffers
        .get(&c.target)
        .is_some_and(|b| b.history.in_group())
    {
        held.push((c, out));
        return false;
    }
    deliver(ed, &c, &out);
    true
}

/// Puts captured output in its place, folding it when long.
fn deliver(ed: &mut Editor, c: &Capture, out: &str) {
    if let Some(f) = &c.cleanup {
        let _ = std::fs::remove_file(f);
    }
    let Some(b) = ed.buffers.get(&c.target) else {
        return;
    };
    let Some((at, _)) = b.marks.get(c.mark) else {
        return;
    };
    // a lone \r starts its line over (progress bars): keep what's left
    let out: String = out
        .split_inclusive('\n')
        .map(|l| match l.trim_end_matches('\n').rfind('\r') {
            Some(i) => &l[i + 1..],
            None => l,
        })
        .collect();
    let txn = Transaction::change(&b.text, [(at, at, Some(out.clone()))]);
    ed.apply_to_buffer(c.target, txn);
    let b = ed.buffers.get_mut(&c.target).expect("exists");
    b.marks.remove(c.mark);
    b.fold_if_long(at, at + out.chars().count(), c.fold_over);
    ed.events.push(orbit_core::EditorEvent::JobFinished {
        buffer: c.target,
        command: c.sentinel.clone(),
        code: 0,
    });
}

/// Puts the cursor at `pos` in the window showing `buf`: the focused one
/// if it does.
fn put_cursor(ed: &mut Editor, buf: BufferId, pos: usize) {
    let v = if ed.view().buffer == buf {
        Some(ed.focus)
    } else {
        ed.view_for_buffer(buf)
    };
    if let Some(v) = v {
        ed.views.get_mut(&v).expect("view exists").selection = Selection::point(pos);
    }
}

/// Inserts program output at the mark, before the input line; cursors in
/// the input line (or at the very end) move along with it.
fn insert_output(ed: &mut Editor, buf: BufferId, mark: u64, text: &str) {
    let Some(b) = ed.buffers.get(&buf) else {
        return;
    };
    if text.is_empty() {
        return;
    }
    let Some((pos, _)) = b.marks.get(mark) else {
        return;
    };
    // a lone \r starts the line over (like Emacs comint): rebuild the
    // output's last line with the new text, and replace it whole
    let line_start = b.text.line_to_char(b.text.char_to_line(pos));
    let mut new = b.text.slice(line_start..pos).to_string();
    for (i, part) in text.split('\r').enumerate() {
        if i > 0 {
            new.truncate(new.rfind('\n').map_or(0, |n| n + 1));
        }
        new.push_str(part);
    }
    let n = new.chars().count();
    let old = pos - line_start;
    let before: Vec<_> = ed
        .views
        .values()
        .filter(|v| v.buffer == buf)
        .map(|v| (v.id, v.selection.clone()))
        .collect();
    let txn = Transaction::change(&b.text, [(line_start, pos, Some(new))]);
    ed.apply_to_buffer(buf, txn);
    let shift = |x: usize| match x {
        x if x >= pos => x + n - old,
        x if x > line_start => x.min(line_start + n),
        x => x,
    };
    for (v, sel) in before {
        let sel = sel.transform(|r| Range::new(shift(r.anchor), shift(r.head)));
        ed.views.get_mut(&v).unwrap().selection = sel;
    }
    let b = ed.buffers.get_mut(&buf).expect("exists");
    b.marks.set(mark, line_start + n, line_start + n);
    // keep the transcript bounded
    let lines = b.text.len_lines();
    if lines > MAX_LINES {
        let cut = b.text.line_to_char(lines - MAX_LINES);
        let txn = Transaction::change(&b.text, [(0, cut, None)]);
        ed.apply_to_buffer(buf, txn);
    }
}

/// Runs a host command from this module; `None` if `name` isn't ours.
pub fn run(
    rt: &Runtime,
    procs: &RefCell<Procs>,
    name: &str,
    args: &orbit_core::Args,
) -> Option<Result<(), String>> {
    if !name.starts_with("process.") {
        return None;
    }
    let mut ed = rt.editor.borrow_mut();
    let mut p = procs.borrow_mut();
    let buf = ed.buffer().id;
    Some(match name {
        "process.open" => p.open(&mut ed, &args.join(" "), None, true).map(|_| {
            ed.set_mode(Mode::Insert);
        }),
        "process.send_input" => p.send_input(&mut ed, buf),
        "process.history_prev" => p.history(&mut ed, buf, true),
        "process.history_next" => p.history(&mut ed, buf, false),
        "process.interrupt" => p.control(buf, true),
        "process.eof" => p.control(buf, false),
        "process.kill" => p.kill(buf),
        other => Err(format!("{other}: not available")),
    })
}

/// The command a key runs in a process buffer, before the keymap sees it.
pub fn key_command(procs: &Procs, ed: &Editor, key: &Key) -> Option<&'static str> {
    if !procs.is_running(ed.buffer().id) || !ed.pending_keys.is_empty() || ed.prompt.is_some() {
        return None;
    }
    let (ctrl, alt) = (key.mods.ctrl, key.mods.alt);
    let insert = ed.mode == Mode::Insert;
    Some(match key.code {
        KeyCode::Enter if insert && !ctrl && !alt => "process.send_input",
        KeyCode::Char('p') if alt && insert => "process.history_prev",
        KeyCode::Char('n') if alt && insert => "process.history_next",
        KeyCode::Char('c') if ctrl => "process.interrupt",
        KeyCode::Char('d') if ctrl && insert => "process.eof",
        _ => return None,
    })
}

/// `orbit.process`: open, send, list.
pub fn lua_api(rt: &Runtime, procs: &Rc<RefCell<Procs>>) -> mlua::Result<()> {
    let lua = &rt.lua;
    let t = lua.create_table()?;
    let gone = || mlua::Error::runtime("editor gone");
    let (ed, p) = (Rc::downgrade(&rt.editor), procs.clone());
    t.set(
        "open",
        lua.create_function(
            move |_, (cmd, opts): (Option<String>, Option<mlua::Table>)| {
                let ed = ed.upgrade().ok_or_else(gone)?;
                let focus = opts
                    .as_ref()
                    .and_then(|o| o.get::<Option<bool>>("focus").ok().flatten())
                    .unwrap_or(true);
                let cwd = opts
                    .as_ref()
                    .and_then(|o| o.get::<Option<String>>("cwd").ok().flatten())
                    .map(PathBuf::from);
                let r = p.borrow_mut().open(
                    &mut ed.borrow_mut(),
                    cmd.as_deref().unwrap_or(""),
                    cwd,
                    focus,
                );
                r.map_err(mlua::Error::runtime)
            },
        )?,
    )?;
    let (ed, p) = (Rc::downgrade(&rt.editor), procs.clone());
    t.set(
        "send",
        lua.create_function(move |_, (buf, text): (BufferId, String)| {
            let ed = ed.upgrade().ok_or_else(gone)?;
            let r = p
                .borrow_mut()
                .send_text(&mut ed.borrow_mut(), buf, &text, true);
            r.map_err(mlua::Error::runtime)
        })?,
    )?;
    let (ed, p) = (Rc::downgrade(&rt.editor), procs.clone());
    t.set(
        "capture",
        lua.create_function(
            move |_,
                  (buf, sentinel, line, fold_over, file): (
                BufferId,
                String,
                usize,
                Option<usize>,
                Option<String>,
            )| {
                let ed = ed.upgrade().ok_or_else(gone)?;
                let r = p.borrow_mut().capture(
                    &mut ed.borrow_mut(),
                    buf,
                    &sentinel,
                    line.saturating_sub(1),
                    fold_over.unwrap_or(usize::MAX),
                    file.filter(|f| !f.is_empty()).map(Into::into),
                );
                r.map_err(mlua::Error::runtime)
            },
        )?,
    )?;
    let (ed, p) = (Rc::downgrade(&rt.editor), procs.clone());
    t.set(
        "cancel_captures",
        lua.create_function(move |_, (first, last): (usize, usize)| {
            let ed = ed.upgrade().ok_or_else(gone)?;
            let ed = ed.borrow();
            let b = ed.buffer();
            let n = b.text.len_lines();
            let from = b.text.line_to_char(first.saturating_sub(1).min(n - 1));
            let to = b.text.line_to_char(last.min(n - 1));
            p.borrow_mut().cancel_captures(&ed, b.id, from, to);
            Ok(())
        })?,
    )?;
    let p = procs.clone();
    t.set(
        "list",
        lua.create_function(move |lua, ()| {
            let out = lua.create_table()?;
            for (buf, command, running) in p.borrow().list() {
                let e = lua.create_table()?;
                e.set("buffer", buf)?;
                e.set("command", command)?;
                e.set("running", running)?;
                out.push(e)?;
            }
            Ok(out)
        })?,
    )?;
    lua.globals().get::<mlua::Table>("orbit")?.set("process", t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_removes_codes_across_chunks() {
        let mut s = Strip::default();
        assert_eq!(s.feed("\x1b[1;32mok\x1b[0m\r\n"), "ok\n");
        assert_eq!(s.feed("a\x1b["), "a");
        assert_eq!(s.feed("31mb"), "b", "a CSI split across chunks");
        assert_eq!(s.feed("\x1b]0;title\x07c"), "c", "OSC ends at BEL");
        assert_eq!(s.feed("\x1b]0;t\x1b\\d"), "d", "OSC ends at ST");
        assert_eq!(s.feed("ab\x08c\x07\tz"), "ac\tz");
        assert_eq!(s.feed("10%\r20%\r"), "10%\r20%", "a lone CR is kept");
        assert_eq!(
            s.feed("\ndone\r\r\n"),
            "\ndone\n",
            "CRs before a newline go"
        );
    }

    #[test]
    fn echo_is_eaten_once() {
        let mut echo = "1+1\n".to_string();
        assert_eq!(eat_echo(&mut echo, "1+"), "");
        assert_eq!(eat_echo(&mut echo, "1\n2\n"), "2\n");
        assert_eq!(eat_echo(&mut echo, "1+1\n"), "1+1\n", "only once");
        let mut echo = "ls\n".to_string();
        assert_eq!(eat_echo(&mut echo, "error\n"), "error\n");
        assert!(echo.is_empty(), "a mismatch stops looking");
    }

    #[test]
    fn sentinel_splits_on_a_whole_line() {
        let s = |a: &str, b: &str| Some((a.to_string(), b.to_string()));
        assert_eq!(
            split_at_sentinel("a\nb\n<<s>>\nrest", "<<s>>"),
            s("a\nb\n", "rest")
        );
        assert_eq!(
            split_at_sentinel("a\n<<s>>", "<<s>>"),
            None,
            "wait for the newline"
        );
        assert_eq!(
            split_at_sentinel("hello<<s>>\n", "<<s>>"),
            s("hello\n", ""),
            "printf hello"
        );
    }

    #[test]
    fn decode_keeps_split_utf8() {
        let mut partial = Vec::new();
        let bytes = "é!".as_bytes();
        assert_eq!(decode(&mut partial, &bytes[..1]), "");
        assert_eq!(decode(&mut partial, &bytes[1..]), "é!");
        assert!(partial.is_empty());
    }
}
