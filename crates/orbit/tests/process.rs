//! M4a: process buffers through the real keymap, with real programs in a
//! PTY (Unix).
#![cfg(unix)]
use std::time::Duration;

use orbit::app::{default_runtime_dir, App, AppOptions};
use orbit_core::Key;

fn app() -> App {
    App::new(AppOptions {
        clean: true,
        config_dir: None,
        runtime_dir: default_runtime_dir(),
        palette: None,
    })
    .unwrap()
}

fn feed(app: &App, keys: &str) {
    for k in Key::parse_seq(keys).unwrap() {
        app.handle_key(k);
    }
}

fn text(app: &App) -> String {
    app.rt.editor.borrow().text().to_string()
}

fn wait_text(app: &App, want: &str) {
    let ok = app.wait_until(Duration::from_secs(10), |a| text(a).contains(want));
    assert!(ok, "waited for {want:?}, buffer is {:?}", text(app));
}

fn open(app: &App, cmd: &str) {
    app.rt
        .dispatch("process.open", &vec![cmd.to_string()], None)
        .unwrap();
}

#[test]
fn enter_sends_the_input_line_without_echo() {
    let a = app();
    open(&a, "cat");
    assert_eq!(a.rt.editor.borrow().buffer().name(), "*cat*");
    assert_eq!(a.rt.editor.borrow().mode, orbit_core::Mode::Insert);
    feed(&a, "hello<ret>");
    wait_text(&a, "hello\nhello\n");
    std::thread::sleep(Duration::from_millis(100));
    a.poll();
    assert_eq!(text(&a), "hello\nhello\n", "the terminal's echo is dropped");
    feed(&a, "again<ret>");
    wait_text(&a, "again\nagain\n");
    assert!(!a.rt.editor.borrow().buffer().unsaved());
}

#[test]
fn output_goes_before_what_you_are_typing() {
    let a = app();
    open(
        &a,
        "sh -c 'read x; echo got $x; sleep 0.3; echo later; cat'",
    );
    feed(&a, "one<ret>");
    wait_text(&a, "got one\n");
    feed(&a, "par");
    wait_text(&a, "later\npar");
    feed(&a, "tial<ret>");
    wait_text(&a, "later\npartial\npartial\n");
}

#[test]
fn history_and_colour_stripping() {
    let a = app();
    open(&a, "sh -c 'printf \"\\033[31mred\\033[0m\\r\\n\"; cat'");
    wait_text(&a, "red\n");
    feed(&a, "first<ret>");
    wait_text(&a, "first\nfirst\n");
    feed(&a, "<A-p>");
    assert!(text(&a).ends_with("first\nfirst\nfirst"), "{:?}", text(&a));
    feed(&a, "<A-n>");
    assert!(text(&a).ends_with("first\nfirst\n"), "{:?}", text(&a));
    assert!(!text(&a).contains('\x1b'));
}

#[test]
fn ctrl_c_interrupts_and_exit_is_shown() {
    let a = app();
    open(&a, "cat");
    feed(&a, "<C-c>");
    wait_text(&a, "[exited");
    assert!(!a.rt.editor.borrow().buffer().live);
}

#[test]
fn ctrl_d_ends_input() {
    let a = app();
    open(&a, "cat");
    feed(&a, "<C-d>");
    wait_text(&a, "[exited 0]");
}

#[test]
fn closing_the_buffer_kills_the_program() {
    let a = app();
    open(&a, "cat");
    let buf = a.rt.editor.borrow().buffer().id;
    feed(&a, "<esc>:bc<ret>");
    assert!(!a.rt.editor.borrow().buffers.contains_key(&buf));
    a.poll();
    assert!(a.procs.borrow().list().is_empty());
}

#[test]
fn quit_asks_once_while_a_program_runs() {
    let a = app();
    open(&a, "cat");
    feed(&a, "<esc><C-w>o:q<ret>");
    assert!(!a.rt.editor.borrow().should_quit, "first :q only warns");
    feed(&a, ":q<ret>");
    assert!(a.rt.editor.borrow().should_quit);
}

