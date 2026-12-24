//! M5c: agent buffers. Orbit is an ACP client (JSON-RPC, one message per
//! line over the agent's stdio). The conversation is a markdown buffer:
//! you type at the bottom, replies stream in above, tool calls show as one
//! status line each with their output folded under it.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

use mlua::Table;
use orbit_core::editor::{BufferId, Editor, EditorEvent, PromptKind};
use orbit_core::{Key, KeyCode, Mode, Rope, Transaction};
use orbit_lua::Runtime;
use serde_json::{json, Value};

use crate::lsp::transport::{Conn, Incoming};

pub const COMMANDS: &[(&str, &str)] = &[
    (
        "agent.open",
        "open the agent buffer for this folder (orbit.agents.default)",
    ),
    (
        "agent.start",
        "start an agent: agent.start <name> (orbit.agents)",
    ),
    ("agent.send", "send what you typed to the agent"),
    ("agent.cancel", "stop the agent's current turn"),
    ("agent.answer", "answer the agent's permission request"),
];

enum Pend {
    Init,
    Session,
    Prompt,
}

struct Agent {
    conn: Conn,
    name: String,
    cwd: PathBuf,
    session: Option<String>,
    next_id: i64,
    pending: HashMap<i64, Pend>,
    /// Prompts typed before the session was ready.
    queued: Vec<String>,
    /// Where replies go in (an empty mark at the end of the transcript).
    out: u64,
    /// Where your input starts (after the `## you` line at the bottom).
    input: u64,
    /// Tool call id -> (its status line, its folded output).
    tools: HashMap<String, (u64, Option<u64>)>,
    plan: Option<u64>,
    /// Hand the agent Orbit's own MCP server (`orbit.agents.mcp`).
    mcp: bool,
    /// How to sign in, from `initialize`, shown when a session is refused.
    auth: Vec<String>,
}

/// A question for you: a permission request, or a write over unsaved edits.
struct Ask {
    buf: BufferId,
    id: Value,
    title: String,
    /// (optionId, kind) as the agent offered them.
    options: Vec<(String, String)>,
    write: Option<(PathBuf, String)>,
    seq: u64,
    shown: bool,
}

pub struct Agents {
    list: HashMap<BufferId, Agent>,
    /// A connection's number -> its buffer.
    index: Vec<BufferId>,
    asks: VecDeque<Ask>,
    next_seq: u64,
    /// The question the prompt line is showing, if it is.
    showing: Option<u64>,
    /// The question already reminded about after you left its prompt.
    reminded: Option<u64>,
    tx: Sender<Incoming>,
    rx: Receiver<Incoming>,
    wake: Arc<dyn Fn() + Send + Sync>,
    woken: Arc<AtomicBool>,
}

impl Default for Agents {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Agents {
            list: HashMap::new(),
            index: Vec::new(),
            asks: VecDeque::new(),
            next_seq: 0,
            showing: None,
            reminded: None,
            tx,
            rx,
            wake: Arc::new(|| {}),
            woken: Arc::new(AtomicBool::new(false)),
        }
    }
}

/// `orbit.agents[name]`: its command and how to install it.
fn config(rt: &Runtime, name: &str) -> Result<(Vec<String>, String, bool), String> {
    let get = || -> mlua::Result<Option<(Vec<String>, String, bool)>> {
        let orbit: Table = rt.lua.globals().get("orbit")?;
        let Some(agents) = orbit.get::<Option<Table>>("agents")? else {
            return Ok(None);
        };
        let mcp = agents.get::<Option<bool>>("mcp")?.unwrap_or(true);
        let Some(a) = agents.get::<Option<Table>>(name)? else {
            return Ok(None);
        };
        let cmd: Vec<String> = a.get("cmd")?;
        let install = a.get::<Option<String>>("install")?.unwrap_or_default();
        Ok(Some((cmd, install, mcp)))
    };
    get()
        .map_err(|e| format!("agent: bad orbit.agents.{name}: {e}"))?
        .filter(|(c, ..)| !c.is_empty())
        .ok_or_else(|| format!("agent: no agent `{name}` in orbit.agents"))
}

/// The default agent's name (`orbit.agents.default`).
fn default_name(rt: &Runtime) -> String {
    rt.eval_json("orbit.agents and orbit.agents.default")
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_else(|| "claude".into())
}

