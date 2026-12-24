//! JSON-RPC 2.0 over a local socket, one JSON object per line.
//!
//! Connections are read and written on their own threads; every request is
//! handled on the main thread through [`Server::poll`], which owns nothing
//! but channels.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TrySendError};
use std::sync::Arc;

use interprocess::local_socket::{prelude::*, ListenerOptions, Stream};
use orbit_core::{Range, Selection, Transaction};
use orbit_lua::Runtime;
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Debug, Clone, Deserialize)]
pub struct Request {
    #[serde(default)]
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

fn rpc_err(code: i64, message: impl Into<String>) -> RpcError {
    RpcError {
        code,
        message: message.into(),
    }
}

pub const PARSE_ERROR: i64 = -32700;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const COMMAND_FAILED: i64 = -32000;

fn param<T: for<'de> Deserialize<'de>>(params: &Value, key: &str) -> Result<T, RpcError> {
    serde_json::from_value(params.get(key).cloned().unwrap_or(Value::Null))
        .map_err(|e| rpc_err(INVALID_PARAMS, format!("{key}: {e}")))
}

fn byte_to_char(text: &orbit_core::Rope, b: usize) -> Result<usize, RpcError> {
    orbit_core::byte_to_char_checked(text, b).map_err(|e| rpc_err(INVALID_PARAMS, e))
}

/// Handles one request. Offsets are byte offsets, as in the Lua API.
pub fn handle(rt: &Runtime, req: &Request) -> Result<Value, RpcError> {
    let p = &req.params;
    match req.method.as_str() {
        "state.get" => {
            let ed = rt.editor.borrow();
            let mut buffers: Vec<_> = ed.buffers.values().collect();
            buffers.sort_by_key(|b| b.id);
            let mut views: Vec<_> = ed.views.values().collect();
            views.sort_by_key(|v| v.id);
            Ok(json!({
                "mode": ed.mode.name(),
                "focus": ed.focus,
                "cwd": std::env::current_dir().ok(),
                "buffers": buffers.iter().map(|b| json!({
                    "id": b.id,
                    "name": b.name(),
                    "path": b.path,
                    "language": b.syntax.as_ref().map(|s| s.lang.name()),
                    "modified": b.modified,
                    "line_count": orbit_core::movement::line_count(b.text.slice(..)),
                })).collect::<Vec<_>>(),
                "views": views.iter().map(|v| {
                    let t = &ed.buffers[&v.buffer].text;
                    json!({
                        "id": v.id,
                        "buffer": v.buffer,
                        "selections": v.selection.iter().map(|r| json!({
                            "anchor": t.char_to_byte(r.anchor),
                            "head": t.char_to_byte(r.head),
                        })).collect::<Vec<_>>(),
                        "primary": v.selection.primary_index(),
                    })
                }).collect::<Vec<_>>(),
            }))
        }
        "command.list" => {
            let list = rt.editor.borrow().commands.list();
            Ok(json!(list
                .into_iter()
                .map(|(name, desc)| json!({"name": name, "desc": desc}))
                .collect::<Vec<_>>()))
        }
        "command.run" => {
            let name: String = param(p, "name")?;
            let args: Option<Vec<String>> = param(p, "args")?;
            let count: Option<usize> = param(p, "count")?;
            rt.dispatch(&name, &args.unwrap_or_default(), count)
                .map(|_| Value::Null)
                .map_err(|e| rpc_err(COMMAND_FAILED, e))
        }
        "buffer.read" => {
            let id: orbit_core::BufferId = param(p, "id")?;
            let ed = rt.editor.borrow();
            let b = ed
                .buffers
                .get(&id)
                .ok_or_else(|| rpc_err(INVALID_PARAMS, format!("no buffer {id}")))?;
            Ok(json!({ "text": b.text.to_string() }))
        }
        "buffer.edit" => {
            let id: orbit_core::BufferId = param(p, "id")?;
            let (from, to): (usize, usize) = (param(p, "from")?, param(p, "to")?);
            let text: String = param(p, "text")?;
            rt.as_command(|| {
                let mut ed = rt.editor.borrow_mut();
                let b = ed
                    .buffers
                    .get(&id)
                    .ok_or_else(|| rpc_err(INVALID_PARAMS, format!("no buffer {id}")))?;
                let doc = b.text.clone();
                let (f, t) = (byte_to_char(&doc, from)?, byte_to_char(&doc, to)?);
                if f > t {
                    return Err(rpc_err(INVALID_PARAMS, "from > to"));
                }
                let view = ed
                    .view_for_buffer(id)
                    .ok_or_else(|| rpc_err(INVALID_PARAMS, format!("buffer {id} has no view")))?;
                ed.apply_to(view, Transaction::change(&doc, [(f, t, Some(text))]));
                Ok(Value::Null)
            })
        }
        "selection.set" => {
            let view: orbit_core::ViewId = param(p, "view")?;
            let ranges: Vec<(usize, usize)> = param(p, "ranges")?;
            rt.as_command(|| {
                let mut ed = rt.editor.borrow_mut();
                let buf = ed
                    .views
                    .get(&view)
                    .ok_or_else(|| rpc_err(INVALID_PARAMS, format!("no view {view}")))?
                    .buffer;
                let doc = ed.buffers[&buf].text.clone();
                let mut rs = Vec::new();
                for (a, h) in ranges {
                    rs.push(Range::new(byte_to_char(&doc, a)?, byte_to_char(&doc, h)?));
                }
                ed.views.get_mut(&view).unwrap().selection = Selection::new(rs, 0);
                Ok(Value::Null)
            })
        }
        "buffer.diagnostics" => {
            let id: orbit_core::BufferId = param(p, "id")?;
            let ed = rt.editor.borrow();
            let b = ed
                .buffers
                .get(&id)
                .ok_or_else(|| rpc_err(INVALID_PARAMS, format!("no buffer {id}")))?;
            let t = b.text.slice(..);
            let pos = |c: usize| {
                let c = c.min(t.len_chars());
                let l = t.char_to_line(c);
                json!({ "line": l + 1, "col": c - t.line_to_char(l) + 1 })
            };
            Ok(json!(b
                .diagnostic_ranges()
                .into_iter()
                .map(|(a, z, d)| json!({
                    "start": pos(a),
                    "end": pos(z),
                    "severity": d.severity.scope(),
                    "message": d.message,
                    "source": d.provider,
                }))
                .collect::<Vec<_>>()))
        }
        "events.subscribe" => Ok(Value::Bool(true)),
        other => Err(rpc_err(METHOD_NOT_FOUND, format!("unknown method {other}"))),
    }
}

fn response(id: Value, r: Result<Value, RpcError>) -> String {
    let v = match r {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err(e) => {
            json!({"jsonrpc": "2.0", "id": id, "error": {"code": e.code, "message": e.message}})
        }
    };
    v.to_string()
}

/// Where sockets and the `latest` file live.
pub fn socket_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(d).join("orbit");
    }
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "user".into());
    std::env::temp_dir().join(format!("orbit-{user}"))
}