#[test]
fn lua_api_opens_sends_and_lists() {
    let a = app();
    a.rt.exec(
        "local b = orbit.process.open('cat', { focus = false })\n\
             orbit.process.send(b, 'from lua')\n\
             _G.listed = orbit.process.list()[1].command",
        "=test",
    )
    .unwrap();
    let ok = a.wait_until(Duration::from_secs(10), |a| {
        let ed = a.rt.editor.borrow();
        ed.buffers
            .values()
            .any(|b| b.text == "from lua\nfrom lua\n")
    });
    assert!(ok);
    let listed: String = a.rt.lua.globals().get("listed").unwrap();
    assert_eq!(listed, "cat");
    assert_ne!(
        a.rt.editor.borrow().buffer().kind.as_deref(),
        Some("process"),
        "focus = false keeps the focus"
    );
}

/// Real REPLs, when installed: `cargo test --test process -- --ignored`.
#[test]
#[ignore]
fn real_repls_smoke() {
    let a = app();
    open(&a, "python3");
    wait_text(&a, ">>> ");
    feed(&a, "6*7<ret>");
    wait_text(&a, "42\n>>> ");
    a.rt.exec(
        "orbit.process.send(orbit.buffer.current().id, 'def f():\\n    return 5\\n')",
        "=t",
    )
    .unwrap();
    feed(&a, "f()<ret>");
    wait_text(&a, "5\n>>> ");
    std::thread::sleep(Duration::from_millis(300));
    a.poll();
    println!("python3 transcript: {:?}", text(&a));
    let b = app();
    open(&b, "sh -i");
    std::thread::sleep(Duration::from_millis(800));
    b.poll();
    feed(&b, "echo hi-$((1+2))<ret>");
    wait_text(&b, "hi-3");
    std::thread::sleep(Duration::from_millis(300));
    b.poll();
    println!("shell transcript: {:?}", text(&b));
}

#[test]
fn a_carriage_return_redraws_the_line() {
    let a = app();
    open(
        &a,
        "printf '10%%\\r'; sleep 0.2; printf '55%%\\r'; sleep 0.2; printf 'done\\n'",
    );
    wait_text(&a, "[exited 0]");
    assert_eq!(text(&a), "done\n[exited 0]\n");
}

fn source(app: &App, name: &str, text: &str) {
    let mut ed = app.rt.editor.borrow_mut();
    let b = ed.new_buffer(
        orbit_core::Rope::from_str(text),
        Some(std::path::PathBuf::from(name)),
    );
    ed.show_buffer(b);
    ed.set_selection(orbit_core::Selection::point(0));
}

fn process_text(app: &App) -> Option<String> {
    let ed = app.rt.editor.borrow();
    let b = ed
        .buffers
        .values()
        .find(|b| b.kind.as_deref() == Some("process"))?;
    Some(b.text.to_string())
}

#[test]
fn space_e_sends_the_line_to_the_languages_repl() {
    let a = app();
    a.rt.exec("orbit.repl.txt = 'cat'", "=test").unwrap();
    source(&a, "notes.txt", "first line\nsecond\n");
    feed(&a, "<space>e");
    assert_eq!(
        a.rt.editor.borrow().buffer().name(),
        "notes.txt",
        "focus stays in the file"
    );
    let ok = a.wait_until(Duration::from_secs(10), |a| {
        process_text(a).as_deref() == Some("first line\nfirst line\n")
    });
    assert!(ok, "{:?}", process_text(&a));
    feed(&a, "j<space>e");
    let ok = a.wait_until(Duration::from_secs(10), |a| {
        process_text(a).is_some_and(|t| t.ends_with("second\nsecond\n"))
    });
    assert!(ok, "the same REPL is reused: {:?}", process_text(&a));
    assert_eq!(a.procs.borrow().list().len(), 1);
}

