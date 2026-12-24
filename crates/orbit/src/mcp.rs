//! `orbit mcp`: a Model Context Protocol server over stdio that drives the
//! running editor through its socket (the same API as `orbit ctl`).
//!
//! Everything is allowed by default, shell commands included: it is your
//! agent on your own socket. `--no-shell` refuses shell, runner and Lua
//! commands.

use std::io::{BufRead, Write};

use serde_json::{json, Value};

pub const USAGE: &str = "usage: orbit mcp [--socket NAME] [--no-shell]

Add to an MCP client (Claude Code: `claude mcp add orbit -- orbit mcp`).
It drives the orbit in $ORBIT_SOCKET, or the latest one started.";

/// Protocol versions with the initialize handshake that this server speaks;
/// the client's is echoed when it is one of them.
/// (2025-03-26 is left out: it requires JSON-RPC batches.)
const VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2024-11-05"];

/// The socket call: (method, params) → result or an error message.
pub type Call<'a> = dyn Fn(&str, Value) -> Result<Value, String> + 'a;

pub struct Server<'a> {
    pub call: Box<Call<'a>>,
    pub no_shell: bool,
}

pub fn main(args: &[String]) -> i32 {
    let mut socket = None;
    let mut no_shell = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--socket" => socket = it.next().cloned(),
            "--no-shell" => no_shell = true,
            "--help" | "-h" => {
                println!("{USAGE}");
                return 0;
            }
            _ => {
                eprintln!("{USAGE}");
                return 2;
            }
        }
    }
    // found at the first call (the agent may start before the editor), then
    // kept: a second orbit started later must not receive this agent's edits
    let pinned: std::cell::RefCell<Option<String>> = std::cell::RefCell::new(None);
    let server = Server {
        call: Box::new(move |method, params| {
            let known = pinned.borrow().clone();
            let endpoint = match known.clone() {
                Some(e) => e,
                None => crate::ctl::endpoint(socket.clone())
                    .ok_or("no running orbit found (start orbit, or set ORBIT_SOCKET)")?,
            };
            match call_with_timeout(&endpoint, method, params) {
                Ok(v) => {
                    pinned.replace(Some(endpoint));
                    Ok(v)
                }
                // the orbit answered: the call itself failed (a typo, a bad id)
                Err(e) if known.is_some() && crate::ctl::call(&endpoint, "state.get", Value::Null).is_ok() => Err(e),
                Err(e) if known.is_some() => Err(format!(
                    "{e} (this agent stays with the orbit it first reached; restart the MCP server to switch)"
                )),
                Err(e) => Err(e),
            }
        }),
        no_shell,
    };
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let mut out = std::io::stdout().lock();
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match input.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        // invalid UTF-8 becomes a parse error reply, not an exit
        let line = String::from_utf8_lossy(&buf);
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(reply) = server.handle_line(line) {
            if writeln!(out, "{reply}").and_then(|_| out.flush()).is_err() {
                break;
            }
        }
    }
    0
}

/// A socket call that gives up after 10 s (a suspended or busy editor).
fn call_with_timeout(endpoint: &str, method: &str, params: Value) -> Result<Value, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let (e, m) = (endpoint.to_string(), method.to_string());
    std::thread::spawn(move || {
        let _ = tx.send(crate::ctl::call(&e, &m, params));
    });
    rx.recv_timeout(std::time::Duration::from_secs(10))
        .unwrap_or_else(|_| {
            Err("orbit did not answer within 10 s (is it suspended or busy?)".into())
        })
}