impl Agents {
    pub fn set_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        let woken = self.woken.clone();
        self.wake = Arc::new(move || {
            if !woken.swap(true, Ordering::AcqRel) {
                wake();
            }
        });
    }

    pub fn is_agent(&self, buf: BufferId) -> bool {
        self.list.contains_key(&buf)
    }

    /// The agent buffer for `cwd` running `name`, if one is open.
    fn find(&self, name: &str, cwd: &Path) -> Option<BufferId> {
        self.list
            .iter()
            .find(|(_, a)| a.name == name && a.cwd == cwd)
            .map(|(b, _)| *b)
    }

    /// Starts `name` for the current buffer's folder, in a new buffer.
    fn start(&mut self, rt: &Runtime, name: &str) -> Result<BufferId, String> {
        let (cmd, install, mcp) = config(rt, name)?;
        let mut ed = rt.editor.borrow_mut();
        let cwd = crate::shell::buffer_cwd(&ed, ed.buffer().id);
        let n = self.index.len();
        // the full path, so Windows runs npm's .cmd shims too
        let mut cmd = cmd;
        if let Some(p) = crate::lsp::which(&cmd[0]) {
            cmd[0] = p.to_string_lossy().into_owned();
        }
        let conn = Conn::spawn_framed(n, &cmd, &cwd, self.tx.clone(), self.wake.clone(), true)
            .map_err(|e| match install.is_empty() {
                true => format!("agent: can't start `{}`: {e}", cmd[0]),
                false => format!("agent: can't start `{}` ({e}); install: {install}", cmd[0]),
            })?;
        let head = format!("# {name} · {}\n", cwd.display());
        let foot = "\n## you\n";
        let buf = ed.new_buffer(Rope::from_str(&format!("{head}{foot}")), None);
        let b = ed.buffers.get_mut(&buf).expect("just made");
        b.title = Some(format!("*agent {name}*"));
        b.kind = Some("agent".into());
        b.live = true;
        b.cwd = Some(cwd.clone());
        let at = head.chars().count();
        let out = b.marks.add(at, at);
        let end = b.text.len_chars();
        let input = b.marks.add(end, end);
        ed.show_buffer(buf);
        let mut a = Agent {
            conn,
            name: name.into(),
            cwd: cwd.clone(),
            session: None,
            next_id: 0,
            pending: HashMap::new(),
            queued: Vec::new(),
            out,
            input,
            tools: HashMap::new(),
            plan: None,
            mcp,
            auth: Vec::new(),
        };
        let caps = json!({"fs": {"readTextFile": true, "writeTextFile": true}, "terminal": false});
        request(
            &mut a,
            "initialize",
            json!({"protocolVersion": 1, "clientCapabilities": caps,
                   "clientInfo": {"name": "orbit", "version": env!("CARGO_PKG_VERSION")}}),
            Pend::Init,
        );
        self.index.push(buf);
        self.list.insert(buf, a);
        Ok(buf)
    }

    /// Sends the text typed after `## you` as the next prompt.
    fn send(&mut self, ed: &mut Editor, buf: BufferId) -> Result<(), String> {
        let a = self.list.get_mut(&buf).ok_or("not an agent buffer")?;
        let b = ed.buffers.get(&buf).ok_or("agent buffer closed")?;
        b.marks.get(a.input).ok_or("agent buffer lost its input")?;
        let (out, _) = b.marks.get(a.out).ok_or("agent buffer lost its place")?;
        let len = b.text.len_chars();
        // Everything after the transcript, minus the `## you` header: text
        // typed onto the header line itself (after <esc>, `i` lands there)
        // counts too.
        let tail = b.text.slice(out..len).to_string();
        let tail = tail.trim_start();
        let text = tail
            .strip_prefix("## you")
            .unwrap_or(tail)
            .trim()
            .to_string();
        if text.is_empty() {
            return Err("nothing to send: type your message after ## you".into());
        }
        // the input becomes part of the transcript; a fresh `## you` below
        let turn = format!("\n## you\n{text}\n\n## {}\n", a.name);
        let doc = b.text.clone();
        ed.apply_to_buffer(
            buf,
            Transaction::change(&doc, [(out, len, Some(format!("{turn}\n## you\n")))]),
        );
        let at = out + turn.chars().count();
        let b = ed.buffers.get_mut(&buf).expect("exists");
        let end = b.text.len_chars();
        b.marks.set(a.out, at, at);
        b.marks.set(a.input, end, end);
        saved(ed, buf);
        put_cursor(ed, buf, end);
        let turn_running = a.pending.values().any(|p| matches!(p, Pend::Prompt));
        let starting = a
            .pending
            .values()
            .any(|p| matches!(p, Pend::Init | Pend::Session));
        match a.session.clone() {
            Some(s) if !turn_running => prompt(a, &s, &text),
            _ => a.queued.push(text),
        }
        // a session refused earlier (not signed in): ask again
        if a.session.is_none() && !starting {
            new_session(a);
        }
        Ok(())
    }

    /// Stops the current turn; questions it asked are answered "cancelled".
    fn cancel(&mut self, ed: &mut Editor, buf: BufferId) -> Result<(), String> {
        let a = self.list.get_mut(&buf).ok_or("not an agent buffer")?;
        if let Some(s) = &a.session {
            a.conn
                .send(json!({"jsonrpc": "2.0", "method": "session/cancel",
                               "params": {"sessionId": s}}));
        }
        let mine = self.drop_asks(ed, |q| q.buf == buf);
        let a = self.list.get_mut(&buf).expect("checked");
        for q in mine {
            let reply = match q.write {
                Some(_) => json!({"jsonrpc": "2.0", "id": q.id,
                                  "error": {"code": -32000, "message": "cancelled"}}),
                None => json!({"jsonrpc": "2.0", "id": q.id,
                               "result": {"outcome": {"outcome": "cancelled"}}}),
            };
            a.conn.send(reply);
        }
        Ok(())
    }

    fn push_ask(&mut self, mut q: Ask) {
        self.next_seq += 1;
        q.seq = self.next_seq;
        self.asks.push_back(q);
    }

    /// Takes questions out of the queue; the prompt showing one of them
    /// closes (an answer typed there must not go to the next one).
    fn drop_asks(&mut self, ed: &mut Editor, f: impl Fn(&Ask) -> bool) -> Vec<Ask> {
        let (gone, rest): (VecDeque<Ask>, VecDeque<Ask>) = self.asks.drain(..).partition(|q| f(q));
        self.asks = rest;
        if gone.iter().any(|q| Some(q.seq) == self.showing) {
            self.showing = None;
            let ours = matches!(&ed.prompt, Some(p)
                if matches!(&p.kind, PromptKind::Input { command } if command == "agent.answer"));
            if ours {
                ed.prompt = None;
            }
        }
        self.ask_next(ed);
        gone.into()
    }

    /// Opens the prompt for the oldest question, if none is open.
    fn ask_next(&mut self, ed: &mut Editor) {
        if ed.prompt.is_some() {
            return;
        }
        let Some(q) = self.asks.front_mut() else {
            return;
        };
        q.shown = true;
        self.showing = Some(q.seq);
        let q = self.asks.front().expect("just seen");
        let name = self.list.get(&q.buf).map_or("agent", |a| a.name.as_str());
        let mut keys = Vec::new();
        for (k, label) in [
            ("allow_once", "(a)llow once"),
            ("allow_always", "(A)lways"),
            ("reject_once", "(r)eject"),
            ("reject_always", "(R)eject always"),
        ] {
            if q.options.iter().any(|(_, kind)| kind == k) {
                keys.push(label);
            }
        }
        let label = format!("{name} wants to: {}  {}:", q.title, keys.join(", "));
        ed.open_prompt(
            PromptKind::Input {
                command: "agent.answer".into(),
            },
            &label,
        );
    }

    /// Answers the oldest question with `a`, `A`, `r` or `R`.
    fn answer(&mut self, ed: &mut Editor, choice: &str) -> Result<(), String> {
        let Some(q) = self.asks.front() else {
            return Err("agent: nothing to answer".into());
        };
        if self.showing.is_some_and(|s| s != q.seq) {
            self.showing = None;
            self.ask_next(ed);
            return Err("agent: that question was withdrawn".into());
        }
        let kind = match choice.trim() {
            "a" | "y" => "allow_once",
            "A" => "allow_always",
            "r" | "n" => "reject_once",
            "R" => "reject_always",
            "" => {
                self.ask_next(ed);
                return Ok(());
            }
            other => {
                self.ask_next(ed);
                return Err(format!("agent: answer a, A, r or R (not {other:?})"));
            }
        };
        let Some((option, _)) = q.options.iter().find(|(_, k)| k == kind).cloned() else {
            self.ask_next(ed);
            return Err(format!("agent: `{kind}` isn't one of the choices"));
        };
        let q = self.asks.pop_front().expect("checked");
        self.showing = None;
        let Some(a) = self.list.get_mut(&q.buf) else {
            self.ask_next(ed);
            return Ok(());
        };
        let allowed = kind.starts_with("allow");
        let reply = match (&q.write, allowed) {
            (Some((path, content)), true) => match write_file(ed, path, content) {
                Ok(()) => json!({"jsonrpc": "2.0", "id": q.id, "result": {}}),
                Err(e) => json!({"jsonrpc": "2.0", "id": q.id,
                                 "error": {"code": -32000, "message": e}}),
            },
            (Some(_), false) => json!({"jsonrpc": "2.0", "id": q.id,
                                       "error": {"code": -32000, "message": "the user declined"}}),
            (None, _) => json!({"jsonrpc": "2.0", "id": q.id,
                                "result": {"outcome": {"outcome": "selected", "optionId": option}}}),
        };
        a.conn.send(reply);
        self.ask_next(ed);
        Ok(())
    }

    /// Handles what the agents sent; `true` if anything happened.
    pub fn poll(&mut self, ed: &mut Editor) -> bool {
        self.woken.store(false, Ordering::Release);
        // an agent whose buffer was closed stops (dropping it kills it)
        let closed: Vec<BufferId> = self
            .list
            .keys()
            .filter(|b| !ed.buffers.contains_key(b))
            .copied()
            .collect();
        for b in &closed {
            self.list.remove(b);
            self.drop_asks(ed, |q| q.buf == *b);
        }
        let start = std::time::Instant::now();
        let mut any = !closed.is_empty();
        loop {
            if start.elapsed() >= std::time::Duration::from_millis(10) {
                // more next time round
                (self.wake)();
                break;
            }
            let Ok(msg) = self.rx.try_recv() else { break };
            any = true;
            match msg {
                Incoming::Msg(n, v) => {
                    let buf = self.index[n];
                    self.handle(ed, buf, v);
                }
                Incoming::Exited(n) => {
                    let buf = self.index[n];
                    if let Some(a) = self.list.remove(&buf) {
                        put(ed, &a, buf, "\n> [agent exited]\n");
                        if let Some(b) = ed.buffers.get_mut(&buf) {
                            b.live = false;
                        }
                    }
                    self.drop_asks(ed, |q| q.buf == buf);
                }
            }
        }
        // a question asked while another prompt was open, or left with Esc
        if ed.prompt.is_none() {
            if let Some(q) = self.asks.front() {
                if !q.shown {
                    self.ask_next(ed);
                } else if self.reminded != Some(q.seq) {
                    self.reminded = Some(q.seq);
                    self.showing = None;
                    let name = self.list.get(&q.buf).map_or("agent", |a| a.name.as_str());
                    ed.info(format!("{name} is waiting for your answer: :agent-answer"));
                }
            }
        }
        any
    }

    fn handle(&mut self, ed: &mut Editor, buf: BufferId, v: Value) {
        let Some(a) = self.list.get_mut(&buf) else {
            return;
        };
        let method = v["method"].as_str().unwrap_or("");
        if !method.is_empty() && v.get("id").is_some() {
            return self.request_from_agent(ed, buf, &v);
        }
        if method == "session/update" {
            let u = v["params"]["update"].clone();
            update(ed, a, buf, &u);
            return;
        }
        let Some(id) = v["id"].as_i64() else { return };
        let Some(p) = a.pending.remove(&id) else {
            return;
        };
        if let Some(msg) = v["error"]["message"].as_str() {
            let mut text = format!("\n> error: {msg}\n");
            if matches!(p, Pend::Session) && !a.auth.is_empty() {
                text.push_str(&format!(
                    "> sign in, then send again: {}\n",
                    a.auth.join("; ")
                ));
            }
            put(ed, a, buf, &text);
            return;
        }
        match p {
            Pend::Init => {
                a.auth = v["result"]["authMethods"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|m| {
                        let name = m["name"].as_str().or(m["id"].as_str()).unwrap_or("?");
                        match m["description"].as_str() {
                            Some(d) => format!("{name} ({d})"),
                            None => name.to_string(),
                        }
                    })
                    .collect();
                new_session(a);
            }
            Pend::Session => {
                let Some(s) = v["result"]["sessionId"].as_str().map(String::from) else {
                    put(ed, a, buf, "\n> error: the agent gave no session\n");
                    return;
                };
                if !a.queued.is_empty() {
                    let text = a.queued.remove(0);
                    prompt(a, &s, &text);
                }
                a.session = Some(s);
            }
            Pend::Prompt => {
                let why = v["result"]["stopReason"].as_str().unwrap_or("end_turn");
                if why != "end_turn" {
                    put(ed, a, buf, &format!("\n> [{why}]\n"));
                }
                // one turn at a time: the next one typed meanwhile goes now
                if let (Some(s), false) = (a.session.clone(), a.queued.is_empty()) {
                    let text = a.queued.remove(0);
                    prompt(a, &s, &text);
                }
            }
        }
    }

    fn request_from_agent(&mut self, ed: &mut Editor, buf: BufferId, v: &Value) {
        let a = self.list.get_mut(&buf).expect("checked");
        let (id, p) = (v["id"].clone(), &v["params"]);
        let reply = |r: Result<Value, String>| match r {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": e}}),
        };
        let path = PathBuf::from(p["path"].as_str().unwrap_or(""));
        let method = v["method"].as_str().unwrap_or("");
        if method.starts_with("fs/") && !path.is_absolute() {
            a.conn.send(reply(Err(format!(
                "{}: paths must be absolute",
                path.display()
            ))));
            return;
        }
        match method {
            "fs/read_text_file" => {
                let r = read_file(ed, &path).map(|text| {
                    // `line` is 1-based; `limit` counts lines
                    let from = p["line"]
                        .as_u64()
                        .map_or(0, |l| l.saturating_sub(1) as usize);
                    let n = p["limit"].as_u64().map_or(usize::MAX, |n| n as usize);
                    let content: String = text.split_inclusive('\n').skip(from).take(n).collect();
                    json!({ "content": content })
                });
                a.conn.send(reply(r));
            }
            "fs/write_text_file" => {
                let content = p["content"].as_str().unwrap_or("").to_string();
                let unsaved = open_buffer(ed, &path).is_some_and(|b| ed.buffers[&b].modified);
                if unsaved {
                    // your edits there come first: ask
                    self.push_ask(Ask {
                        buf,
                        id,
                        title: format!("overwrite {} (it has unsaved edits)", path.display()),
                        options: vec![
                            ("allow".into(), "allow_once".into()),
                            ("reject".into(), "reject_once".into()),
                        ],
                        write: Some((path, content)),
                        seq: 0,
                        shown: false,
                    });
                    self.ask_next(ed);
                } else {
                    let r = write_file(ed, &path, &content).map(|_| json!({}));
                    a.conn.send(reply(r));
                }
            }
            "session/request_permission" => {
                let title = p["title"]
                    .as_str()
                    .or(p["toolCall"]["title"].as_str())
                    .or(p["toolCall"]["toolCallId"].as_str())
                    .unwrap_or("use a tool")
                    .to_string();
                let options = p["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|o| {
                        Some((
                            o["optionId"].as_str()?.to_string(),
                            o["kind"].as_str()?.to_string(),
                        ))
                    })
                    .collect();
                self.push_ask(Ask {
                    buf,
                    id,
                    title,
                    options,
                    write: None,
                    seq: 0,
                    shown: false,
                });
                self.ask_next(ed);
            }
            other => a.conn.send(json!({"jsonrpc": "2.0", "id": id,
                "error": {"code": -32601, "message": format!("{other}: not supported")}})),
        }
    }
}