#[test]
fn space_e_runs_lua_inside_orbit() {
    let a = app();
    source(&a, "x.lua", "from_repl = 6 * 7\n");
    feed(&a, "<space>e");
    let v: i64 = a.rt.lua.globals().get("from_repl").unwrap();
    assert_eq!(v, 42);
    assert!(a.procs.borrow().list().is_empty());
}

#[test]
fn repl_attach_points_a_file_at_a_process_buffer() {
    let a = app();
    source(&a, "q.sql", "select 1;\n");
    feed(&a, "<space>e");
    let msg = a.rt.editor.borrow().last_message().unwrap().text.clone();
    assert!(msg.contains("orbit.repl.sql"), "{msg}");
    a.rt.exec("orbit.process.open('cat', { focus = false })", "=t")
        .unwrap();
    feed(&a, ":repl-attach<ret><space>e");
    let ok = a.wait_until(Duration::from_secs(10), |a| {
        process_text(a).as_deref() == Some("select 1;\nselect 1;\n")
    });
    assert!(ok, "{:?}", process_text(&a));
}

#[test]
fn a_long_line_to_a_busy_program_never_blocks_the_editor() {
    let a = app();
    open(&a, "sleep 5");
    let long = "x".repeat(200_000);
    let t = std::time::Instant::now();
    a.rt.exec(
        &format!("orbit.process.send(orbit.buffer.current().id, '{long}')"),
        "=t",
    )
    .unwrap();
    assert!(
        t.elapsed() < Duration::from_secs(2),
        "send returned at once"
    );
    feed(&a, "<C-c>");
    wait_text(&a, "[exited");
}

#[test]
fn exit_is_seen_while_a_background_job_holds_the_terminal() {
    let a = app();
    open(&a, "sleep 30 & echo started");
    wait_text(&a, "[exited 0]");
    assert!(!a.rt.editor.borrow().buffer().live);
    feed(&a, "<esc>:bc<ret>");
    a.poll();
}

#[test]
fn closing_a_shell_stops_its_background_jobs() {
    let a = app();
    let marker = std::env::temp_dir().join(format!("orbit-bg-{}", std::process::id()));
    let _ = std::fs::remove_file(&marker);
    // bash, which passes a hangup on to its jobs (as a closing terminal
    // relies on); dash, Ubuntu's sh, doesn't, here or in a terminal
    open(&a, "bash -i");
    std::thread::sleep(Duration::from_millis(300));
    a.poll();
    let job = format!("(sleep 1; touch {}) &", marker.display());
    feed(&a, &format!("{job}<ret>"));
    std::thread::sleep(Duration::from_millis(300));
    a.poll();
    feed(&a, "<esc>:bc<ret>");
    a.poll();
    std::thread::sleep(Duration::from_millis(1500));
    assert!(
        !marker.exists(),
        "the background job was stopped with the shell"
    );
}

#[test]
fn an_exited_buffer_is_plain_text_again() {
    let a = app();
    open(&a, "true");
    wait_text(&a, "[exited 0]");
    feed(&a, "<ret>x");
    assert!(text(&a).ends_with("\nx"), "{:?}", text(&a));
}

#[test]
fn programs_open_below_by_default_or_to_the_right() {
    let rects = |a: &App| {
        let ed = a.rt.editor.borrow();
        let r = orbit_core::Rect {
            x: 0,
            y: 0,
            w: 80,
            h: 24,
        };
        ed.layout
            .compute(r)
            .into_iter()
            .map(|p| p.rect)
            .collect::<Vec<_>>()
    };
    let a = app();
    open(&a, "cat");
    let r = rects(&a);
    assert_eq!(r.len(), 2);
    assert!(r[0].x == r[1].x && r[0].y != r[1].y, "stacked: {r:?}");
    let b = app();
    b.rt.exec("orbit.option.set('output_split', 'right')", "t")
        .unwrap();
    open(&b, "cat");
    let r = rects(&b);
    assert!(r[0].y == r[1].y && r[0].x != r[1].x, "side by side: {r:?}");
    assert!(b
        .rt
        .exec("orbit.option.set('output_split', 'up')", "t")
        .is_err());
}
