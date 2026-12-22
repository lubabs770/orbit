//! The language server client (M3a). Servers come from the Lua table
//! `orbit.lsp.languages`, start on the first file of their language in a
//! project, and are never installed. Requests are asynchronous: replies are
//! handled in `App::poll_lsp` on the main loop.

mod features;
pub mod transport;

pub use features::{
    accept_completion, apply_handled, close_completion, health, jump_to_path, line_diff,
    move_completion, parse_lint, refilter, request_completion, run, run_action, trigger_chars,
    COMMANDS,
};

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

use orbit_core::{BufferId, Editor, Rope};
use serde_json::{json, Value};

use transport::{Conn, Incoming};

const INIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// What a request was for, so its reply can be handled.
#[derive(Debug, Clone)]
pub enum Pending {
    Init,
    Hover,
    Goto(&'static str),
    References,
    Symbols(BufferId),
    Completion {
        buf: BufferId,
        version: u64,
        cursor: usize,
    },
    Signature,
    Rename,
    Actions(BufferId),
    Resolve,
    Format {
        buf: BufferId,
        version: u64,
    },
    Ignore,
}

pub struct Server {
    pub name: String,
    pub root: PathBuf,
    conn: Conn,
    next_id: i64,
    pub ready: bool,
    /// Messages held until `initialize` is answered.
    queue: Vec<Value>,
    pub caps: Value,
    started: std::time::Instant,
    /// Positions count UTF-8 bytes (negotiated) instead of UTF-16 units.
    pub utf8: bool,
    pub settings: Value,
}

pub struct Doc {
    pub server: usize,
    pub uri: String,
    sent: u64,
    saved: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CompletionItem {
    pub label: String,
    pub detail: String,
    pub filter: String,
    pub insert: String,
    /// Replaces this range (chars) instead of the typed word.
    pub range: Option<(usize, usize)>,
    pub extra: Vec<(usize, usize, String)>,
}

/// The open completion list.
pub struct Completion {
    pub buf: BufferId,
    pub items: Vec<CompletionItem>,
    pub shown: Vec<usize>,
    pub selected: usize,
    /// Moved with the arrows: Enter accepts only then.
    pub moved: bool,
    pub incomplete: bool,
    /// The cursor when the items arrived: their ranges are relative to it.
    pub cursor: usize,
}

pub struct Lsp {
    pub servers: Vec<Option<Server>>,
    pub docs: HashMap<BufferId, Doc>,
    tried: HashSet<BufferId>,
    pub pending: HashMap<(usize, i64), Pending>,
    tx: Sender<Incoming>,
    rx: Receiver<Incoming>,
    wake: Arc<dyn Fn() + Send + Sync>,
    woken: Arc<AtomicBool>,
    /// Raw diagnostics per document URI (for code actions and files that
    /// aren't open).
    pub raw_diags: HashMap<String, Vec<Value>>,
    pub completion: Option<Completion>,
    /// Words of each buffer at a version, for completion without a server.
    pub words: HashMap<BufferId, (u64, Vec<String>)>,
    /// Replies held back while a save waits on the formatter (a jump
    /// arriving then would change which buffer gets saved).
    pub deferred: Vec<Handled>,
}

impl Default for Lsp {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Lsp {
            servers: Vec::new(),
            docs: HashMap::new(),
            tried: HashSet::new(),
            pending: HashMap::new(),
            tx,
            rx,
            wake: Arc::new(|| {}),
            woken: Arc::new(AtomicBool::new(false)),
            raw_diags: HashMap::new(),
            completion: None,
            words: HashMap::new(),
            deferred: Vec::new(),
        }
    }
}

/// A server entry from the Lua table, with its language.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub language: String,
    pub name: String,
    pub cmd: Vec<String>,
    pub install: String,
    pub roots: Vec<String>,
    pub settings: Value,
    pub init_options: Value,
}