fn request(a: &mut Agent, method: &str, params: Value, pend: Pend) {
    a.next_id += 1;
    a.pending.insert(a.next_id, pend);
    a.conn
        .send(json!({"jsonrpc": "2.0", "id": a.next_id, "method": method, "params": params}));
}

/// Asks for a session in the agent's folder, with Orbit's own MCP server
/// (your selections, diagnostics, and the commands you use).
fn new_session(a: &mut Agent) {
    let servers = match (a.mcp, std::env::current_exe()) {
        (true, Ok(exe)) => json!([{"name": "orbit", "command": exe.to_string_lossy(),
                                   "args": ["mcp"], "env": []}]),
        _ => json!([]),
    };
    let cwd = a.cwd.to_string_lossy().into_owned();
    request(
        a,
        "session/new",
        json!({"cwd": cwd, "mcpServers": servers}),
        Pend::Session,
    );
}

fn prompt(a: &mut Agent, session: &str, text: &str) {
    request(
        a,
        "session/prompt",
        json!({"sessionId": session, "prompt": [{"type": "text", "text": text}]}),
        Pend::Prompt,
    );
}

/// The buffer's agent output never counts as unsaved work.
fn saved(ed: &mut Editor, buf: BufferId) {
    if let Some(b) = ed.buffers.get_mut(&buf) {
        b.history.mark_saved();
        b.disk_mtime = b.path.as_deref().and_then(orbit_core::save::modified_time);
        b.modified = false;
    }
}