impl Server<'_> {
    /// One message in, at most one message out.
    pub fn handle_line(&self, line: &str) -> Option<String> {
        let msg: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                return Some(
                    json!({"jsonrpc": "2.0", "id": null,
                        "error": {"code": -32700, "message": format!("parse error: {e}")}})
                    .to_string(),
                )
            }
        };
        let id = msg.get("id").cloned()?; // notifications get no reply
        let method = msg.get("method")?.as_str().unwrap_or(""); // nor do responses
        let reply = match method {
            "initialize" => {
                let asked = msg["params"]["protocolVersion"].as_str().unwrap_or("");
                let version = VERSIONS
                    .iter()
                    .find(|v| **v == asked)
                    .unwrap_or(&VERSIONS[0]);
                Ok(json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "orbit", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": "Drives the Orbit editor the user is looking at. \
                        Call `state` first: it lists buffers (with ids), the focused one and selections. \
                        Lines are 1-based. Each edit is one undo step the user can undo with `u`.",
                }))
            }
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": tools() })),
            "tools/call" if !TOOLS.contains(&msg["params"]["name"].as_str().unwrap_or("")) => {
                Err((-32602, format!("unknown tool {}", msg["params"]["name"])))
            }
            "tools/call" => {
                let name = msg["params"]["name"].as_str().unwrap_or("");
                let args = msg["params"]["arguments"].clone();
                let (text, is_error) = match self.tool(name, &args) {
                    Ok(v) => (
                        match v {
                            Value::String(s) => s,
                            v => serde_json::to_string_pretty(&v).unwrap_or_default(),
                        },
                        false,
                    ),
                    Err(e) => (e, true),
                };
                Ok(json!({ "content": [{ "type": "text", "text": text }], "isError": is_error }))
            }
            _ => Err((-32601, format!("unknown method {method}"))),
        };
        Some(
            match reply {
                Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                Err((code, message)) => {
                    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
                }
            }
            .to_string(),
        )
    }

    fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        (self.call)(method, params)
    }

    /// The buffer named by `args.buffer`, or the focused one.
    fn buffer(&self, args: &Value) -> Result<u64, String> {
        if let Some(id) = buffer_id(args)? {
            return Ok(id);
        }
        let s = self.call("state.get", Value::Null)?;
        focused(&s)
            .map(|(b, _)| b)
            .ok_or_else(|| "no focused buffer".into())
    }

    fn text(&self, buffer: u64) -> Result<String, String> {
        let r = self.call("buffer.read", json!({ "id": buffer }))?;
        Ok(r["text"].as_str().unwrap_or("").to_string())
    }

    fn tool(&self, name: &str, args: &Value) -> Result<Value, String> {
        match name {
            "state" => self.call("state.get", Value::Null),
            "read_buffer" => {
                let id = self.buffer(args)?;
                let text = self.text(id)?;
                let lines: Vec<&str> = text.split_inclusive('\n').collect();
                let start = args["start_line"].as_u64().unwrap_or(1).max(1) as usize;
                let end = args["end_line"]
                    .as_u64()
                    .map_or(lines.len(), |e| e as usize)
                    .min(lines.len());
                // numbered, so edits can name lines
                let mut out = String::new();
                for (i, l) in lines.iter().enumerate().take(end).skip(start - 1) {
                    out.push_str(&format!("{:>5}\t{}", i + 1, l));
                }
                if !out.ends_with('\n') && !out.is_empty() {
                    out.push('\n');
                }
                Ok(Value::String(format!(
                    "buffer {id}, lines {start}-{end} of {}\n{out}",
                    lines.len()
                )))
            }
            "edit_buffer" => {
                let id = self.buffer(args)?;
                let edits = args["edits"]
                    .as_array()
                    .ok_or("edits: a list is required")?;
                // check every edit on a copy first: all or nothing
                let mut text = self.text(id)?;
                let mut planned = Vec::new();
                for (n, e) in edits.iter().enumerate() {
                    let (from, to, new) = edit_range(&text, e)
                        .map_err(|m| format!("edit {}: {m} (nothing was changed)", n + 1))?;
                    text.replace_range(from..to, &new);
                    planned.push((from, to, new));
                }
                for (n, (from, to, new)) in planned.into_iter().enumerate() {
                    self.call(
                        "buffer.edit",
                        json!({ "id": id, "from": from, "to": to, "text": new }),
                    )
                    .map_err(|m| {
                        format!("edit {}: {m} (the edits before it were applied)", n + 1)
                    })?;
                }
                Ok(Value::String(format!(
                    "applied {} edit(s) to buffer {id}; each is one undo step",
                    edits.len()
                )))
            }
            "open_file" => {
                let path = args["path"].as_str().ok_or("path is required")?;
                // relative paths are the editor's: resolve them as it would
                let s = self.call("state.get", Value::Null)?;
                let mut full = std::path::PathBuf::from(path);
                if let (false, Some(cwd)) = (full.is_absolute(), s["cwd"].as_str()) {
                    full = std::path::Path::new(cwd).join(path);
                }
                let exists = full.exists();
                if exists && !full.is_file() {
                    return Err(format!("{path} is not a regular file"));
                }
                let full = full.display().to_string();
                self.call(
                    "command.run",
                    json!({ "name": "file.open", "args": [full] }),
                )?;
                let s = self.call("state.get", Value::Null)?;
                let (b, _) = focused(&s).ok_or("no focused buffer")?;
                let note = if exists {
                    ""
                } else {
                    " (a new file: it didn't exist)"
                };
                Ok(Value::String(format!("opened {path} as buffer {b}{note}")))
            }
            "list_commands" => self.call("command.list", Value::Null),
            "run_command" => {
                let name = args["name"].as_str().ok_or("name is required")?;
                if self.no_shell && is_shell(name) {
                    return Err(format!(
                        "{name} is refused: orbit mcp was started with --no-shell"
                    ));
                }
                let a: Vec<String> = args["args"]
                    .as_array()
                    .map(|v| {
                        v.iter()
                            .map(|x| x.as_str().map_or_else(|| x.to_string(), String::from))
                            .collect()
                    })
                    .unwrap_or_default();
                let mut p = json!({ "name": name, "args": a });
                if let Some(c) = args["count"].as_u64() {
                    p["count"] = json!(c);
                }
                self.call("command.run", p)?;
                Ok(Value::String(format!("ran {name}")))
            }
            "diagnostics" => {
                let id = self.buffer(args)?;
                self.call("buffer.diagnostics", json!({ "id": id }))
            }
            "select" => {
                let s = self.call("state.get", Value::Null)?;
                let (buf, view) = focused(&s).ok_or("no focused view")?;
                let id = buffer_id(args)?.unwrap_or(buf);
                if id != buf {
                    return Err("select works on the focused buffer: open_file it first".into());
                }
                let text = self.text(id)?;
                let ranges = args["ranges"]
                    .as_array()
                    .ok_or("ranges: a list is required")?;
                let mut out = Vec::new();
                for r in ranges {
                    let (a, z) = line_span(&text, r)?;
                    out.push(json!([a, z]));
                }
                self.call("selection.set", json!({ "view": view, "ranges": out }))?;
                Ok(Value::String(format!("{} selection(s) set", out.len())))
            }
            _ => Err(format!("unknown tool {name}")),
        }
    }
}

