//! Shell jobs (M2 prototype): one child process per run, output streamed
//! back line by line over a channel, so the editor never blocks on it.
//!
//! Pipes, not a PTY: children see `TERM=dumb` and `NO_COLOR=1`, which keeps
//! output plain text. Interactive programs belong to M4 process buffers.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::Arc;

pub type JobId = u64;

#[derive(Debug, PartialEq, Eq)]
pub enum JobMsg {
    /// A chunk of output, whole lines when the program writes whole lines;
    /// `true` when it came from stderr.
    Out(JobId, String, bool),
    /// Exit code, or why it could not run / was killed.
    Done(JobId, Result<i32, String>),
}

#[derive(Debug, Clone)]
pub struct Spec {
    pub command: String,
    pub cwd: Option<PathBuf>,
    /// Written to the child's stdin, which is then closed.
    pub stdin: Option<String>,
}

/// `$SHELL -c` on Unix (fallback `/bin/sh`), `cmd /C` on Windows.
pub fn shell_command(command: &str) -> Command {
    #[cfg(windows)]
    let mut c = {
        use std::os::windows::process::CommandExt;
        let mut c = Command::new("cmd");
        // raw: cmd parses its own command line; MSVC quoting would mangle `"`
        c.arg("/C").raw_arg(command);
        c
    };
    #[cfg(not(windows))]
    let mut c = {
        let sh = std::env::var("SHELL")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "/bin/sh".into());
        let mut c = Command::new(sh);
        c.args(["-c", command]);
        c
    };
    c.env("TERM", "dumb")
        .env("NO_COLOR", "1")
        .env("CLICOLOR", "0");
    c
}

/// Messages buffered before job threads wait: bounds memory when a
/// program prints faster than the editor applies it.
const BACKLOG: usize = 4096;

