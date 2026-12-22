//! M2 prototype: the shell merge, end to end through the keymap.
#![cfg(unix)]
use std::time::Duration;

use orbit::app::{default_runtime_dir, App, AppOptions};
use orbit_core::Key;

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
    feed(&app, "gg");
    app
}

fn feed(app: &App, keys: &str) {
    for k in Key::parse_seq(keys).unwrap() {
        app.handle_key(k);
    }
}

fn wait(app: &App) {
    assert!(
        app.wait_jobs(Duration::from_secs(10)),
        "jobs did not finish"
    );
}

fn text(app: &App) -> String {
    app.rt.editor.borrow().text().to_string()
}

fn message(app: &App) -> String {
    app.rt
        .editor
        .borrow()
        .messages
        .last()
        .map(|m| m.text.clone())
        .unwrap_or_default()
}

#[test]
fn bang_streams_output_below_and_reruns_replace_it() {
    let app = app("printf 'a\\nb\\nc\\n'\nnext");
    feed(&app, "!");
    wait(&app);
    assert_eq!(text(&app), "printf 'a\\nb\\nc\\n'\na\nb\nc\nnext");
    feed(&app, "gg!");
    wait(&app);
    assert_eq!(
        text(&app),
        "printf 'a\\nb\\nc\\n'\na\nb\nc\nnext",
        "re-run replaces, never duplicates"
    );
    feed(&app, "u");
    assert_eq!(
        text(&app),
        "printf 'a\\nb\\nc\\n'\nnext",
        "the streamed output is one undo step"
    );
}

#[test]
fn bang_on_last_line_and_exit_status() {
    let app = app("echo hi; exit 4");
    feed(&app, "!");
    wait(&app);
    assert_eq!(text(&app), "echo hi; exit 4\nhi\n");
    assert!(message(&app).contains("exited 4"), "{}", message(&app));
}

#[test]
fn pipe_replaces_every_selection_and_failures_change_nothing() {
    let app = app("one two");
    feed(&app, "%s\\w+<ret>");
    feed(&app, "|tr a-z A-Z<ret>");
    wait(&app);
    assert_eq!(text(&app), "ONE TWO");
    feed(&app, "u");
    assert_eq!(text(&app), "one two", "all selections in one undo step");
    feed(&app, "%s\\w+<ret>|false<ret>");
    wait(&app);
    assert_eq!(text(&app), "one two");
    assert!(
        message(&app).contains("left unchanged"),
        "{}",
        message(&app)
    );
}

#[test]
fn alt_bang_inserts_output_at_each_cursor() {
    let app = app("a\nb");
    feed(&app, "C");
    feed(&app, "<A-!>printf X<ret>");
    wait(&app);
    assert_eq!(text(&app), "Xa\nXb");
}

#[test]
fn cd_sets_the_buffer_folder() {
    let dir = std::env::temp_dir().join(format!("orbit-cd-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let canon = dir.canonicalize().unwrap();
    let app = app(&format!("cd {}\nls", dir.display()));
    feed(&app, "!");
    assert!(message(&app).starts_with("cwd:"), "{}", message(&app));
    feed(&app, "j!");
    wait(&app);
    assert!(text(&app).ends_with("ls\nsub\n"), "{}", text(&app));
    feed(&app, ":cd sub<ret>:cd<ret>");
    assert_eq!(message(&app), canon.join("sub").display().to_string());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn space_bang_outputs_to_a_new_buffer() {
    let app = app("echo elsewhere");
    feed(&app, "<space>!");
    wait(&app);
    assert_eq!(text(&app), "elsewhere\n", "focus is on the new buffer");
    assert_eq!(app.rt.editor.borrow().buffers.len(), 2);
}

#[test]
fn ctrl_c_cancels_and_jobs_lists() {
    let app = app("sleep 30");
    feed(&app, "!");
    feed(&app, ":jobs<ret>");
    assert!(message(&app).contains("sleep 30"), "{}", message(&app));
    feed(&app, "<C-c>");
    wait(&app);
    assert!(
        message(&app).contains("`sleep 30` exited -1"),
        "{}",
        message(&app)
    );
}

#[test]
fn parallel_runs_one_process_per_selection() {
    let app = app("echo 1\necho 2\necho 3");
    feed(&app, "%<A-s>");
    feed(&app, "!");
    wait(&app);
    assert_eq!(text(&app), "echo 1\n1\necho 2\n2\necho 3\n3\n");
}