const TOOLS: &[&str] = &[
    "state",
    "read_buffer",
    "edit_buffer",
    "open_file",
    "list_commands",
    "run_command",
    "diagnostics",
    "select",
];

/// `args.buffer` as an id: a number or a string of digits; anything else
/// is an error rather than silently meaning the focused buffer.
fn buffer_id(args: &Value) -> Result<Option<u64>, String> {
    match &args["buffer"] {
        Value::Null => Ok(None),
        v => v
            .as_u64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
            .map(Some)
            .ok_or_else(|| format!("buffer: expected a buffer id, got {v}")),
    }
}

/// Commands `--no-shell` refuses: they run programs, arbitrary Lua, or
/// start agents. Not a sandbox: an agent that can save files can still
/// get code run.
fn is_shell(name: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "shell.",
        "lua.",
        "runbook.",
        "process.",
        "terminal.",
        "repl.",
        "agent.",
    ];
    name == "run" || PREFIXES.iter().any(|p| name.starts_with(p))
}

/// (buffer, view) of the focused view in a state.get result.
fn focused(state: &Value) -> Option<(u64, u64)> {
    let focus = state["focus"].as_u64()?;
    let v = state["views"]
        .as_array()?
        .iter()
        .find(|v| v["id"].as_u64() == Some(focus))?;
    Some((v["buffer"].as_u64()?, focus))
}