/// The endpoint name for this process: a socket path on Unix, a pipe name
/// on Windows.
/// The name carries the pid plus clock noise so another process can't
/// guess it ahead of time and squat it.
pub fn default_endpoint() -> String {
    let noise = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() ^ (d.as_secs() as u32))
        .unwrap_or(0);
    let name = format!("orbit-{}-{noise:08x}", std::process::id());
    if cfg!(windows) {
        name
    } else {
        socket_dir()
            .join(format!("{name}.sock"))
            .display()
            .to_string()
    }
}

/// Longest request line accepted from a client.
const MAX_LINE: u64 = 16 << 20;
/// Messages queued for one client before it is dropped as too slow.
const MAX_QUEUED: usize = 1024;

pub(crate) fn to_name(endpoint: &str) -> std::io::Result<interprocess::local_socket::Name<'_>> {
    #[cfg(windows)]
    {
        endpoint.to_ns_name::<interprocess::local_socket::GenericNamespaced>()
    }
    #[cfg(not(windows))]
    {
        endpoint.to_fs_name::<interprocess::local_socket::GenericFilePath>()
    }
}

enum Incoming {
    Request { conn: u64, line: String },
    Closed(u64),
    Opened(u64, SyncSender<String>),
}

pub struct Server {
    pub endpoint: String,
    rx: Receiver<Incoming>,
    conns: HashMap<u64, SyncSender<String>>,
    subscribers: Vec<u64>,
    /// Called before each request is answered.
    pub before_request: Option<Box<dyn Fn()>>,
}

