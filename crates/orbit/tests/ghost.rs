//! M5b: AI ghost text through the real keymap and real curl, against a
//! local stub server (no real API is ever called).
#![cfg(unix)]
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use orbit::app::{default_runtime_dir, App, AppOptions};
use orbit_core::Key;

type Seen = Arc<Mutex<Vec<(String, String)>>>;

/// A stub HTTP server answering every request with `reply`.
fn stub(reply: &'static str) -> (u16, Seen) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let seen: Seen = Arc::default();
    let s = seen.clone();
    std::thread::spawn(move || {
        for conn in l.incoming() {
            let Ok(mut c) = conn else { continue };
            let mut r = BufReader::new(c.try_clone().unwrap());
            let (mut head, mut len) = (String::new(), 0);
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
            s.lock()
                .unwrap()
                .push((head, String::from_utf8(body).unwrap()));
            let _ = write!(
                c,
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                reply.len()
            );
        }
    });
    (port, seen)
}

fn app(provider: &str) -> App {
    let a = App::new(AppOptions {
        clean: true,
        config_dir: None,
        runtime_dir: default_runtime_dir(),
        palette: None,
    })
    .unwrap();
    a.rt.exec(
        &format!("orbit.ai.providers.test = {provider}; orbit.ai.use.ghost = 'test'"),
        "=t",
    )
    .unwrap();
    let mut ed = a.rt.editor.borrow_mut();
    let b = ed.new_buffer(
        orbit_core::Rope::from_str("fn add(a: i32) -> i32 {\n}\n"),
        Some("x.rs".into()),
    );
    ed.show_buffer(b);
    drop(ed);
    a
}

fn feed(a: &App, keys: &str) {
    for k in Key::parse_seq(keys).unwrap() {
        a.handle_key(k);
    }
}

fn text(a: &App) -> String {
    a.rt.editor.borrow().text().to_string()
}

fn settle(a: &App) {
    assert!(a.wait_until(Duration::from_secs(10), |a| a.shell.borrow().jobs.is_idle()));
    a.poll();
}

fn ghost(a: &App) -> Option<String> {
    a.rt.editor.borrow().ghost().map(|g| g.text.clone())
}

const ANTHROPIC: &str = r#"{"content":[{"type":"text","text":"\n    a + 1"}],"stop_reason":"end_turn","usage":{"input_tokens":9,"output_tokens":4}}"#;

fn claude(port: u16) -> String {
    format!(
        r#"{{ format = "anthropic", url = "http://127.0.0.1:{port}/v1/messages", model = "m",
             key_cmd = "echo sk-t", thinking = "disabled" }}"#
    )
}