/// Every language's servers, in order, from `orbit.lsp.languages`.
pub fn configs(rt: &orbit_lua::Runtime) -> Vec<(String, Vec<String>, Vec<ServerConfig>)> {
    let Some(Value::Object(langs)) = rt.eval_json("orbit.lsp and orbit.lsp.languages") else {
        return Vec::new();
    };
    let strs = |v: &Value| -> Vec<String> {
        v.as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|s| s.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut out: Vec<_> = langs
        .iter()
        .map(|(lang, l)| {
            let roots = strs(&l["roots"]);
            let servers = l["servers"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|s| ServerConfig {
                            language: lang.clone(),
                            name: s["name"].as_str().unwrap_or(lang).to_string(),
                            cmd: strs(&s["cmd"]),
                            install: s["install"].as_str().unwrap_or("").to_string(),
                            roots: roots.clone(),
                            settings: s["settings"].clone(),
                            init_options: s["init_options"].clone(),
                        })
                        .collect()
                })
                .unwrap_or_default();
            (lang.clone(), strs(&l["extensions"]), servers)
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// `prog` as found on PATH (or as given, if it's a path that exists).
pub fn which(prog: &str) -> Option<PathBuf> {
    let p = Path::new(prog);
    if p.components().count() > 1 {
        return p.is_file().then(|| p.to_path_buf());
    }
    let exts: &[&str] = if cfg!(windows) {
        &["", ".exe", ".cmd", ".bat"]
    } else {
        &[""]
    };
    std::env::split_paths(&std::env::var_os("PATH")?).find_map(|d| {
        exts.iter()
            .map(|e| d.join(format!("{prog}{e}")))
            .find(|c| c.is_file())
    })
}

/// The nearest folder above `file` holding one of `markers` (or `.git`),
/// else the file's folder.
pub fn find_root(file: &Path, markers: &[String]) -> PathBuf {
    let start = file.parent().unwrap_or(Path::new("."));
    for set in [markers, &[".git".to_string()][..]] {
        for dir in start.ancestors() {
            if set.iter().any(|m| dir.join(m).exists()) {
                return dir.to_path_buf();
            }
        }
    }
    start.to_path_buf()
}

pub fn path_to_uri(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    let mut out = String::from(if s.starts_with('/') {
        "file://"
    } else {
        "file:///"
    });
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'.' | b'_' | b'~' | b':' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(b) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    let s = String::from_utf8(out).ok()?;
    // file:///C:/x on Windows
    let s = match s.as_bytes() {
        [b'/', _, b':', ..] if cfg!(windows) => s[1..].to_string(),
        _ => s,
    };
    Some(PathBuf::from(s))
}

/// LSP position → char offset in `text`, clamped.
pub fn pos_to_char(text: &Rope, pos: &Value, utf8: bool) -> usize {
    let line = pos["line"].as_u64().unwrap_or(0) as usize;
    let col = pos["character"].as_u64().unwrap_or(0) as usize;
    if line >= text.len_lines() {
        return text.len_chars();
    }
    let start = text.line_to_char(line);
    let end = orbit_core::movement::line_end(text.slice(..), line);
    let c = if utf8 {
        let b = (text.char_to_byte(start) + col).min(text.len_bytes());
        text.byte_to_char(b)
    } else {
        let u = text.char_to_utf16_cu(start) + col;
        text.utf16_cu_to_char(u.min(text.len_utf16_cu()))
    };
    c.clamp(start, end)
}

pub fn char_to_pos(text: &Rope, c: usize, utf8: bool) -> Value {
    let c = c.min(text.len_chars());
    let line = text.char_to_line(c);
    let start = text.line_to_char(line);
    let col = if utf8 {
        text.char_to_byte(c) - text.char_to_byte(start)
    } else {
        text.char_to_utf16_cu(c) - text.char_to_utf16_cu(start)
    };
    json!({ "line": line, "character": col })
}

pub fn range_to_chars(text: &Rope, r: &Value, utf8: bool) -> (usize, usize) {
    let a = pos_to_char(text, &r["start"], utf8);
    let b = pos_to_char(text, &r["end"], utf8);
    (a.min(b), a.max(b))
}

impl Lsp {
    pub fn set_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        let woken = self.woken.clone();
        self.wake = Arc::new(move || {
            if !woken.swap(true, Ordering::AcqRel) {
                wake();
            }
        });
    }

    pub fn server(&self, i: usize) -> Option<&Server> {
        self.servers.get(i)?.as_ref()
    }

    /// Sends a request; its reply is matched to `what` later.
    pub fn request(
        &mut self,
        server: usize,
        method: &str,
        params: Value,
        what: Pending,
    ) -> Option<i64> {
        let s = self.servers.get_mut(server)?.as_mut()?;
        s.next_id += 1;
        let id = s.next_id;
        let msg = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        if s.ready || method == "initialize" {
            s.conn.send(msg);
        } else {
            s.queue.push(msg);
        }
        self.pending.insert((server, id), what);
        Some(id)
    }

    pub fn notify(&mut self, server: usize, method: &str, params: Value) {
        let Some(s) = self.servers.get_mut(server).and_then(Option::as_mut) else {
            return;
        };
        let msg = json!({ "jsonrpc": "2.0", "method": method, "params": params });
        if s.ready {
            s.conn.send(msg);
        } else {
            // back-to-back full-text changes: only the newest matters (a
            // change followed by a request must stay before it)
            if let Some(last) = s.queue.last_mut() {
                if method == "textDocument/didChange"
                    && last["method"] == method
                    && last["params"]["textDocument"]["uri"] == msg["params"]["textDocument"]["uri"]
                {
                    *last = msg;
                    return;
                }
            }
            s.queue.push(msg);
        }
    }

    fn reply(&mut self, server: usize, id: Value, result: Value) {
        if let Some(s) = self.servers.get(server).and_then(Option::as_ref) {
            s.conn
                .send(json!({ "jsonrpc": "2.0", "id": id, "result": result }));
        }
    }

    /// The document's server and position encoding.
    pub fn doc(&self, buf: BufferId) -> Option<(usize, String, bool)> {
        let d = self.docs.get(&buf)?;
        let s = self.server(d.server)?;
        Some((d.server, d.uri.clone(), s.utf8))
    }

    /// Opens documents for new buffers (starting servers as needed), sends
    /// changes, saves and closes. Call after anything may have edited.
    pub fn sync(&mut self, rt: &orbit_lua::Runtime) {
        // a server that never answers `initialize` is given up on
        for (i, slot) in self.servers.iter_mut().enumerate() {
            if slot
                .as_ref()
                .is_some_and(|s| !s.ready && s.started.elapsed() > INIT_TIMEOUT)
            {
                let s = slot.take().unwrap();
                rt.editor.borrow_mut().error(format!(
                    "language server {} did not start (:health, :lsp-restart)",
                    s.name
                ));
                self.docs.retain(|_, d| d.server != i);
                self.pending.retain(|(srv, _), _| *srv != i);
            }
        }
        let ed = rt.editor.borrow();
        let new: Vec<(BufferId, PathBuf)> = ed
            .buffers
            .values()
            .filter(|b| !self.tried.contains(&b.id))
            .filter_map(|b| b.path.clone().map(|p| (b.id, p)))
            .collect();
        drop(ed);
        let mut cfgs = None;
        for (id, path) in new {
            self.tried.insert(id);
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_string();
            let cfgs = cfgs.get_or_insert_with(|| configs(rt));
            let Some((_, _, servers)) = cfgs.iter().find(|(_, exts, _)| exts.contains(&ext)) else {
                continue;
            };
            let Some(cfg) = servers
                .iter()
                .find(|s| s.cmd.first().is_some_and(|c| which(c).is_some()))
            else {
                continue;
            };
            let root = find_root(&path, &cfg.roots);
            if let Some(server) = self.ensure_server(cfg, &root) {
                let ed = rt.editor.borrow();
                let Some(b) = ed.buffers.get(&id) else {
                    continue;
                };
                let uri = path_to_uri(&path);
                let params = json!({ "textDocument": {
                    "uri": uri, "languageId": language_id(&cfg.language, &ext),
                    "version": b.version, "text": b.text.to_string() } });
                let (version, modified) = (b.version, b.modified);
                drop(ed);
                self.notify(server, "textDocument/didOpen", params);
                let saved = if modified { u64::MAX } else { version };
                self.docs.insert(
                    id,
                    Doc {
                        server,
                        uri,
                        sent: version,
                        saved,
                    },
                );
            }
        }
        let ed = rt.editor.borrow();
        let mut msgs = Vec::new();
        self.docs.retain(|id, d| match ed.buffers.get(id) {
            None => {
                msgs.push((
                    d.server,
                    "textDocument/didClose",
                    json!({ "textDocument": { "uri": d.uri } }),
                ));
                false
            }
            Some(b) => {
                if b.version != d.sent {
                    // ponytail: full-text sync; incremental if big files feel slow
                    d.sent = b.version;
                    msgs.push((
                        d.server,
                        "textDocument/didChange",
                        json!({ "textDocument": { "uri": d.uri, "version": b.version },
                                "contentChanges": [ { "text": b.text.to_string() } ] }),
                    ));
                }
                if !b.modified && b.version != d.saved {
                    d.saved = b.version;
                    msgs.push((
                        d.server,
                        "textDocument/didSave",
                        json!({ "textDocument": { "uri": d.uri } }),
                    ));
                }
                true
            }
        });
        drop(ed);
        for (s, m, p) in msgs {
            self.notify(s, m, p);
        }
    }

    fn ensure_server(&mut self, cfg: &ServerConfig, root: &Path) -> Option<usize> {
        if let Some(i) = self.servers.iter().position(|s| {
            s.as_ref()
                .is_some_and(|s| s.name == cfg.name && s.root == root)
        }) {
            return Some(i);
        }
        let i = self.servers.len();
        let conn = Conn::spawn(i, &cfg.cmd, root, self.tx.clone(), self.wake.clone()).ok()?;
        self.servers.push(Some(Server {
            name: cfg.name.clone(),
            root: root.to_path_buf(),
            conn,
            next_id: 0,
            ready: false,
            started: std::time::Instant::now(),
            queue: Vec::new(),
            caps: Value::Null,
            utf8: false,
            settings: cfg.settings.clone(),
        }));
        let uri = path_to_uri(root);
        let params = json!({
            "processId": std::process::id(),
            "clientInfo": { "name": "orbit", "version": env!("CARGO_PKG_VERSION") },
            "rootUri": uri,
            "workspaceFolders": [ { "uri": uri, "name": root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default() } ],
            "initializationOptions": cfg.init_options,
            "capabilities": client_capabilities(),
        });
        self.request(i, "initialize", params, Pending::Init);
        Some(i)
    }

    /// Next message from any server, without blocking.
    pub fn try_recv(&mut self) -> Option<Incoming> {
        self.woken.store(false, Ordering::Release);
        self.rx.try_recv().ok()
    }

    pub fn recv_timeout(&mut self, d: std::time::Duration) -> Option<Incoming> {
        self.rx.recv_timeout(d).ok()
    }

    /// Handles protocol-level traffic; returns replies and notifications
    /// the features need: (server, what the request was, result) or
    /// (server, method, params) for notifications.
    pub fn handle(&mut self, msg: Incoming, ed: &mut Editor) -> Option<Handled> {
        let (server, msg) = match msg {
            Incoming::Msg(s, m) => (s, m),
            Incoming::Exited(s) => {
                if let Some(srv) = self.servers.get_mut(s).and_then(Option::take) {
                    ed.error(if srv.ready {
                        format!(
                            "language server {} exited (:lsp-restart to start it again)",
                            srv.name
                        )
                    } else {
                        format!(
                            "language server {} exited while starting: is it installed? (:health)",
                            srv.name
                        )
                    });
                }
                // its buffers stay "tried": no respawn loop; :lsp-restart retries
                self.docs.retain(|_, d| d.server != s);
                self.pending.retain(|(srv, _), _| *srv != s);
                return None;
            }
        };
        let method = msg["method"].as_str().map(String::from);
        let id = msg.get("id").cloned();
        match (method, id) {
            (Some(m), Some(id)) => {
                let result = self.server_request(server, &m, &msg["params"]);
                match result {
                    Some(Request::Answer(r)) => self.reply(server, id, r),
                    Some(Request::ApplyEdit) => {
                        return Some(Handled::ApplyEdit(
                            server,
                            id,
                            msg["params"]["edit"].clone(),
                        ))
                    }
                    None => {
                        if let Some(s) = self.server(server) {
                            s.conn.send(json!({ "jsonrpc": "2.0", "id": id,
                                "error": { "code": -32601, "message": "method not found" } }));
                        }
                    }
                }
                None
            }
            (Some(m), None) => Some(Handled::Notification(server, m, msg["params"].clone())),
            (None, Some(id)) => {
                let what = self.pending.remove(&(server, id.as_i64()?))?;
                if let Some(e) = msg.get("error").filter(|e| !e.is_null()) {
                    if !matches!(what, Pending::Ignore | Pending::Completion { .. }) {
                        ed.error(format!(
                            "{}: {}",
                            self.server(server).map_or("lsp", |s| &s.name),
                            e["message"].as_str().unwrap_or("error")
                        ));
                    }
                    return None;
                }
                let result = msg["result"].clone();
                if let Pending::Init = what {
                    self.initialized(server, result);
                    return None;
                }
                Some(Handled::Reply(server, what, result))
            }
            (None, None) => None,
        }
    }

    fn initialized(&mut self, server: usize, result: Value) {
        let Some(s) = self.servers.get_mut(server).and_then(Option::as_mut) else {
            return;
        };
        s.caps = result["capabilities"].clone();
        s.utf8 = s.caps["positionEncoding"] == "utf-8";
        s.ready = true;
        s.conn
            .send(json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }));
        if !s.settings.is_null() {
            s.conn.send(
                json!({ "jsonrpc": "2.0", "method": "workspace/didChangeConfiguration",
                "params": { "settings": s.settings } }),
            );
        }
        for m in std::mem::take(&mut s.queue) {
            s.conn.send(m);
        }
    }

    fn server_request(&mut self, server: usize, method: &str, params: &Value) -> Option<Request> {
        Some(match method {
            "workspace/configuration" => {
                let settings = self
                    .server(server)
                    .map(|s| s.settings.clone())
                    .unwrap_or_default();
                let items = params["items"].as_array().cloned().unwrap_or_default();
                Request::Answer(Value::Array(
                    items
                        .iter()
                        .map(|it| match it["section"].as_str() {
                            Some(sec) => sec.split('.').fold(settings.clone(), |v, k| v[k].clone()),
                            None => settings.clone(),
                        })
                        .collect(),
                ))
            }
            "client/registerCapability"
            | "client/unregisterCapability"
            | "window/workDoneProgress/create" => Request::Answer(Value::Null),
            "workspace/applyEdit" => Request::ApplyEdit,
            "window/showMessageRequest" => Request::Answer(Value::Null),
            "workspace/workspaceFolders" => {
                let root = self.server(server)?.root.clone();
                Request::Answer(json!([{ "uri": path_to_uri(&root), "name": "root" }]))
            }
            _ => return None,
        })
    }

    pub fn answer_apply_edit(&mut self, server: usize, id: Value, applied: bool) {
        self.reply(server, id, json!({ "applied": applied }));
    }

    /// Stops a server and forgets its documents (`:lsp-restart`).
    pub fn stop_all(&mut self) {
        for s in self.servers.iter_mut().filter_map(Option::take) {
            s.conn
                .send(json!({ "jsonrpc": "2.0", "id": 0, "method": "shutdown" }));
            s.conn.send(json!({ "jsonrpc": "2.0", "method": "exit" }));
        }
        self.docs.clear();
        self.tried.clear();
        self.pending.clear();
    }
}