impl Server {
    /// Starts listening. `wake` is called from socket threads whenever a
    /// request arrives, so the main loop can call [`Server::poll`].
    pub fn start(endpoint: &str, wake: Arc<dyn Fn() + Send + Sync>) -> std::io::Result<Server> {
        if !cfg!(windows) {
            // The private folder is what keeps other users out.
            crate::private_dir(&socket_dir(), true)?;
        }
        let opts = ListenerOptions::new()
            .name(to_name(endpoint)?)
            .try_overwrite(true);
        #[cfg(windows)]
        let opts = {
            use interprocess::os::windows::local_socket::ListenerOptionsExt;
            use interprocess::os::windows::security_descriptor::SecurityDescriptor;
            // Protected DACL: full access for the owner only.
            let sddl: Vec<u16> = "D:P(A;;GA;;;OW)".encode_utf16().chain([0]).collect();
            let sddl = widestring::U16CStr::from_slice(&sddl).map_err(std::io::Error::other)?;
            opts.security_descriptor(SecurityDescriptor::deserialize(sddl)?)
        };
        let listener = opts.create_sync()?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for (id, conn) in (1u64..).zip(listener.incoming().flatten()) {
                spawn_conn(id, conn, tx.clone(), wake.clone());
            }
        });
        if crate::private_dir(&socket_dir(), true).is_ok() {
            let _ = std::fs::write(socket_dir().join("latest"), endpoint);
        }
        Ok(Server {
            endpoint: endpoint.to_string(),
            rx,
            conns: HashMap::new(),
            subscribers: Vec::new(),
            before_request: None,
        })
    }

    fn drop_conn(&mut self, id: u64) {
        self.conns.remove(&id);
        self.subscribers.retain(|c| *c != id);
    }

    /// Handles pending requests and sends new events to subscribers.
    pub fn poll(&mut self, rt: &Runtime) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Incoming::Opened(id, tx) => {
                    self.conns.insert(id, tx);
                }
                Incoming::Closed(id) => self.drop_conn(id),
                Incoming::Request { conn, line } => {
                    if let Some(f) = &self.before_request {
                        f();
                    }
                    let (id, out) = match serde_json::from_str::<Request>(&line) {
                        Ok(req) => {
                            let r = handle(rt, &req);
                            if req.method == "events.subscribe"
                                && r.is_ok()
                                && !self.subscribers.contains(&conn)
                            {
                                self.subscribers.push(conn);
                            }
                            (req.id, r)
                        }
                        Err(e) => (Some(Value::Null), Err(rpc_err(PARSE_ERROR, e.to_string()))),
                    };
                    // Requests without an id are notifications: no reply.
                    if let (Some(id), Some(tx)) = (id, self.conns.get(&conn)) {
                        if let Err(TrySendError::Full(_)) = tx.try_send(response(id, out)) {
                            self.drop_conn(conn);
                        }
                    }
                }
            }
        }
        let events = rt.take_event_log();
        if events.is_empty() || self.subscribers.is_empty() {
            return;
        }
        for ev in events {
            let line = json!({"jsonrpc": "2.0", "method": "event", "params": ev}).to_string();
            let slow: Vec<u64> = self
                .subscribers
                .iter()
                .filter(|c| {
                    self.conns.get(c).is_some_and(|tx| {
                        matches!(tx.try_send(line.clone()), Err(TrySendError::Full(_)))
                    })
                })
                .copied()
                .collect();
            // a client that stopped reading is dropped, never waited on
            for c in slow {
                self.drop_conn(c);
            }
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let latest = socket_dir().join("latest");
        if std::fs::read_to_string(&latest).is_ok_and(|s| s == self.endpoint) {
            let _ = std::fs::remove_file(latest);
        }
        if !cfg!(windows) {
            let _ = std::fs::remove_file(&self.endpoint);
        }
    }
}

fn spawn_conn(id: u64, conn: Stream, tx: Sender<Incoming>, wake: Arc<dyn Fn() + Send + Sync>) {
    let conn = Arc::new(conn);
    let (out_tx, out_rx) = mpsc::sync_channel::<String>(MAX_QUEUED);
    let _ = tx.send(Incoming::Opened(id, out_tx));
    let writer = conn.clone();
    std::thread::spawn(move || {
        for line in out_rx {
            if (&*writer)
                .write_all(format!("{line}\n").as_bytes())
                .is_err()
            {
                break;
            }
        }
    });
    std::thread::spawn(move || {
        let mut reader = BufReader::new(&*conn);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match (&mut reader).take(MAX_LINE).read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                // over the cap without a newline: drop the client
                Ok(n) if n as u64 == MAX_LINE && buf.last() != Some(&b'\n') => break,
                Ok(_) => {}
            }
            let Ok(line) = String::from_utf8(std::mem::take(&mut buf)) else {
                break;
            };
            if line.trim().is_empty() {
                continue;
            }
            if tx.send(Incoming::Request { conn: id, line }).is_err() {
                return;
            }
            wake();
        }
        let _ = tx.send(Incoming::Closed(id));
        wake();
    });
}