/// Kills a job's whole process tree: the shell and whatever it started.
pub(crate) fn kill_tree(pid: u32) {
    #[cfg(unix)]
    // SAFETY: plain syscall; a negative pid targets the job's process group
    // (each job is spawned as its own group leader).
    unsafe {
        libc::kill(-(pid as i32), libc::SIGKILL);
    }
    #[cfg(windows)]
    let _ = Command::new("taskkill")
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

pub struct Jobs {
    tx: SyncSender<JobMsg>,
    rx: Receiver<JobMsg>,
    /// What job threads call: wakes the main loop at most once per poll.
    wake: Arc<dyn Fn() + Send + Sync>,
    /// The main loop's own wake-up, unthrottled.
    raw_wake: Arc<dyn Fn() + Send + Sync>,
    /// Set once a wake is in flight; cleared when a poll starts.
    woken: Arc<AtomicBool>,
    /// Messages made on the main thread (it must never block on `tx`).
    local: VecDeque<JobMsg>,
    next: JobId,
    /// Running jobs: command, process id, already killed.
    running: HashMap<JobId, (String, u32, bool)>,
    queued: VecDeque<(JobId, Spec)>,
    /// Most jobs run at once; the rest wait in `queued`.
    pub max: usize,
}

impl Default for Jobs {
    fn default() -> Self {
        let (tx, rx) = mpsc::sync_channel(BACKLOG);
        Jobs {
            tx,
            rx,
            wake: Arc::new(|| {}),
            raw_wake: Arc::new(|| {}),
            woken: Arc::new(AtomicBool::new(false)),
            local: VecDeque::new(),
            next: 0,
            running: HashMap::new(),
            queued: VecDeque::new(),
            max: std::thread::available_parallelism().map_or(4, |n| n.get()),
        }
    }
}

impl Jobs {
    /// Called from job threads after each message, to wake the main loop.
    pub fn set_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        let (raw, woken) = (wake.clone(), self.woken.clone());
        self.wake = Arc::new(move || {
            if !woken.swap(true, Ordering::AcqRel) {
                raw();
            }
        });
        self.raw_wake = wake;
    }

    /// Call before draining: the next job message wakes the loop again.
    pub fn begin_poll(&self) {
        self.woken.store(false, Ordering::Release);
    }

    /// Starts `spec`, or queues it past the concurrency cap. The id is
    /// returned either way; failures to start arrive as `Done(Err)`.
    pub fn spawn(&mut self, spec: Spec) -> JobId {
        self.next += 1;
        let id = self.next;
        if self.running.len() >= self.max {
            self.queued.push_back((id, spec));
        } else {
            self.start(id, spec);
        }
        id
    }

    fn start(&mut self, id: JobId, spec: Spec) {
        let mut cmd = shell_command(&spec.command);
        if let Some(d) = &spec.cwd {
            cmd.current_dir(d);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        cmd.stdin(if spec.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                self.local
                    .push_back(JobMsg::Done(id, Err(format!("{}: {e}", spec.command))));
                (self.raw_wake)();
                return;
            }
        };
        if let (Some(input), Some(mut stdin)) = (spec.stdin, child.stdin.take()) {
            std::thread::spawn(move || {
                let _ = stdin.write_all(input.as_bytes());
            });
        }
        let readers: Vec<(Box<dyn Read + Send>, bool)> = [
            child
                .stdout
                .take()
                .map(|s| (Box::new(s) as Box<dyn Read + Send>, false)),
            child
                .stderr
                .take()
                .map(|s| (Box::new(s) as Box<dyn Read + Send>, true)),
        ]
        .into_iter()
        .flatten()
        .collect();
        self.running.insert(id, (spec.command, child.id(), false));
        let (tx, wake) = (self.tx.clone(), self.wake.clone());
        std::thread::spawn(move || {
            let handles: Vec<_> = readers
                .into_iter()
                .map(|(r, is_err)| {
                    let (tx, wake) = (tx.clone(), wake.clone());
                    std::thread::spawn(move || {
                        let mut r = BufReader::new(r);
                        let mut buf = Vec::new();
                        while matches!(r.read_until(b'\n', &mut buf), Ok(n) if n > 0) {
                            let s = String::from_utf8_lossy(&buf).replace("\r\n", "\n");
                            buf.clear();
                            if tx.send(JobMsg::Out(id, s, is_err)).is_err() {
                                return;
                            }
                            wake();
                        }
                    })
                })
                .collect();
            for h in handles {
                let _ = h.join();
            }
            // the waiter owns the child; kill() goes by pid, never waits here
            let code = child
                .wait()
                .map(|s| s.code().unwrap_or(-1))
                .map_err(|e| e.to_string());
            let _ = tx.send(JobMsg::Done(id, code));
            wake();
        });
    }

    /// Next message from any job, without blocking. Starts queued jobs as
    /// running ones finish.
    pub fn try_recv(&mut self) -> Option<JobMsg> {
        let msg = match self.local.pop_front() {
            Some(m) => m,
            None => self.rx.try_recv().ok()?,
        };
        if let JobMsg::Done(id, _) = &msg {
            self.running.remove(id);
            while self.running.len() < self.max {
                let Some((id, spec)) = self.queued.pop_front() else {
                    break;
                };
                self.start(id, spec);
            }
        }
        Some(msg)
    }

    pub fn kill(&mut self, id: JobId) {
        // once: after the waiter reaps the shell its pid may be reused
        if let Some((_, pid, killed)) = self.running.get_mut(&id) {
            if !*killed {
                *killed = true;
                kill_tree(*pid);
            }
        }
        if let Some(i) = self.queued.iter().position(|(q, _)| *q == id) {
            self.queued.remove(i);
            self.local
                .push_back(JobMsg::Done(id, Err("cancelled".into())));
            (self.raw_wake)();
        }
    }

    /// Wakes the main loop (when a poll stopped early with work left).
    pub fn wake(&self) {
        (self.raw_wake)();
    }

    pub fn is_idle(&self) -> bool {
        self.running.is_empty() && self.queued.is_empty()
    }

    /// (id, command) of running and queued jobs.
    pub fn list(&self) -> Vec<(JobId, String)> {
        let mut v: Vec<_> = self
            .running
            .iter()
            .map(|(id, (c, _, _))| (*id, c.clone()))
            .collect();
        v.extend(self.queued.iter().map(|(id, s)| (*id, s.command.clone())));
        v.sort();
        v
    }
}

