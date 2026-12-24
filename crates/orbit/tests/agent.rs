//! M5c: agent buffers over ACP, against a fake agent (a perl script).
#![cfg(unix)]
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use orbit::app::{default_runtime_dir, App, AppOptions};
use orbit_core::Key;

fn temp() -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let d = std::env::temp_dir().join(format!(
        "orbit-agent-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

/// An app with the fake agent as the default, opened from a file in `dir`.
fn app(dir: &std::path::Path) -> App {
    let a = App::new(AppOptions {
        clean: true,
        config_dir: None,
        runtime_dir: default_runtime_dir(),
        palette: None,
    })
    .unwrap();
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_acp.pl");
    a.rt.exec(
        &format!(
            r#"orbit.agents.fake = {{ cmd = {{ "perl", "{}", "{}" }} }}; orbit.agents.default = "fake""#,
            script.display(),
            dir.join("log").display()
        ),
        "=t",
    )
    .unwrap();
    let file = dir.join("x.rs");
    std::fs::write(&file, "fn x() {}\n").unwrap();
    a.rt.dispatch("file.open", &vec![file.display().to_string()], None)
        .unwrap();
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

/// Polls until the focused buffer contains `want`.
fn wait_for(a: &App, want: &str) -> String {
    let ok = a.wait_until(Duration::from_secs(10), |a| text(a).contains(want));
    let t = text(a);
    assert!(ok, "never saw {want:?} in:\n{t}");
    t
}

fn say(a: &App, s: &str) {
    feed(a, s);
    feed(a, "<ret>");
}

#[test]
fn space_c_opens_a_conversation_and_replies_stream_in() {
    let d = temp();
    let a = app(&d);
    feed(&a, "<space>c");
    assert_eq!(a.rt.editor.borrow().mode, orbit_core::Mode::Insert);
    say(&a, "hello there");
    let t = wait_for(&a, "echo: hello there");
    assert!(t.starts_with(&format!("# fake · {}\n", d.display())), "{t}");
    assert!(
        t.contains("## you\nhello there\n\n## fake\necho: hello there"),
        "{t}"
    );
    assert!(t.ends_with("\n## you\n"), "a fresh input line: {t}");
    let ed = a.rt.editor.borrow();
    assert!(!ed.buffer().modified, "agent output is not unsaved work");
    drop(ed);
    // the agent got Orbit's MCP server and the folder
    let log = std::fs::read_to_string(d.join("log")).unwrap();
    assert!(
        log.contains(r#""mcpServers":[{"#) && log.contains(r#""args":["mcp"]"#),
        "{log}"
    );
    // <space>c again finds the same buffer
    feed(&a, "<esc><space>c");
    say(&a, "again");
    let t = wait_for(&a, "echo: again");
    assert_eq!(t.matches("# fake ·").count(), 1);
}

#[test]
fn the_agent_reads_unsaved_edits_and_writes_through_the_buffer() {
    let d = temp();
    let a = app(&d);
    let file = d.join("x.rs");
    feed(&a, "iUNSAVED <esc>");
    feed(&a, "<space>c");
    say(&a, &format!("read {}", file.display()));
    wait_for(&a, "read: UNSAVED fn x() {}");
    // a write over unsaved edits asks first; `r` declines
    say(&a, &format!("write {} fn y() {{}}", file.display()));
    let ok = a.wait_until(Duration::from_secs(10), |a| {
        a.rt.editor.borrow().prompt.is_some()
    });
    assert!(ok);
    let label = a.rt.editor.borrow().prompt.as_ref().unwrap().label.clone();
    assert!(label.contains("unsaved edits"), "{label}");
    feed(&a, "r<ret>");
    wait_for(&a, "write failed: the user declined");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "fn x() {}\n");
    // save, then the write goes into the buffer and to disk
    feed(&a, "<esc>");
    a.rt.dispatch("buffer.next", &vec![], None).unwrap();
    a.rt.dispatch("file.save", &vec![], None).unwrap();
    a.rt.dispatch("agent.open", &vec![], None).unwrap();
    say(&a, &format!("write {} fn y() {{}}", file.display()));
    wait_for(&a, "\nwrote");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "fn y() {}\n");
    let ed = a.rt.editor.borrow();
    let b = ed
        .buffers
        .values()
        .find(|b| b.path.as_deref() == Some(file.as_path()))
        .unwrap();
    assert_eq!(b.text.to_string(), "fn y() {}\n");
    assert!(!b.modified);
}

#[test]
fn permission_is_asked_in_the_prompt_line() {
    let d = temp();
    let a = app(&d);
    feed(&a, "<space>c");
    say(&a, "perm");
    let ok = a.wait_until(Duration::from_secs(10), |a| {
        a.rt.editor.borrow().prompt.is_some()
    });
    assert!(ok);
    let label = a.rt.editor.borrow().prompt.as_ref().unwrap().label.clone();
    assert!(
        label.starts_with("fake wants to: run cargo test"),
        "{label}"
    );
    assert!(
        label.contains("(a)llow once, (A)lways, (r)eject") && !label.contains("(R)"),
        "{label}"
    );
    feed(&a, "A<ret>");
    wait_for(&a, "outcome: always");
}

#[test]
fn tool_calls_fold_their_output_and_the_plan_is_a_checklist() {
    let d = temp();
    let a = app(&d);
    feed(&a, "<space>c");
    say(&a, "tool");
    let t = wait_for(&a, "done");
    assert!(
        t.contains("> Read x.rs · completed\n```\nline1\nline2\nline3\n```\n"),
        "{t}"
    );
    assert!(t.contains("**Plan**\n- [x] look\n- [ ] fix\n"), "{t}");
    let ed = a.rt.editor.borrow();
    assert!(
        ed.buffer().folds.iter().any(|f| f.closed),
        "the output is folded"
    );
}

#[test]
fn ctrl_c_cancels_the_turn() {
    let d = temp();
    let a = app(&d);
    feed(&a, "<space>c");
    say(&a, "slow");
    wait_for(&a, "thinking");
    feed(&a, "<C-c>");
    wait_for(&a, "> [cancelled]");
    let log = std::fs::read_to_string(d.join("log")).unwrap();
    assert!(log.contains(r#""method":"session/cancel""#));
}

#[test]
fn a_missing_agent_says_how_to_install_it() {
    let d = temp();
    let a = app(&d);
    a.rt.exec(
        r#"orbit.agents.nope = { cmd = { "orbit-no-such-agent" }, install = "get it somewhere" }"#,
        "=t",
    )
    .unwrap();
    let e =
        a.rt.dispatch("agent.start", &vec!["nope".into()], None)
            .unwrap_err();
    assert!(e.contains("install: get it somewhere"), "{e}");
}

#[test]
fn closing_the_buffer_stops_the_agent_and_space_c_starts_fresh() {
    let d = temp();
    let a = app(&d);
    feed(&a, "<space>c");
    say(&a, "hi");
    wait_for(&a, "echo: hi");
    feed(&a, "<esc>");
    a.rt.dispatch("buffer.close", &vec!["!".into()], None)
        .unwrap_or(());
    a.poll();
    feed(&a, "<space>c");
    say(&a, "again");
    let t = wait_for(&a, "echo: again");
    assert!(!t.contains("echo: hi"), "a new conversation: {t}");
}

#[test]
fn enter_during_a_turn_waits_for_it() {
    let d = temp();
    let a = app(&d);
    feed(&a, "<space>c");
    say(&a, "slow");
    wait_for(&a, "thinking");
    say(&a, "next");
    // only one session/prompt went out so far
    std::thread::sleep(Duration::from_millis(200));
    a.poll();
    let log = std::fs::read_to_string(d.join("log")).unwrap();
    assert_eq!(
        log.matches(r#""method":"session/prompt""#).count(),
        1,
        "{log}"
    );
    feed(&a, "<C-c>");
    wait_for(&a, "echo: next");
}

#[test]
fn cancel_closes_the_question_it_withdrew() {
    let d = temp();
    let a = app(&d);
    feed(&a, "<space>c");
    say(&a, "perm");
    assert!(a.wait_until(Duration::from_secs(10), |a| a
        .rt
        .editor
        .borrow()
        .prompt
        .is_some()));
    a.rt.dispatch("agent.cancel", &vec![], None).unwrap();
    assert!(
        a.rt.editor.borrow().prompt.is_none(),
        "the question's prompt closed"
    );
    wait_for(&a, "outcome: cancelled");
}

#[test]
fn undo_in_the_agent_buffer_keeps_the_conversation() {
    let d = temp();
    let a = app(&d);
    feed(&a, "<space>c");
    say(&a, "one");
    wait_for(&a, "echo: one");
    feed(&a, "<esc>u");
    assert!(text(&a).contains("echo: one"));
}

#[test]
fn relative_paths_are_refused() {
    let d = temp();
    let a = app(&d);
    feed(&a, "<space>c");
    say(&a, "read rel.txt");
    wait_for(&a, "read: ERROR rel.txt: paths must be absolute");
}

#[test]
fn text_typed_after_esc_and_i_is_still_sent() {
    let d = temp();
    let a = app(&d);
    feed(&a, "<space>c<esc>i");
    say(&a, "hey");
    wait_for(&a, "echo: hey");
}
