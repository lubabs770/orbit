//! Shell jobs (M2 prototype): one child process per run, output streamed
//! back line by line over a channel, so the editor never blocks on it.
//!
//! Pipes, not a PTY: children see `TERM=dumb` and `NO_COLOR=1`, which keeps
//! output plain text. Interactive programs belong to M4 process buffers.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

pub type JobId = u64;

#[derive(Debug, PartialEq, Eq)]
pub enum JobMsg {
    /// A chunk of output (stdout and stderr interleaved), whole lines when
    /// the program writes whole lines.
    Out(JobId, String),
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
    let mut c = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/C", command]);
        c
    } else {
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

pub struct Jobs {
    tx: Sender<JobMsg>,
    rx: Receiver<JobMsg>,
    wake: Arc<dyn Fn() + Send + Sync>,
    next: JobId,
    running: HashMap<JobId, (String, Arc<Mutex<Child>>)>,
    queued: VecDeque<(JobId, Spec)>,
    /// Most jobs run at once; the rest wait in `queued`.
    pub max: usize,
}

impl Default for Jobs {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Jobs {
            tx,
            rx,
            wake: Arc::new(|| {}),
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
        self.wake = wake;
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
                let _ = self
                    .tx
                    .send(JobMsg::Done(id, Err(format!("{}: {e}", spec.command))));
                (self.wake)();
                return;
            }
        };
        if let (Some(input), Some(mut stdin)) = (spec.stdin, child.stdin.take()) {
            std::thread::spawn(move || {
                let _ = stdin.write_all(input.as_bytes());
            });
        }
        let readers: Vec<Box<dyn Read + Send>> = [
            child
                .stdout
                .take()
                .map(|s| Box::new(s) as Box<dyn Read + Send>),
            child
                .stderr
                .take()
                .map(|s| Box::new(s) as Box<dyn Read + Send>),
        ]
        .into_iter()
        .flatten()
        .collect();
        let child = Arc::new(Mutex::new(child));
        self.running.insert(id, (spec.command, child.clone()));
        let (tx, wake) = (self.tx.clone(), self.wake.clone());
        std::thread::spawn(move || {
            let handles: Vec<_> = readers
                .into_iter()
                .map(|r| {
                    let (tx, wake) = (tx.clone(), wake.clone());
                    std::thread::spawn(move || {
                        let mut r = BufReader::new(r);
                        let mut buf = Vec::new();
                        while matches!(r.read_until(b'\n', &mut buf), Ok(n) if n > 0) {
                            let s = String::from_utf8_lossy(&buf).replace("\r\n", "\n");
                            buf.clear();
                            if tx.send(JobMsg::Out(id, s)).is_err() {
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
            let status = child
                .lock()
                .map_err(|e| e.to_string())
                .and_then(|mut c| c.wait().map_err(|e| e.to_string()));
            let code = status.map(|s| s.code().unwrap_or(-1));
            let _ = tx.send(JobMsg::Done(id, code));
            wake();
        });
    }

    /// Next message from any job, without blocking. Starts queued jobs as
    /// running ones finish.
    pub fn try_recv(&mut self) -> Option<JobMsg> {
        let msg = self.rx.try_recv().ok()?;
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
        if let Some((_, c)) = self.running.get(&id) {
            if let Ok(mut c) = c.lock() {
                let _ = c.kill();
            }
        }
        if let Some(i) = self.queued.iter().position(|(q, _)| *q == id) {
            self.queued.remove(i);
            let _ = self.tx.send(JobMsg::Done(id, Err("cancelled".into())));
        }
    }

    pub fn is_idle(&self) -> bool {
        self.running.is_empty() && self.queued.is_empty()
    }

    /// (id, command) of running and queued jobs.
    pub fn list(&self) -> Vec<(JobId, String)> {
        let mut v: Vec<_> = self
            .running
            .iter()
            .map(|(id, (c, _))| (*id, c.clone()))
            .collect();
        v.extend(self.queued.iter().map(|(id, s)| (*id, s.command.clone())));
        v.sort();
        v
    }
}

#[cfg(test)]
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
                if let JobMsg::Out(_, s) = m {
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
        let mut j = Jobs {
            max: 1,
            ..Default::default()
        };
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
            if let Some(JobMsg::Out(_, s)) = j.try_recv() {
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
}
