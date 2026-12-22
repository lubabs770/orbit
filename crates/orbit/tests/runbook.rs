//! M4c: runbooks, through the real keymap.
#![cfg(unix)]
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::time::Duration;

static N: AtomicUsize = AtomicUsize::new(0);

use orbit::app::{default_runtime_dir, App, AppOptions};
use orbit_core::Key;

fn app(md: &str) -> App {
    let a = App::new(AppOptions {
        clean: true,
        config_dir: None,
        runtime_dir: default_runtime_dir(),
        palette: None,
    })
    .unwrap();
    let dir = std::env::temp_dir().join(format!(
        "orbit-rb-{}-{}",
        std::process::id(),
        N.fetch_add(1, SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    {
        let mut ed = a.rt.editor.borrow_mut();
        let b = ed.new_buffer(
            orbit_core::Rope::from_str(md),
            Some(dir.join("orbit-runbook-test.md")),
        );
        ed.show_buffer(b);
        ed.set_selection(orbit_core::Selection::point(0));
    }
    a
}

fn feed(app: &App, keys: &str) {
    for k in Key::parse_seq(keys).unwrap() {
        app.handle_key(k);
    }
}

fn text(app: &App) -> String {
    let ed = app.rt.editor.borrow();
    ed.buffers
        .values()
        .find(|b| {
            b.path
                .as_ref()
                .is_some_and(|p| p.ends_with("orbit-runbook-test.md"))
        })
        .unwrap()
        .text
        .to_string()
}

fn wait_text(app: &App, want: &str) {
    let ok = app.wait_until(Duration::from_secs(10), |a| text(a).contains(want));
    assert!(ok, "waited for {want:?}, buffer is {:?}", text(app));
}

#[test]
fn a_block_runs_and_its_output_goes_below() {
    let a = app("# Notes\n\n```sh\necho hello\n```\n\nafter\n");
    feed(&a, "jjj<space>r");
    wait_text(&a, "~~~output\nhello\n~~~\n");
    assert_eq!(
        text(&a),
        "# Notes\n\n```sh\necho hello\n```\n~~~output\nhello\n~~~\n\nafter\n"
    );
}

#[test]
fn a_rerun_replaces_the_output() {
    let a = app("```sh\necho one\n```\n");
    feed(&a, "j<space>r");
    wait_text(&a, "one\n```\n");
    a.wait_until(Duration::from_secs(5), |a| a.shell.borrow().jobs.is_idle());
    // edit the command and run again: from inside the output block too
    feed(&a, "glbctwo<esc>");
    assert!(text(&a).contains("echo two"), "{:?}", text(&a));
    feed(&a, "jj<space>r");
    wait_text(&a, "~~~output\ntwo\n~~~");
    assert_eq!(text(&a).matches("~~~output").count(), 1);
    assert!(!text(&a).contains("one\n"));
}

#[test]
fn long_output_is_folded() {
    let a = app("```sh\nseq 1 30\n```\n");
    feed(&a, "j<space>r");
    wait_text(&a, "30\n~~~");
    a.wait_until(Duration::from_secs(5), |a| a.shell.borrow().jobs.is_idle());
    a.poll();
    let ed = a.rt.editor.borrow();
    assert_eq!(ed.buffer().fold_lines(), vec![(3, 34, true)]);
}

#[test]
fn lua_blocks_run_inside_orbit() {
    let a = app("```lua\nprint('hi')\nreturn 6 * 7\n```\n");
    feed(&a, "<space>r");
    assert_eq!(
        text(&a),
        "```lua\nprint('hi')\nreturn 6 * 7\n```\n~~~output\nhi\n=> 42\n~~~\n"
    );
}

#[test]
fn session_blocks_share_one_shell() {
    let a = app("```sh session\nX=41\ncd /\n```\n\n```sh session\necho $((X+1)) $(pwd)\n```\n");
    feed(&a, "j<space>r");
    feed(&a, "jjjjjj<space>r");
    wait_text(&a, "~~~output\n42 /\n~~~");
    let t = text(&a);
    assert!(
        t.starts_with("```sh session\nX=41\ncd /\n```\n~~~output\n~~~\n"),
        "{t:?}"
    );
}

#[test]
fn runbook_all_runs_every_block() {
    let a = app("```sh\necho a\n```\n```sh\necho b\n```\n");
    feed(&a, ":runbook-all<ret>");
    wait_text(&a, "~~~output\na\n~~~");
    wait_text(&a, "~~~output\nb\n~~~");
}

#[test]
fn python_sessions_keep_their_variables() {
    if std::process::Command::new("python3")
        .arg("-V")
        .output()
        .is_err()
    {
        return;
    }
    let a = app("```py session\nx = 6\n```\n```py session\nprint(x * 7)\n```\n");
    feed(&a, "j<space>r");
    feed(&a, "jjjjj<space>r");
    wait_text(&a, "~~~output\n42\n~~~");
}

#[test]
fn a_rerun_while_running_leaves_nothing_behind() {
    let a = app("```sh\necho a; sleep 1; echo b\n```\n");
    feed(&a, "j<space>r");
    wait_text(&a, "a\n");
    feed(&a, "<space>r");
    a.wait_until(Duration::from_secs(5), |a| a.shell.borrow().jobs.is_idle());
    a.poll();
    assert_eq!(
        text(&a),
        "```sh\necho a; sleep 1; echo b\n```\n~~~output\na\nb\n~~~\n"
    );
}

#[test]
fn an_error_in_a_session_block_keeps_the_session() {
    let a = app("```sh session\nif then\n```\n```sh session\nprintf second\n```\n");
    feed(&a, "j<space>r");
    wait_text(&a, "yntax error"); // bash: "syntax error", dash: "Syntax error"
    feed(&a, "/printf<ret><space>r");
    wait_text(&a, "~~~output\nsecond\n~~~");
}

#[test]
fn blocks_that_cannot_run_get_no_output_block() {
    let a = app("```json\n{}\n```\n```\nplain\n```\n```sh\necho ok\n```\n");
    feed(&a, "j<space>r");
    assert!(!text(&a).contains("output"), "{:?}", text(&a));
    feed(&a, ":runbook-all<ret>");
    wait_text(&a, "~~~output\nok\n~~~");
    assert_eq!(text(&a).matches("~~~output").count(), 1);
}

#[test]
fn runbook_all_runs_in_order() {
    let dir = std::env::temp_dir().join(format!("orbit-rb-order-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("made");
    let _ = std::fs::remove_file(&f);
    let md = format!(
        "```sh\nsleep 0.5; echo yes > '{0}'\n```\n```sh\ncat '{0}'\n```\n",
        f.display()
    );
    let a = app(&md);
    feed(&a, ":runbook-all<ret>");
    wait_text(&a, "~~~output\nyes\n~~~");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn output_with_fences_stays_inside_and_reruns_cleanly() {
    let a = app("```sh\nprintf 'x\\n```\\ny\\n'\n```\n");
    for _ in 0..2 {
        feed(&a, "gg<space>r");
        a.wait_until(Duration::from_secs(5), |a| {
            a.shell.borrow().jobs.is_idle() && text(a).contains("y\n~~~")
        });
    }
    assert_eq!(
        text(&a),
        "```sh\nprintf 'x\\n```\\ny\\n'\n```\n~~~output\nx\n```\ny\n~~~\n"
    );
}

#[test]
fn indented_blocks_run_and_keep_their_indent() {
    if std::process::Command::new("python3")
        .arg("-V")
        .output()
        .is_err()
    {
        return;
    }
    let a = app("1. step\n   ```python\n   print(1)\n   ```\n");
    feed(&a, "jj<space>r");
    wait_text(&a, "   ~~~output\n1\n   ~~~\n");
}

#[test]
fn session_output_waits_for_insert_mode_to_end() {
    let a = app("```sh session\nsleep 0.5; echo hi\n```\n");
    feed(&a, "j<space>r");
    feed(&a, "ggiTYPED");
    std::thread::sleep(Duration::from_millis(1500));
    a.poll();
    assert!(
        !text(&a).contains("hi\n~~~"),
        "held while typing: {:?}",
        text(&a)
    );
    feed(&a, "<esc>");
    wait_text(&a, "hi\n~~~");
    // two undo steps: the output, then your typing
    feed(&a, "u");
    assert!(
        !text(&a).contains("hi\n~~~") && text(&a).contains("TYPED"),
        "{:?}",
        text(&a)
    );
}