impl Drop for Jobs {
    /// Nothing outlives the editor: quitting kills every job's process tree.
    fn drop(&mut self) {
        for (_, pid, killed) in self.running.values() {
            if !killed {
                kill_tree(*pid);
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)] // Jobs has Drop: no struct update syntax
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn drain(j: &mut Jobs) -> Vec<JobMsg> {
        let end = Instant::now() + Duration::from_secs(10);
        let mut out = Vec::new();
        while Instant::now() < end
            && !(j.is_idle() && out.iter().any(|m| matches!(m, JobMsg::Done(..))))
        {
            match j.try_recv() {
                Some(m) => out.push(m),
                None => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        out
    }

    #[test]
    fn streams_output_and_exit_code() {
        let mut j = Jobs::default();
        let cmd = if cfg!(windows) {
            "echo a&& echo b&& exit 3"
        } else {
            "echo a; echo b; exit 3"
        };
        let id = j.spawn(Spec {
            command: cmd.into(),
            cwd: None,
            stdin: None,
        });
        let msgs = drain(&mut j);
        let text: String = msgs
            .iter()
            .filter_map(|m| {
                if let JobMsg::Out(_, s, _) = m {
                    Some(s.trim_end())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join(",");
        assert_eq!(text, "a,b");
        assert_eq!(msgs.last(), Some(&JobMsg::Done(id, Ok(3))));
    }

    #[cfg(unix)]
    #[test]
    fn stdin_is_fed_and_cap_queues() {
        let mut j = Jobs::default();
        j.max = 1;
        j.spawn(Spec {
            command: "tr a-z A-Z".into(),
            cwd: None,
            stdin: Some("hi\n".into()),
        });
        j.spawn(Spec {
            command: "echo second".into(),
            cwd: None,
            stdin: None,
        });
        assert_eq!(j.list().len(), 2, "one running, one queued");
        let mut outs = Vec::new();
        let end = Instant::now() + Duration::from_secs(10);
        while outs.len() < 2 && Instant::now() < end {
            if let Some(JobMsg::Out(_, s, _)) = j.try_recv() {
                outs.push(s);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(
            outs,
            vec!["HI\n".to_string(), "second\n".to_string()],
            "in order, one at a time"
        );
    }

    #[cfg(unix)]
    #[test]
    fn kill_stops_a_running_job() {
        let mut j = Jobs::default();
        let id = j.spawn(Spec {
            command: "sleep 30".into(),
            cwd: None,
            stdin: None,
        });
        j.kill(id);
        let msgs = drain(&mut j);
        assert!(
            matches!(msgs.last(), Some(JobMsg::Done(i, Ok(-1))) if *i == id),
            "{msgs:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn kill_is_instant_and_takes_the_whole_tree() {
        let mut j = Jobs::default();
        // the shell's child keeps the pipes open; silent, so the waiter is
        // already blocked in wait()
        let id = j.spawn(Spec {
            command: "sleep 30 >/dev/null 2>&1; echo late".into(),
            cwd: None,
            stdin: None,
        });
        std::thread::sleep(Duration::from_millis(100));
        let t = Instant::now();
        j.kill(id);
        assert!(
            t.elapsed() < Duration::from_millis(200),
            "kill must not wait on the job"
        );
        let msgs = drain(&mut j);
        assert!(
            t.elapsed() < Duration::from_secs(3),
            "the tree died: {msgs:?}"
        );
        assert!(!msgs
            .iter()
            .any(|m| matches!(m, JobMsg::Out(_, s, _) if s.contains("late"))));
    }

    #[cfg(unix)]
    #[test]
    fn stderr_is_tagged() {
        let mut j = Jobs::default();
        j.spawn(Spec {
            command: "echo out; echo err >&2".into(),
            cwd: None,
            stdin: None,
        });
        let msgs = drain(&mut j);
        assert!(
            msgs.contains(&JobMsg::Out(1, "out\n".into(), false)),
            "{msgs:?}"
        );
        assert!(
            msgs.contains(&JobMsg::Out(1, "err\n".into(), true)),
            "{msgs:?}"
        );
    }

    #[test]
    fn a_failed_start_reports_without_blocking() {
        let mut j = Jobs::default();
        let id = j.spawn(Spec {
            command: "echo x".into(),
            cwd: Some("/no/such/folder/orbit".into()),
            stdin: None,
        });
        assert!(matches!(j.try_recv(), Some(JobMsg::Done(i, Err(_))) if i == id));
    }
}