fn put_cursor(ed: &mut Editor, buf: BufferId, at: usize) {
    if ed.buffer().id == buf {
        ed.set_selection(orbit_core::Selection::point(at));
    }
}

/// Inserts `text` at `pos`; the reply point moves past it when it was there.
fn put_at(ed: &mut Editor, a: &Agent, buf: BufferId, pos: usize, text: &str) -> usize {
    let Some(b) = ed.buffers.get(&buf) else {
        return pos;
    };
    let doc = b.text.clone();
    let out = b.marks.get(a.out).map(|m| m.0);
    ed.apply_to_buffer(
        buf,
        Transaction::change(&doc, [(pos, pos, Some(text.to_string()))]),
    );
    let end = pos + text.chars().count();
    if out == Some(pos) {
        ed.buffers
            .get_mut(&buf)
            .expect("exists")
            .marks
            .set(a.out, end, end);
    }
    saved(ed, buf);
    end
}

/// Appends `text` to the transcript.
fn put(ed: &mut Editor, a: &Agent, buf: BufferId, text: &str) {
    let Some(pos) = ed
        .buffers
        .get(&buf)
        .and_then(|b| b.marks.get(a.out))
        .map(|m| m.0)
    else {
        return;
    };
    put_at(ed, a, buf, pos, text);
}

