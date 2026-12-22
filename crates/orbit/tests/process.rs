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
    println!("python3 transcript: {:?}", text(&a));
    let b = app();
    open(&b, "");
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