/// Byte offset where 1-based `line` starts (the end of the text past the end).
fn line_start(text: &str, line: usize) -> usize {
    if line <= 1 {
        return 0;
    }
    text.match_indices('\n')
        .nth(line - 2)
        .map_or(text.len(), |(i, _)| i + 1)
}

/// An edit: `{start_line, end_line, text}` replaces whole lines (end_line =
/// start_line - 1 inserts before start_line); `{old_text, new_text}`
/// replaces text that occurs exactly once.
fn edit_range(text: &str, e: &Value) -> Result<(usize, usize, String), String> {
    if let Some(old) = e["old_text"].as_str() {
        let new = e["new_text"]
            .as_str()
            .ok_or("new_text is required with old_text")?;
        if old.is_empty() {
            return Err("old_text is empty".into());
        }
        let mut found = text.match_indices(old);
        let (at, _) = found.next().ok_or("old_text not found")?;
        if found.next().is_some() {
            return Err("old_text occurs more than once: include more context".into());
        }
        return Ok((at, at + old.len(), new.to_string()));
    }
    let start = e["start_line"]
        .as_u64()
        .ok_or("start_line (or old_text) is required")? as usize;
    let mut end = e["end_line"].as_u64().map_or(start, |x| x as usize);
    let mut new = e["text"].as_str().ok_or("text is required")?.to_string();
    let n = text.split_inclusive('\n').count();
    if n == 0 && start == 1 {
        end = 0; // an empty buffer's only line: replacing it is inserting
    }
    // keep the file's line endings
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    if eol == "\r\n" {
        new = new.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    if start == 0 || start > n.saturating_add(1) || end.saturating_add(1) < start || end > n {
        return Err(format!("lines {start}-{end} are outside 1-{n}"));
    }
    let (from, to) = (
        line_start(text, start),
        line_start(text, end.saturating_add(1)),
    );
    if end < start && from == text.len() && !text.is_empty() && !text.ends_with('\n') {
        // appending after a last line that has no line break
        return Ok((from, to, format!("{eol}{new}")));
    }
    // whole lines in, whole lines out: keep the line break the range had
    if !new.is_empty()
        && !new.ends_with('\n')
        && (to > from && text[..to].ends_with('\n') || end < start)
    {
        new.push_str(eol);
    }
    Ok((from, to, new))
}

/// A selection: `{start_line, end_line}` (whole lines) or `{from, to}`
/// (byte offsets) → (anchor, head) byte offsets.
fn line_span(text: &str, r: &Value) -> Result<(usize, usize), String> {
    if let (Some(a), Some(z)) = (r["from"].as_u64(), r["to"].as_u64()) {
        return Ok((a as usize, z as usize));
    }
    let s = r["start_line"]
        .as_u64()
        .ok_or("each range needs start_line or from/to")? as usize;
    let e = r["end_line"].as_u64().map_or(s, |x| x as usize);
    Ok((line_start(text, s), line_start(text, e.saturating_add(1))))
}

fn tools() -> Value {
    let buffer = json!({ "type": "integer", "description": "buffer id from `state`; default: the focused buffer" });
    json!([
        { "name": "state", "description": "Open buffers (id, name, path, modified, line count), the focused view, mode and selections (byte offsets).",
          "inputSchema": { "type": "object", "properties": {} } },
        { "name": "read_buffer", "description": "Read a buffer's text, with line numbers. Includes unsaved changes.",
          "inputSchema": { "type": "object", "properties": {
              "buffer": buffer,
              "start_line": { "type": "integer", "description": "first line, 1-based (default 1)" },
              "end_line": { "type": "integer", "description": "last line, inclusive (default: the end)" } } } },
        { "name": "edit_buffer", "description": "Edit a buffer, in order. Each edit is either {start_line, end_line, text} (replace those whole lines; end_line = start_line - 1 inserts before start_line) or {old_text, new_text} (old_text must occur exactly once). Line numbers refer to the text as each edit is applied. Each edit is one undo step; the file is not saved (run_command file.save).",
          "inputSchema": { "type": "object", "required": ["edits"], "properties": {
              "buffer": buffer,
              "edits": { "type": "array", "items": { "type": "object", "properties": {
                  "start_line": { "type": "integer" }, "end_line": { "type": "integer" }, "text": { "type": "string" },
                  "old_text": { "type": "string" }, "new_text": { "type": "string" } } } } } } },
        { "name": "open_file", "description": "Open a file in the focused window (relative paths are from the editor's folder).",
          "inputSchema": { "type": "object", "required": ["path"], "properties": { "path": { "type": "string" } } } },
        { "name": "list_commands", "description": "Every command the editor has, with a description.",
          "inputSchema": { "type": "object", "properties": {} } },
        { "name": "run_command", "description": "Run an editor command by name, as a key would (e.g. file.save, lsp.format, shell.run_line).",
          "inputSchema": { "type": "object", "required": ["name"], "properties": {
              "name": { "type": "string" },
              "args": { "type": "array", "items": { "type": "string" } },
              "count": { "type": "integer" } } } },
        { "name": "diagnostics", "description": "Errors and warnings from language servers and linters for a buffer.",
          "inputSchema": { "type": "object", "properties": { "buffer": buffer } } },
        { "name": "select", "description": "Set the focused view's selections: each range is {start_line, end_line} (whole lines) or {from, to} (byte offsets). The user sees them.",
          "inputSchema": { "type": "object", "required": ["ranges"], "properties": {
              "buffer": buffer,
              "ranges": { "type": "array", "items": { "type": "object" } } } } },
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_edits() {
        let t = "a\nb\nc\n";
        assert_eq!(
            edit_range(t, &json!({"start_line": 2, "text": "B"})).unwrap(),
            (2, 4, "B\n".into())
        );
        assert_eq!(
            edit_range(t, &json!({"start_line": 2, "end_line": 3, "text": ""})).unwrap(),
            (2, 6, "".into())
        );
        // insert before line 1
        assert_eq!(
            edit_range(t, &json!({"start_line": 1, "end_line": 0, "text": "z"})).unwrap(),
            (0, 0, "z\n".into())
        );
        // append after the last line
        assert_eq!(
            edit_range(t, &json!({"start_line": 4, "end_line": 3, "text": "d"})).unwrap(),
            (6, 6, "d\n".into())
        );
        assert!(edit_range(t, &json!({"start_line": 9, "text": "x"})).is_err());
        assert_eq!(
            edit_range(t, &json!({"old_text": "b\nc", "new_text": "x"})).unwrap(),
            (2, 5, "x".into())
        );
        assert!(edit_range("aa", &json!({"old_text": "a", "new_text": "x"})).is_err());
        // CRLF stays CRLF; an empty buffer takes line 1; huge numbers don't panic
        assert_eq!(
            edit_range("a\r\nb\r\n", &json!({"start_line": 1, "text": "X"})).unwrap(),
            (0, 3, "X\r\n".into())
        );
        assert_eq!(
            edit_range("", &json!({"start_line": 1, "text": "hi"})).unwrap(),
            (0, 0, "hi\n".into())
        );
        assert!(edit_range(
            t,
            &json!({"start_line": 1, "end_line": u64::MAX, "text": ""})
        )
        .is_err());
        assert_eq!(
            line_span(t, &json!({"start_line": 1, "end_line": u64::MAX})).unwrap(),
            (0, 6)
        );
    }
}