/// Replaces mark `m`'s text with `text`; the mark then covers it.
fn replace(ed: &mut Editor, buf: BufferId, m: u64, text: &str) {
    let Some(b) = ed.buffers.get(&buf) else {
        return;
    };
    let Some((s, e)) = b.marks.get(m) else { return };
    let doc = b.text.clone();
    ed.apply_to_buffer(
        buf,
        Transaction::change(&doc, [(s, e, Some(text.to_string()))]),
    );
    let b = ed.buffers.get_mut(&buf).expect("exists");
    b.marks.set(m, s, s + text.chars().count());
    saved(ed, buf);
}

fn texts(content: &Value) -> String {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| match c["type"].as_str() {
            // an edit: the file and its new text
            Some("diff") => Some(format!(
                "{}\n{}",
                c["path"].as_str().unwrap_or(""),
                c["newText"].as_str().unwrap_or("")
            )),
            _ => c["content"]["text"].as_str().map(String::from),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// One `session/update` into the buffer.
fn update(ed: &mut Editor, a: &mut Agent, buf: BufferId, u: &Value) {
    match u["sessionUpdate"].as_str().unwrap_or("") {
        "agent_message_chunk" => {
            if let Some(t) = u["content"]["text"].as_str() {
                put(ed, a, buf, t);
            }
        }
        "tool_call" | "tool_call_update" => {
            let id = u["toolCallId"].as_str().unwrap_or("").to_string();
            let line = |u: &Value, old: &str| {
                let title = u["title"].as_str().map(String::from).unwrap_or_else(|| {
                    old.trim_start_matches("> ")
                        .split(" · ")
                        .next()
                        .unwrap_or("tool")
                        .to_string()
                });
                format!("> {title} · {}", u["status"].as_str().unwrap_or("pending"))
            };
            let Some(&(mark, _)) = a.tools.get(&id) else {
                // a new tool call: its status line
                let Some(pos) = ed
                    .buffers
                    .get(&buf)
                    .and_then(|b| b.marks.get(a.out))
                    .map(|m| m.0)
                else {
                    return;
                };
                let text = line(u, "");
                let start = put_at(ed, a, buf, pos, "\n");
                let end = put_at(ed, a, buf, start, &text);
                put_at(ed, a, buf, end, "\n");
                let m = ed
                    .buffers
                    .get_mut(&buf)
                    .expect("exists")
                    .marks
                    .add(start, end);
                a.tools.insert(id.clone(), (m, None));
                if u.get("content").is_some() {
                    tool_output(ed, a, buf, &id, &texts(&u["content"]));
                }
                return;
            };
            if u.get("status").is_some() || u.get("title").is_some() {
                let Some(b) = ed.buffers.get(&buf) else {
                    return;
                };
                let old = b
                    .marks
                    .get(mark)
                    .map(|(s, e)| b.text.slice(s..e).to_string());
                replace(ed, buf, mark, &line(u, &old.unwrap_or_default()));
            }
            if u.get("content").is_some() {
                tool_output(ed, a, buf, &id, &texts(&u["content"]));
            }
        }
        "plan" => {
            let mut text = String::from("**Plan**\n");
            for e in u["entries"].as_array().into_iter().flatten() {
                let done = if e["status"] == "completed" { "x" } else { " " };
                let doing = if e["status"] == "in_progress" {
                    " (doing)"
                } else {
                    ""
                };
                text.push_str(&format!(
                    "- [{done}] {}{doing}\n",
                    e["content"].as_str().unwrap_or("")
                ));
            }
            match a.plan {
                Some(m) => replace(ed, buf, m, &text),
                None => {
                    let Some(pos) = ed
                        .buffers
                        .get(&buf)
                        .and_then(|b| b.marks.get(a.out))
                        .map(|m| m.0)
                    else {
                        return;
                    };
                    let start = put_at(ed, a, buf, pos, "\n");
                    let end = put_at(ed, a, buf, start, &text);
                    a.plan = Some(
                        ed.buffers
                            .get_mut(&buf)
                            .expect("exists")
                            .marks
                            .add(start, end),
                    );
                }
            }
        }
        _ => {}
    }
}

/// A tool call's output, folded under its status line (replaced on update).
fn tool_output(ed: &mut Editor, a: &mut Agent, buf: BufferId, id: &str, text: &str) {
    let Some(&(line, old)) = a.tools.get(id) else {
        return;
    };
    if text.is_empty() {
        return;
    }
    let block = format!("```\n{}\n```\n", text.trim_end_matches('\n'));
    let m = match old {
        Some(m) => {
            replace(ed, buf, m, &block);
            m
        }
        None => {
            let Some((_, e)) = ed.buffers.get(&buf).and_then(|b| b.marks.get(line)) else {
                return;
            };
            // past the status line's break (clamped: you may have deleted it)
            let start = (e + 1).min(ed.buffers[&buf].text.len_chars());
            let end = put_at(ed, a, buf, start, &block);
            ed.buffers
                .get_mut(&buf)
                .expect("exists")
                .marks
                .add(start, end)
        }
    };
    a.tools.insert(id.to_string(), (line, Some(m)));
    let b = ed.buffers.get_mut(&buf).expect("exists");
    if let Some((s, e)) = b.marks.get(m) {
        b.fold_if_long(s, e.saturating_sub(1), 0);
    }
}

/// A file as Orbit has it: an open buffer's text (unsaved edits included),
/// else the disk.
/// The open buffer for `path`, matched after resolving symlinks and `..`
/// (`/tmp/x` and `/private/tmp/x` are one file).
fn open_buffer(ed: &Editor, path: &Path) -> Option<BufferId> {
    let want = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    ed.buffers
        .values()
        .find(|b| {
            b.path
                .as_deref()
                .is_some_and(|p| p == path || std::fs::canonicalize(p).is_ok_and(|c| c == want))
        })
        .map(|b| b.id)
}

fn read_file(ed: &Editor, path: &Path) -> Result<String, String> {
    match open_buffer(ed, path) {
        Some(b) => Ok(ed.buffers[&b].text.to_string()),
        None => std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display())),
    }
}

