//! M5a: AI on selections, through the real keymap and real `curl`, against
//! a local stub server (no real API is ever called).
#![cfg(unix)]
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use orbit::app::{default_runtime_dir, App, AppOptions};
use orbit_core::Key;

/// What the stub saw: (headers, body) per request.
type Seen = Arc<Mutex<Vec<(String, String)>>>;

/// A stub HTTP server answering each request with `reply(body)`.
fn stub(reply: fn(&str) -> String) -> (u16, Seen) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let seen: Seen = Arc::default();
    let s = seen.clone();
    std::thread::spawn(move || {
        for conn in l.incoming() {
            let Ok(mut c) = conn else { continue };
            let s = s.clone();
            std::thread::spawn(move || {
                let mut r = BufReader::new(c.try_clone().unwrap());
                let mut head = String::new();
                let mut len = 0;
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap();
                    }
                    head.push_str(&line);
                }
                let mut body = vec![0; len];
                r.read_exact(&mut body).unwrap();
                let body = String::from_utf8(body).unwrap();
                let out = reply(&body);
                s.lock().unwrap().push((head, body));
                let _ = write!(
                    c,
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{out}",
                    out.len()
                );
            });
        }
    });
    (port, seen)
}

fn app(port: u16, format: &str) -> App {
    let a = App::new(AppOptions {
        clean: true,
        config_dir: None,
        runtime_dir: default_runtime_dir(),
        palette: None,
    })
    .unwrap();
    let url = if format == "openai" {
        format!("http://127.0.0.1:{port}/v1")
    } else {
        format!("http://127.0.0.1:{port}/v1/messages")
    };
    a.rt.exec(
        &format!(
            r#"orbit.ai.providers.test = {{ format = "{format}", url = "{url}", model = "m1",
                 key_cmd = "echo sk-test", fallbacks = "default" }}
               orbit.ai.use.edit = "test"; orbit.ai.use.ask = "test""#
        ),
        "=t",
    )
    .unwrap();
    a
}

fn load(a: &App, text: &str) {
    let mut ed = a.rt.editor.borrow_mut();
    let b = ed.new_buffer(orbit_core::Rope::from_str(text), Some("demo.rs".into()));
    ed.show_buffer(b);
    ed.set_selection(orbit_core::Selection::point(0));
}

fn feed(a: &App, keys: &str) {
    for k in Key::parse_seq(keys).unwrap() {
        a.handle_key(k);
    }
}

fn text(a: &App) -> String {
    a.rt.editor.borrow().text().to_string()
}

fn msg(a: &App) -> String {
    a.rt.editor
        .borrow()
        .last_message()
        .map(|m| m.text.clone())
        .unwrap_or_default()
}

fn settle(a: &App) {
    assert!(a.wait_until(Duration::from_secs(10), |a| a.shell.borrow().jobs.is_idle()));
    a.poll();
}

/// Anthropic-style reply: the request's selection, upper-cased.
fn upper(body: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(body).unwrap();
    let t = v["messages"][0]["content"][0]["text"].as_str().unwrap();
    let sel = t
        .split("<selection>\n")
        .nth(1)
        .and_then(|r| r.split("\n</selection>").next())
        .unwrap_or("INSERTED");
    serde_json::json!({
        "content": [{"type": "text", "text": sel.to_uppercase()}],
        "stop_reason": "end_turn",
        "usage": {"input_tokens": 12, "output_tokens": 3}
    })
    .to_string()
}

#[test]
fn space_i_rewrites_each_selection_with_only_the_selection_sent() {
    let (port, seen) = stub(upper);
    let a = app(port, "anthropic");
    load(&a, "let foo = bar;\nsecret();\n");
    // select `foo` and `bar` (two cursors), then ask
    feed(&a, "xs(foo|bar)<ret>");
    assert_eq!(a.rt.editor.borrow().selection().len(), 2);
    feed(&a, "<space>iupper case<ret>");
    assert_eq!(
        a.rt.eval_json("orbit.ai_pending()").unwrap(),
        2,
        "statusline sees two out"
    );
    settle(&a);
    assert_eq!(a.rt.eval_json("orbit.ai_pending()").unwrap(), 0);
    assert_eq!(text(&a), "let FOO = BAR;\nsecret();\n", "{}", msg(&a));
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2, "one request per selection");
    for (head, body) in seen.iter() {
        assert!(head.to_lowercase().contains("x-api-key: sk-test"));
        assert!(head.contains("anthropic-version: 2023-06-01"));
        assert!(
            !body.contains("secret()"),
            "a selection sends only itself: {body}"
        );
        assert!(body.contains("upper case") && body.contains("\"model\":\"m1\""));
    }
    drop(seen);
    // one undo step for all of it
    feed(&a, "u");
    assert_eq!(text(&a), "let foo = bar;\nsecret();\n");
}