pub enum Handled {
    Reply(usize, Pending, Value),
    Notification(usize, String, Value),
    ApplyEdit(usize, Value, Value),
}

enum Request {
    Answer(Value),
    ApplyEdit,
}

fn language_id(language: &str, ext: &str) -> String {
    match (language, ext) {
        ("typescript", "js" | "mjs" | "cjs") => "javascript".into(),
        ("typescript", "jsx") => "javascriptreact".into(),
        ("typescript", "tsx") => "typescriptreact".into(),
        ("c", "cc" | "cpp" | "hpp" | "cxx") => "cpp".into(),
        _ => language.into(),
    }
}

fn client_capabilities() -> Value {
    json!({
        "general": { "positionEncodings": ["utf-8", "utf-16"] },
        "workspace": {
            "applyEdit": true,
            "configuration": true,
            "workspaceFolders": true,
            "workspaceEdit": { "documentChanges": true },
            "didChangeConfiguration": { "dynamicRegistration": false }
        },
        "textDocument": {
            "synchronization": { "didSave": true, "dynamicRegistration": false },
            "completion": {
                "completionItem": { "snippetSupport": false, "insertReplaceSupport": false,
                    "resolveSupport": { "properties": [] } },
                "contextSupport": true
            },
            "hover": { "contentFormat": ["plaintext", "markdown"] },
            "signatureHelp": { "signatureInformation": {
                "parameterInformation": { "labelOffsetSupport": true } } },
            "definition": {}, "typeDefinition": {}, "implementation": {}, "references": {},
            "documentSymbol": { "hierarchicalDocumentSymbolSupport": true },
            "codeAction": {
                "codeActionLiteralSupport": { "codeActionKind": { "valueSet": [
                    "", "quickfix", "refactor", "refactor.extract", "refactor.inline",
                    "refactor.rewrite", "source", "source.organizeImports"] } },
                "resolveSupport": { "properties": ["edit"] },
                "dataSupport": true
            },
            "rename": { "prepareSupport": false },
            "formatting": {}, "rangeFormatting": {},
            "publishDiagnostics": { "relatedInformation": false }
        },
        "window": { "workDoneProgress": true }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris_round_trip() {
        let p = if cfg!(windows) {
            PathBuf::from("C:/a b/ü.rs")
        } else {
            PathBuf::from("/a b/ü.rs")
        };
        let u = path_to_uri(&p);
        assert!(u.starts_with("file:///"), "{u}");
        assert!(u.contains("a%20b"));
        assert_eq!(uri_to_path(&u).unwrap(), p);
        // garbage after % never panics
        assert!(uri_to_path("file:///tmp/%a€x").is_some());
    }

    #[test]
    fn form_feeds_are_not_line_breaks() {
        // LSP counts only \n, \r\n and \r
        let t = Rope::from_str("a\x0cb\nc");
        assert_eq!(t.len_lines(), 2);
        assert_eq!(pos_to_char(&t, &json!({"line":1,"character":0}), false), 4);
    }

    #[test]
    fn positions_in_utf16_and_utf8() {
        let t = Rope::from_str("a😀b\nxy");
        // 😀 is 2 UTF-16 units and 4 UTF-8 bytes
        assert_eq!(pos_to_char(&t, &json!({"line":0,"character":3}), false), 2);
        assert_eq!(pos_to_char(&t, &json!({"line":0,"character":5}), true), 2);
        assert_eq!(char_to_pos(&t, 2, false), json!({"line":0,"character":3}));
        assert_eq!(char_to_pos(&t, 2, true), json!({"line":0,"character":5}));
        assert_eq!(
            pos_to_char(&t, &json!({"line":1,"character":99}), false),
            t.len_chars()
        );
        assert_eq!(
            pos_to_char(&t, &json!({"line":9,"character":0}), false),
            t.len_chars()
        );
    }

    #[test]
    fn roots_are_found_upward() {
        let d = std::env::temp_dir().join(format!("orbit-root-{}", std::process::id()));
        std::fs::create_dir_all(d.join("src/deep")).unwrap();
        std::fs::write(d.join("Cargo.toml"), "").unwrap();
        let f = d.join("src/deep/x.rs");
        assert_eq!(find_root(&f, &["Cargo.toml".into()]), d);
        let _ = std::fs::remove_dir_all(&d);
    }
}