/// Writes through Orbit: into the open buffer (one undo step) and saved,
/// so the agent's next command sees it; else straight to disk.
fn write_file(ed: &mut Editor, path: &Path, content: &str) -> Result<(), String> {
    let Some(buf) = open_buffer(ed, path) else {
        return orbit_core::save::atomic_write(path, &Rope::from_str(content))
            .map_err(|e| format!("{}: {e}", path.display()));
    };
    let doc = ed.buffers[&buf].text.clone();
    if let Some(change) = crate::lsp::line_diff(&doc, content) {
        ed.apply_to_buffer(buf, Transaction::change(&doc, [change]));
    }
    let text = ed.buffers[&buf].text.clone();
    orbit_core::save::atomic_write(path, &text).map_err(|e| format!("{}: {e}", path.display()))?;
    saved(ed, buf);
    ed.events.push(EditorEvent::BufferSaved { buffer: buf });
    Ok(())
}

/// The command a key runs in an agent buffer, before the keymap sees it.
pub fn key_command(agents: &Agents, ed: &Editor, key: &Key) -> Option<&'static str> {
    if !agents.is_agent(ed.buffer().id) || !ed.pending_keys.is_empty() || ed.prompt.is_some() {
        return None;
    }
    let (ctrl, alt) = (key.mods.ctrl, key.mods.alt);
    match key.code {
        KeyCode::Enter if ed.mode == Mode::Insert && !ctrl && !alt && !key.mods.shift => {
            Some("agent.send")
        }
        KeyCode::Char('c') if ctrl => Some("agent.cancel"),
        _ => None,
    }
}

