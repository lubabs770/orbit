//! A language server process speaking JSON-RPC with `Content-Length`
//! framing over stdio (or, for ACP agents, one JSON message per line). One reader thread turns its stdout into messages; one
//! writer thread sends ours, so the editor never blocks on a slow server.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Sender};

use serde_json::Value;

pub enum Incoming {
    Msg(usize, Value),
    /// The server's stdout closed: it exited or crashed.
    Exited(usize),
}

pub struct Conn {
    out: Sender<Value>,
    child: Child,
}

impl Conn {
    /// Starts `cmd` in `root`; messages arrive on `tx` tagged with `server`,
    /// and `wake` runs after each one.
    pub fn spawn(
        server: usize,
        cmd: &[String],
        root: &Path,
        tx: Sender<Incoming>,
        wake: std::sync::Arc<dyn Fn() + Send + Sync>,
    ) -> std::io::Result<Conn> {
        Self::spawn_framed(server, cmd, root, tx, wake, false)
    }

    /// Like [`Conn::spawn`], with newline-delimited JSON when `lines`.
    pub fn spawn_framed(
        server: usize,
        cmd: &[String],
        root: &Path,
        tx: Sender<Incoming>,
        wake: std::sync::Arc<dyn Fn() + Send + Sync>,
        lines: bool,
    ) -> std::io::Result<Conn> {
        let (prog, args) = cmd
            .split_first()
            .ok_or_else(|| std::io::Error::other("empty server command"))?;
        let mut child = Command::new(prog)
            .args(args)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut stdin = child.stdin.take().expect("piped");
        let stdout = child.stdout.take().expect("piped");
        let (out, out_rx) = mpsc::channel::<Value>();
        std::thread::spawn(move || {
            for msg in out_rx {
                let body = msg.to_string();
                let frame = match lines {
                    true => format!("{body}\n"),
                    false => format!("Content-Length: {}\r\n\r\n{body}", body.len()),
                };
                if stdin
                    .write_all(frame.as_bytes())
                    .and_then(|_| stdin.flush())
                    .is_err()
                {
                    return;
                }
            }
        });
        std::thread::spawn(move || {
            let mut r = BufReader::new(stdout);
            let next = |r: &mut BufReader<_>| match lines {
                true => read_line_message(r),
                false => read_message(r),
            };
            while let Some(msg) = next(&mut r) {
                if tx.send(Incoming::Msg(server, msg)).is_err() {
                    return;
                }
                wake();
            }
            let _ = tx.send(Incoming::Exited(server));
            wake();
        });
        Ok(Conn { out, child })
    }

    pub fn send(&self, msg: Value) {
        let _ = self.out.send(msg);
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Reads one line-delimited message, skipping lines that aren't JSON (an
/// agent's stray log output); `None` at end of stream.
pub fn read_line_message(r: &mut impl BufRead) -> Option<Value> {
    loop {
        // bytes, not a String: one non-UTF-8 log line mustn't end the session
        let mut line = Vec::new();
        if r.read_until(b'\n', &mut line).ok()? == 0 {
            return None;
        }
        if let Ok(v) = serde_json::from_slice::<Value>(&line) {
            if v.is_object() {
                return Some(v);
            }
        }
    }
}

/// Reads one framed message; `None` at end of stream or on garbage.
pub fn read_message(r: &mut impl BufRead) -> Option<Value> {
    loop {
        let mut len = None;
        loop {
            let mut line = String::new();
            if r.read_line(&mut line).ok()? == 0 {
                return None;
            }
            let line = line.trim_end();
            if line.is_empty() {
                break;
            }
            if let Some(v) = line
                .split_once(':')
                .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            {
                len = v.1.trim().parse::<usize>().ok();
            }
        }
        // a header block without a length: skip it
        let Some(n) = len.filter(|n| *n <= 256 << 20) else {
            continue;
        };
        let mut body = vec![0; n];
        r.read_exact(&mut body).ok()?;
        if let Ok(v) = serde_json::from_slice(&body) {
            return Some(v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_frames() {
        let a = r#"{"id":1}"#;
        let b = r#"{"x":"é"}"#;
        let raw = format!(
            "Content-Length: {}\r\nContent-Type: x\r\n\r\n{a}Content-Length: {}\r\n\r\n{b}",
            a.len(),
            b.len()
        );
        let mut r = BufReader::new(raw.as_bytes());
        assert_eq!(read_message(&mut r).unwrap()["id"], 1);
        assert_eq!(read_message(&mut r).unwrap()["x"], "é");
        assert!(read_message(&mut r).is_none());
    }
}