#[test]
fn alt_backslash_suggests_and_tab_takes_it() {
    let (port, seen) = stub(ANTHROPIC);
    let a = app(&claude(port));
    feed(&a, "A<A-\\>");
    settle(&a);
    assert_eq!(ghost(&a).as_deref(), Some("\n    a + 1"));
    assert_eq!(
        text(&a),
        "fn add(a: i32) -> i32 {\n}\n",
        "a suggestion is not text"
    );
    feed(&a, "<tab>");
    assert_eq!(text(&a), "fn add(a: i32) -> i32 {\n    a + 1\n}\n");
    assert_eq!(ghost(&a), None);
    let (head, body) = &seen.lock().unwrap()[0];
    assert!(head.to_lowercase().contains("x-api-key: sk-t"));
    assert!(
        body.contains("<CURSOR>") && body.contains(r#""thinking":{"type":"disabled"}"#),
        "{body}"
    );
    assert!(
        body.contains(r#""max_tokens":128"#),
        "ghost replies are capped"
    );
}

#[test]
fn typing_drops_a_suggestion_and_tab_is_a_tab_again() {
    let (port, _) = stub(ANTHROPIC);
    let a = app(&claude(port));
    feed(&a, "A<A-\\>");
    settle(&a);
    assert!(ghost(&a).is_some());
    feed(&a, "x");
    assert_eq!(ghost(&a), None, "stale after an edit");
    feed(&a, "<tab>");
    assert!(!text(&a).contains("a + 1"));
}

#[test]
fn ollama_gets_its_native_suffix() {
    let (port, seen) = stub(
        r#"{"model":"q","response":"  a + 1","done":true,"prompt_eval_count":5,"eval_count":3}"#,
    );
    let a = app(&format!(
        r#"{{ format = "ollama", url = "http://127.0.0.1:{port}", model = "q" }}"#
    ));
    feed(&a, "A<A-\\>");
    settle(&a);
    assert_eq!(ghost(&a).as_deref(), Some("  a + 1"));
    let (head, body) = &seen.lock().unwrap()[0];
    assert!(head.starts_with("POST /api/generate"), "{head}");
    let v: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(v["prompt"], "fn add(a: i32) -> i32 {");
    assert_eq!(v["suffix"], "\n}\n");
    assert_eq!(v["stream"], false);
}

#[test]
fn the_idle_timer_asks_only_when_turned_on() {
    let (port, seen) = stub(ANTHROPIC);
    let a = app(&claude(port));
    feed(&a, "Ax");
    assert_eq!(a.next_tick(), None, "off by default");
    a.rt.exec("orbit.ai.ghost = true", "=t").unwrap();
    feed(&a, "y");
    assert!(a.next_tick().is_some());
    a.tick(Instant::now() + Duration::from_secs(1));
    assert_eq!(a.next_tick(), None);
    settle(&a);
    assert_eq!(seen.lock().unwrap().len(), 1);
    assert!(ghost(&a).is_some());
}

#[test]
fn mid_line_is_refused_when_asked() {
    let (port, seen) = stub(ANTHROPIC);
    let a = app(&claude(port));
    feed(&a, "i<A-\\>");
    settle(&a);
    let m =
        a.rt.editor
            .borrow()
            .last_message()
            .map(|m| m.text.clone())
            .unwrap_or_default();
    assert!(m.contains("end of a line"), "{m}");
    assert!(seen.lock().unwrap().is_empty());
}

#[test]
fn esc_drops_a_suggestion_for_good() {
    let (port, _) = stub(ANTHROPIC);
    let a = app(&claude(port));
    feed(&a, "A<A-\\>");
    settle(&a);
    assert!(ghost(&a).is_some());
    feed(&a, "<esc>A");
    assert_eq!(
        ghost(&a),
        None,
        "doesn't come back on re-entering insert mode"
    );
    feed(&a, "<tab>");
    assert!(!text(&a).contains("a + 1"));
}

#[test]
fn a_reply_after_leaving_insert_mode_is_dropped() {
    let (port, _) = stub(ANTHROPIC);
    let a = app(&claude(port));
    feed(&a, "A<A-\\>");
    a.rt.editor.borrow_mut().set_mode(orbit_core::Mode::Normal);
    settle(&a);
    feed(&a, "A");
    assert_eq!(ghost(&a), None);
}

#[test]
fn before_auto_paired_closers_still_counts_as_the_end() {
    let (port, seen) = stub(ANTHROPIC);
    let a = app(&claude(port));
    feed(&a, "o<esc>Sfoo()<left><A-\\>");
    settle(&a);
    assert_eq!(seen.lock().unwrap().len(), 1, "sent");
    assert!(ghost(&a).is_some());
}

#[test]
fn timer_errors_stay_out_of_the_message_line() {
    // nothing listens on this port
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let a = app(&claude(port));
    a.rt.exec("orbit.ai.ghost = true", "=t").unwrap();
    feed(&a, "Ay");
    a.tick(Instant::now() + Duration::from_secs(1));
    settle(&a);
    let m =
        a.rt.editor
            .borrow()
            .last_message()
            .map(|m| m.text.clone())
            .unwrap_or_default();
    assert!(!m.contains("curl"), "{m}");
    let ed = a.rt.editor.borrow();
    let log = ed
        .buffers
        .values()
        .find(|b| b.title.as_deref() == Some("*ai-log*"))
        .unwrap();
    assert!(log.text.to_string().contains("ghost failed"));
}
