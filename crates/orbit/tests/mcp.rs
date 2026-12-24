//! M3c: `orbit mcp`, message by message, against an editor in this process
//! (the socket call is replaced by a direct call to the same handler).
use orbit::app::{default_runtime_dir, App, AppOptions};
use orbit::mcp::Server;
use orbit::rpc::{handle, Request};
use serde_json::{json, Value};

fn app(text: &str) -> App {
    let app = App::new(AppOptions {
        clean: true,
        config_dir: None,
        runtime_dir: default_runtime_dir(),
        palette: None,
    })
    .unwrap();
    app.rt
        .as_command(|| app.rt.editor.borrow_mut().insert_text(text));
    app
}

fn server(app: &App, no_shell: bool) -> Server<'_> {
    Server {
        call: Box::new(move |method, params| {
            let req = Request {
                id: Some(json!(1)),
                method: method.into(),
                params,
            };
            handle(&app.rt, &req).map_err(|e| e.message)
        }),
        no_shell,
    }
}

/// Sends one request; returns its result.
fn rpc(s: &Server, method: &str, params: Value) -> Value {
    let line = json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params}).to_string();
    let reply: Value = serde_json::from_str(&s.handle_line(&line).unwrap()).unwrap();
    assert_eq!(reply["id"], 7);
    reply
}

/// Calls a tool; returns (text, is_error).
fn tool(s: &Server, name: &str, args: Value) -> (String, bool) {
    let r = rpc(s, "tools/call", json!({"name": name, "arguments": args}));
    let res = &r["result"];
    (
        res["content"][0]["text"].as_str().unwrap().to_string(),
        res["isError"].as_bool().unwrap(),
    )
}

fn text(app: &App) -> String {
    app.rt.editor.borrow().text().to_string()
}

#[test]
fn handshake_and_tool_list() {
    let a = app("");
    let s = server(&a, false);
    let r = rpc(
        &s,
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {}}),
    );
    assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(r["result"]["serverInfo"]["name"], "orbit");
    let r = rpc(&s, "initialize", json!({"protocolVersion": "1999-01-01"}));
    assert_eq!(
        r["result"]["protocolVersion"], "2025-11-25",
        "ours when unknown"
    );
    assert!(s
        .handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
        .is_none());
    let names: Vec<String> = rpc(&s, "tools/list", json!({}))["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        names,
        [
            "state",
            "read_buffer",
            "edit_buffer",
            "open_file",
            "list_commands",
            "run_command",
            "diagnostics",
            "select"
        ]
    );
    // newer clients probe with server/discover and fall back on an error
    assert_eq!(
        rpc(&s, "server/discover", json!({}))["error"]["code"],
        -32601
    );
    // an unknown tool is a protocol error; a client's response gets no reply
    assert_eq!(
        rpc(&s, "tools/call", json!({"name": "nope"}))["error"]["code"],
        -32602
    );
    assert!(s
        .handle_line(r#"{"jsonrpc":"2.0","id":3,"result":{}}"#)
        .is_none());
}

#[test]
fn read_edit_and_undo() {
    let a = app("one\ntwo\nthree\n");
    let s = server(&a, false);
    let (t, err) = tool(&s, "read_buffer", json!({"start_line": 2, "end_line": 3}));
    assert!(!err);
    assert!(
        t.contains("    2\ttwo\n    3\tthree\n") && !t.contains("one"),
        "{t}"
    );
    let (t, err) = tool(
        &s,
        "edit_buffer",
        json!({"edits": [{"start_line": 2, "text": "TWO"}, {"old_text": "three", "new_text": "3"}]}),
    );
    assert!(!err, "{t}");
    assert_eq!(text(&a), "one\nTWO\n3\n");
    a.rt.dispatch("edit.undo", &vec![], None).unwrap();
    assert_eq!(
        text(&a),
        "one\nTWO\nthree\n",
        "each edit is its own undo step"
    );
    let (t, err) = tool(
        &s,
        "edit_buffer",
        json!({"edits": [{"old_text": "nope", "new_text": "x"}]}),
    );
    assert!(err && t.contains("not found"), "{t}");
    // all or nothing: a bad second edit leaves the first unapplied
    let before = text(&a);
    let (t, err) = tool(
        &s,
        "edit_buffer",
        json!({"edits": [{"start_line": 1, "text": "X"}, {"start_line": 99, "text": "Y"}]}),
    );
    assert!(err && t.contains("nothing was changed"), "{t}");
    assert_eq!(text(&a), before);
}

#[test]
fn commands_select_diagnostics_and_files() {
    let a = app("alpha\nbeta\n");
    let s = server(&a, false);
    let (t, err) = tool(&s, "select", json!({"ranges": [{"start_line": 2}]}));
    assert!(!err, "{t}");
    {
        let ed = a.rt.editor.borrow();
        let r = ed.selection().primary();
        assert_eq!(ed.text().slice(r.from()..r.to()).to_string(), "beta\n");
    }
    let (t, err) = tool(&s, "run_command", json!({"name": "edit.delete"}));
    assert!(!err, "{t}");
    assert_eq!(text(&a), "alpha\n");
    let (t, _) = tool(&s, "list_commands", json!({}));
    assert!(t.contains("\"file.save\""));
    let (t, err) = tool(&s, "diagnostics", json!({}));
    assert!(!err && t.trim() == "[]", "{t}");
    let dir = std::env::temp_dir().join(format!("orbit-mcp-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("m.txt");
    std::fs::write(&f, "file text\n").unwrap();
    let (t, err) = tool(&s, "open_file", json!({"path": f.display().to_string()}));
    assert!(!err && t.contains("as buffer"), "{t}");
    assert_eq!(text(&a), "file text\n");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn shell_allowed_unless_restricted() {
    let a = app("");
    let open = server(&a, false);
    let (_, err) = tool(
        &open,
        "run_command",
        json!({"name": "lua.eval", "args": ["mcp_ran = true"]}),
    );
    assert!(!err);
    assert!(a.rt.lua.globals().get::<bool>("mcp_ran").unwrap());
    let closed = server(&a, true);
    let (t, err) = tool(&closed, "run_command", json!({"name": "shell.run_line"}));
    assert!(err && t.contains("--no-shell"), "{t}");
    let (_, err) = tool(&closed, "run_command", json!({"name": "edit.undo"}));
    assert!(!err, "other commands still run");
}

#[test]
fn no_shell_refuses_every_way_to_run_a_program() {
    let a = app("");
    let s = server(&a, true);
    for name in [
        "runbook.run",
        "process.open",
        "terminal.open",
        "repl.send",
        "agent.start",
    ] {
        let (msg, err) = tool(&s, "run_command", json!({"name": name, "args": ["true"]}));
        assert!(err, "{name} ran: {msg}");
    }
}

#[test]
fn a_buffer_id_as_a_string_is_that_buffer_and_junk_is_an_error() {
    let a = app("one\n");
    let s = server(&a, false);
    let id = a.rt.editor.borrow().buffer().id;
    let (_, err) = tool(&s, "read_buffer", json!({"buffer": id.to_string()}));
    assert!(!err);
    let (msg, err) = tool(&s, "read_buffer", json!({"buffer": "three"}));
    assert!(err && msg.contains("expected a buffer id"), "{msg}");
}