#[test]
fn a_cursor_inserts_with_the_whole_file_as_context() {
    let (port, seen) = stub(upper);
    let a = app(port, "anthropic");
    a.rt.exec(r#"orbit.ai.prices.m1 = { 1, 2 }"#, "=t").unwrap();
    load(&a, "fn a() {}\n\nfn b() {}\n");
    feed(&a, "j<space>iwrite a comment<ret>");
    settle(&a);
    assert_eq!(text(&a), "fn a() {}\nINSERTED\nfn b() {}\n", "{}", msg(&a));
    let body = &seen.lock().unwrap()[0].1;
    assert!(
        body.contains("fn b() {}") && body.contains("cache_control"),
        "{body}"
    );
    assert!(body.contains("<<CURSOR>>"));
    // the prompt remembers the instruction
    feed(&a, "<space>i<A-p>");
    assert_eq!(
        a.rt.editor.borrow().prompt.as_ref().unwrap().input,
        "write a comment"
    );
    feed(&a, "<esc>");
}

#[test]
fn an_error_leaves_the_text_and_says_why() {
    let (port, _) = stub(|_| {
        r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#
            .into()
    });
    let a = app(port, "anthropic");
    load(&a, "let foo = 1;\n");
    feed(&a, "we<space>iupper<ret>");
    settle(&a);
    assert_eq!(text(&a), "let foo = 1;\n");
    assert!(msg(&a).contains("invalid x-api-key"), "{}", msg(&a));
}

#[test]
fn openai_format_and_ask_into_the_ai_buffer() {
    let (port, seen) = stub(|_| {
        r#"{"choices":[{"message":{"content":"It adds."}}],"usage":{"prompt_tokens":5,"completion_tokens":2}}"#.into()
    });
    let a = app(port, "openai");
    load(&a, "fn add(a: i32) -> i32 { a + 1 }\n");
    feed(&a, "<space>Iwhat does this do<ret>");
    settle(&a);
    let ed = a.rt.editor.borrow();
    let ai = ed
        .buffers
        .values()
        .find(|b| b.title.as_deref() == Some("*ai*"))
        .unwrap();
    assert_eq!(
        ai.text.to_string(),
        "## what does this do\n\nIt adds.\n",
        "{}",
        msg(&a)
    );
    assert!(!ai.unsaved());
    let log = ed
        .buffers
        .values()
        .find(|b| b.title.as_deref() == Some("*ai-log*"))
        .unwrap();
    assert!(log.text.to_string().contains("5 tokens in, 2 out"));
    assert!(
        !log.text.to_string().contains("sk-test"),
        "the key never reaches the log"
    );
    let (head, body) = &seen.lock().unwrap()[0];
    assert!(head
        .to_lowercase()
        .contains("authorization: bearer sk-test"));
    assert!(body.contains("fn add"));
}

#[test]
fn line_selections_and_column_zero_keep_their_line_breaks() {
    let (port, _) = stub(|_| {
        r#"{"content":[{"type":"text","text":"NEW"}],"stop_reason":"end_turn","usage":{}}"#.into()
    });
    let a = app(port, "anthropic");
    load(&a, "foo\nbar\n");
    feed(&a, "x<space>iupper<ret>");
    settle(&a);
    assert_eq!(text(&a), "NEW\nbar\n", "{}", msg(&a));
    // a cursor at the start of a non-empty line: the reply gets its own line
    feed(&a, "<esc>gg<space>icomment<ret>");
    settle(&a);
    assert_eq!(text(&a), "NEW\nNEW\nbar\n", "{}", msg(&a));
}

#[test]
fn crlf_files_stay_crlf() {
    let (port, _) = stub(|_| {
        r#"{"content":[{"type":"text","text":"A\nB\n"}],"stop_reason":"end_turn","usage":{}}"#
            .into()
    });
    let a = app(port, "anthropic");
    load(&a, "foo\r\nbar\r\n");
    feed(&a, "x<space>itwo lines<ret>");
    settle(&a);
    assert_eq!(text(&a), "A\r\nB\r\nbar\r\n", "{}", msg(&a));
}

#[test]
fn a_key_with_a_line_break_is_refused() {
    let (port, seen) = stub(upper);
    let a = app(port, "anthropic");
    a.rt.exec(
        r#"orbit.ai.providers.test.key_cmd = "printf 'sk-a\\nX-Evil: 1'""#,
        "=t",
    )
    .unwrap();
    load(&a, "let foo = 1;\n");
    feed(&a, "we<space>iupper<ret>");
    settle(&a);
    assert!(msg(&a).contains("line break"), "{}", msg(&a));
    assert!(!msg(&a).contains("sk-a"), "the error never shows the key");
    assert!(seen.lock().unwrap().is_empty());
}

#[test]
fn cancel_from_the_source_buffer_stops_an_ask() {
    let (port, _) = stub(|b| {
        std::thread::sleep(Duration::from_secs(3));
        upper(b)
    });
    let a = app(port, "anthropic");
    load(&a, "fn x() {}\n");
    feed(&a, "<space>Iwhy<ret>");
    assert_eq!(a.rt.eval_json("orbit.ai_pending()").unwrap(), 1);
    a.rt.dispatch("shell.cancel", &vec![], None).unwrap();
    settle(&a);
    assert_eq!(a.rt.eval_json("orbit.ai_pending()").unwrap(), 0);
}

#[test]
fn a_reply_for_text_deleted_meanwhile_is_dropped() {
    let (port, _seen) = stub(upper);
    let a = app(port, "anthropic");
    load(&a, "one two\n");
    feed(&a, "e<space>iupper<ret>d");
    settle(&a);
    assert_eq!(text(&a), " two\n", "{}", msg(&a));
}