pub fn run(
    rt: &Runtime,
    agents: &RefCell<Agents>,
    name: &str,
    args: &orbit_core::Args,
) -> Option<Result<(), String>> {
    if !name.starts_with("agent.") {
        return None;
    }
    let arg = args.join(" ");
    Some(match name {
        "agent.open" | "agent.start" => {
            let who = match arg.trim() {
                "" => default_name(rt),
                n => n.to_string(),
            };
            let cwd = {
                let ed = rt.editor.borrow();
                crate::shell::buffer_cwd(&ed, ed.buffer().id)
            };
            let open = agents
                .borrow()
                .find(&who, &cwd)
                .filter(|_| name == "agent.open");
            let r = match open {
                Some(b) => {
                    rt.editor.borrow_mut().show_buffer(b);
                    Ok(b)
                }
                None => agents.borrow_mut().start(rt, &who),
            };
            r.map(|b| {
                let mut ed = rt.editor.borrow_mut();
                let end = ed.buffers[&b].text.len_chars();
                put_cursor(&mut ed, b, end);
                ed.set_mode(Mode::Insert);
            })
        }
        "agent.send" => {
            let mut ed = rt.editor.borrow_mut();
            let buf = ed.buffer().id;
            agents.borrow_mut().send(&mut ed, buf)
        }
        "agent.cancel" => {
            let buf = rt.editor.borrow().buffer().id;
            agents.borrow_mut().cancel(&mut rt.editor.borrow_mut(), buf)
        }
        "agent.answer" => agents
            .borrow_mut()
            .answer(&mut rt.editor.borrow_mut(), &arg),
        other => Err(format!("{other}: not available")),
    })
}

/// `--health`: the agents in `orbit.agents` and whether they're installed.
pub fn health(rt: &Runtime, which: impl Fn(&str) -> bool) -> String {
    let mut out = String::from("\nAgents (Orbit never installs these)\n");
    let names: Vec<String> = rt
        .eval_json("(function() local t = {} for k, v in pairs(orbit.agents or {}) do if type(v) == 'table' then t[#t+1] = k end end table.sort(t) return t end)()")
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    for n in names {
        if let Ok((cmd, install, _)) = config(rt, &n) {
            let found = which(&cmd[0]);
            out.push_str(&format!(
                "  {} {n}: {}",
                if found { "✓" } else { "✗" },
                cmd.join(" ")
            ));
            match (found, install.is_empty()) {
                (false, false) => out.push_str(&format!("  install: {install}\n")),
                _ => out.push('\n'),
            }
        }
    }
    out
}
