//! M4c: runbooks, through the real keymap.
#![cfg(unix)]
use std::time::Duration;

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
    {
        let mut ed = a.rt.editor.borrow_mut();
        let b = ed.new_buffer(
            orbit_core::Rope::from_str(md),
            Some(std::env::temp_dir().join("orbit-runbook-test.md")),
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
    wait_text(&a, "```output\nhello\n```\n");
    assert_eq!(
        text(&a),
        "# Notes\n\n```sh\necho hello\n```\n```output\nhello\n```\n\nafter\n"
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
    wait_text(&a, "```output\ntwo\n```");
    assert_eq!(text(&a).matches("```output").count(), 1);
    assert!(!text(&a).contains("one\n"));
}

#[test]
fn long_output_is_folded() {
    let a = app("```sh\nseq 1 30\n```\n");
    feed(&a, "j<space>r");
    wait_text(&a, "30\n```");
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
        "```lua\nprint('hi')\nreturn 6 * 7\n```\n```output\nhi\n=> 42\n```\n"
    );
}

#[test]
fn session_blocks_share_one_shell() {
    let a = app("```sh session\nX=41\ncd /\n```\n\n```sh session\necho $((X+1)) $(pwd)\n```\n");
    feed(&a, "j<space>r");
    feed(&a, "jjjjjj<space>r");
    wait_text(&a, "```output\n42 /\n```");
    let t = text(&a);
    assert!(
        t.starts_with("```sh session\nX=41\ncd /\n```\n```output\n```\n"),
        "{t:?}"
    );
}

#[test]
fn runbook_all_runs_every_block() {
    let a = app("```sh\necho a\n```\n```sh\necho b\n```\n");
    feed(&a, ":runbook-all<ret>");
    wait_text(&a, "```output\na\n```");
    wait_text(&a, "```output\nb\n```");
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
    wait_text(&a, "```output\n42\n```");
}
