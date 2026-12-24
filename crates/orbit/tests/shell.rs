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
    feed(&app, "<A-!>");
    wait(&app);
    assert_eq!(text(&app), "printf 'a\\nb\\nc\\n'\na\nb\nc\nnext");
    feed(&app, "gg<A-!>");
    wait(&app);
    assert_eq!(
        text(&app),
        "printf 'a\\nb\\nc\\n'\na\nb\nc\nnext",
        "re-run replaces, never duplicates"
    );
    feed(&app, "u");
    assert_eq!(
        text(&app),
        "printf 'a\\nb\\nc\\n'\na\nb\nc\nnext",
        "a re-run (delete old + new output) is one undo step"
    );
    feed(&app, "u");
    assert_eq!(
        text(&app),
        "printf 'a\\nb\\nc\\n'\nnext",
        "the first run is one undo step"
    );
}

#[test]
fn bang_on_last_line_and_exit_status() {
    let app = app("echo hi; exit 4");
    feed(&app, "<A-!>");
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
    feed(&app, "!printf X<ret>");
    wait(&app);
    assert_eq!(text(&app), "Xa\nXb");
}

#[test]
fn cd_sets_the_buffer_folder() {
    let dir = std::env::temp_dir().join(format!("orbit-cd-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let canon = dir.canonicalize().unwrap();
    let app = app(&format!("cd {}\nls", dir.display()));
    feed(&app, "<A-!>");
    assert!(message(&app).starts_with("cwd:"), "{}", message(&app));
    feed(&app, "j<A-!>");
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
    feed(&app, "<A-!>");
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
    feed(&app, "<A-!>");
    wait(&app);
    assert_eq!(text(&app), "echo 1\n1\necho 2\n2\necho 3\n3\n");
}

fn open_file(app: &App, name: &str, body: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("orbit-run-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join(name);
    std::fs::write(&f, body).unwrap();
    app.open_files(std::slice::from_ref(&f));
    f
}

fn buffer_named(app: &App, name: &str) -> Option<String> {
    let ed = app.rt.editor.borrow();
    ed.buffers
        .values()
        .find(|b| b.name() == name)
        .map(|b| b.text.to_string())
}

#[test]
fn runner_uses_shebang_runs_unsaved_text_and_cleans_up() {
    let app = app("");
    let f = open_file(&app, "s.sh", "#!/bin/sh\necho from-disk\n");
    // edit without saving: the runner runs the buffer, not the file
    feed(&app, "jxcecho unsaved; echo $0 | grep -c orbit-run<esc>");
    feed(&app, "<space>r");
    wait(&app);
    assert_eq!(buffer_named(&app, "*run*").as_deref(), Some("unsaved\n1\n"));
    let leftovers: Vec<_> = std::fs::read_dir(f.parent().unwrap())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(".orbit-run"))
        .collect();
    assert!(leftovers.is_empty(), "temp file removed");
    assert!(
        !app.rt
            .editor
            .borrow()
            .buffers
            .values()
            .find(|b| b.name() == "*run*")
            .unwrap()
            .modified,
        "output buffer never nags on :q"
    );
    // a second run replaces the output
    feed(&app, "<space>r");
    wait(&app);
    assert_eq!(buffer_named(&app, "*run*").as_deref(), Some("unsaved\n1\n"));
    let _ = std::fs::remove_dir_all(f.parent().unwrap());
}

#[test]
fn runner_runs_each_selection_and_lua_in_process() {
    let sh = app("");
    let f = open_file(&sh, "t.sh", "echo one\necho two\n");
    feed(&sh, "%<A-s>");
    feed(&sh, "<space>r");
    wait(&sh);
    let out = buffer_named(&sh, "*run*").unwrap();
    assert_eq!(
        out, "── 1/2 ──\none\n── 2/2 ──\ntwo\n",
        "one run per selection, each under its header"
    );
    let _ = std::fs::remove_dir_all(f.parent().unwrap());

    let lua = app("");
    let f = open_file(&lua, "x.lua", "return 6 * 7\n");
    feed(&lua, "<space>r");
    assert_eq!(message(&lua), "=> 42");
    let _ = std::fs::remove_dir_all(f.parent().unwrap());
}

fn set(app: &App, lua: &str) {
    app.rt.exec(lua, "t").unwrap();
}

#[test]
fn output_placement_option() {
    let app = app("echo hi");
    set(&app, "orbit.option.set('shell_output', 'replace')");
    feed(&app, "<A-!>");
    wait(&app);
    assert_eq!(text(&app), "hi", "replace: the command becomes its output");

    let app = self::app("echo bg");
    set(
        &app,
        "orbit.option.set('shell_output', 'buffer-background')",
    );
    feed(&app, "<A-!>");
    wait(&app);
    assert_eq!(text(&app), "echo bg", "focus stays on the source");
    let ed = app.rt.editor.borrow();
    assert!(
        ed.buffers.values().any(|b| b.text == "bg\n"),
        "output went to a new buffer"
    );
    drop(ed);
    assert!(app
        .rt
        .exec("orbit.option.set('shell_output', 'nowhere')", "t")
        .is_err());
}

#[test]
fn stream_off_inserts_once_at_the_end() {
    let app = app("printf 'a\\nb\\n'\nz");
    set(&app, "orbit.option.set('shell_stream', false)");
    let before = app.rt.editor.borrow().buffer().history.revision_count();
    feed(&app, "<A-!>");
    wait(&app);
    assert_eq!(text(&app), "printf 'a\\nb\\n'\na\nb\nz");
    let after = app.rt.editor.borrow().buffer().history.revision_count();
    assert_eq!(after, before + 1, "one edit, made at the end");
}

#[test]
fn pipe_uses_stdout_only() {
    let app = app("abc");
    feed(&app, "%|echo warning >&2; tr a-z A-Z<ret>");
    wait(&app);
    assert_eq!(text(&app), "ABC", "stderr never lands in the buffer");
    assert!(
        message(&app).contains("stderr: warning"),
        "{}",
        message(&app)
    );
}

#[test]
fn output_arrives_even_when_the_buffer_is_hidden() {
    let app = app("sleep 0.2; echo later");
    feed(&app, "<A-!>");
    feed(&app, ":e /dev/null<ret>");
    wait(&app);
    let ed = app.rt.editor.borrow();
    assert!(
        ed.buffers
            .values()
            .any(|b| b.text == "sleep 0.2; echo later\nlater\n"),
        "output applied without a window"
    );
}

#[test]
fn rerun_after_editing_the_line_start_still_replaces() {
    let app = app("echo x");
    feed(&app, "<A-!>");
    wait(&app);
    feed(&app, "ggIcommand <esc>");
    assert_eq!(text(&app), "command echo x\nx\n");
    feed(&app, "<A-!>");
    wait(&app);
    assert_eq!(
        text(&app),
        "command echo x\nx\n",
        "same line, old output replaced"
    );
}

#[test]
fn a_flood_is_capped_and_the_editor_stays_usable() {
    let app = app("yes");
    feed(&app, "<A-!>");
    // 8 MiB through a debug build: slow CI runners need longer
    assert!(
        app.wait_jobs(Duration::from_secs(30)),
        "jobs did not finish"
    );
    let t = text(&app);
    assert!(t.len() < 9 << 20, "capped near 8 MiB, got {}", t.len());
    assert!(t.ends_with("[output stopped at 8 MiB]\n"));
    feed(&app, "ggiZ<esc>");
    assert!(text(&app).starts_with("Zyes"));
}

#[test]
fn job_finished_reaches_lua() {
    let app = app("exit 3");
    set(
        &app,
        "orbit.on('job.finished', function(e) last_job = e.command .. '=' .. e.code end)",
    );
    feed(&app, "<A-!>");
    wait(&app);
    let got: String = app.rt.lua.globals().get("last_job").unwrap();
    assert_eq!(got, "exit 3=3");
}

#[test]
fn rerun_after_deleting_the_command_and_output_starts_fresh() {
    let app = app("echo a\nnext");
    feed(&app, "<A-!>");
    wait(&app);
    assert_eq!(text(&app), "echo a\na\nnext");
    feed(&app, "ggxdxdOecho b<esc>");
    assert_eq!(text(&app), "echo b\nnext");
    feed(&app, "<A-!>");
    wait(&app);
    assert_eq!(text(&app), "echo b\nb\nnext", "output below, never above");
}

#[test]
fn output_waits_out_insert_mode() {
    let app = app("sleep 0.3; echo b\nz");
    feed(&app, "<A-!>");
    feed(&app, "jA X");
    std::thread::sleep(std::time::Duration::from_millis(600));
    app.poll_jobs();
    assert_eq!(
        text(&app),
        "sleep 0.3; echo b\nz X",
        "nothing lands mid-typing"
    );
    feed(&app, "<esc>");
    wait(&app);
    assert_eq!(text(&app), "sleep 0.3; echo b\nb\nz X");
    feed(&app, "u");
    assert_eq!(
        text(&app),
        "sleep 0.3; echo b\nz X",
        "undo takes the output, not the typing"
    );
}

#[test]
fn several_selections_are_one_undo_step() {
    let app = app("echo a\necho b\nz");
    // a cursor on each command line; outputs stream in interleaved
    feed(&app, "C<A-!>");
    wait(&app);
    assert_eq!(text(&app), "echo a\na\necho b\nb\nz");
    feed(&app, "u");
    assert_eq!(
        text(&app),
        "echo a\necho b\nz",
        "one u undoes the whole run"
    );
}

#[test]
fn undoing_hidden_output_keeps_the_cursor() {
    let app = app("sleep 0.2; echo later\nkeep");
    feed(&app, "<A-!>");
    feed(&app, ":e /dev/null<ret>");
    wait(&app);
    {
        let mut ed = app.rt.editor.borrow_mut();
        let id = *ed
            .buffers
            .iter()
            .find(|(_, b)| b.text.to_string().starts_with("sleep"))
            .unwrap()
            .0;
        ed.show_buffer(id);
    }
    feed(&app, "jw");
    let before = app.rt.editor.borrow().selection().primary().head;
    feed(&app, "u");
    let ed = app.rt.editor.borrow();
    assert_eq!(ed.buffer().text.to_string(), "sleep 0.2; echo later\nkeep");
    let after = ed.selection().primary().head;
    assert!(
        after > 0 && after <= before,
        "cursor stayed near {before}, got {after}"
    );
}

#[cfg(unix)]
#[test]
fn runner_compiles_and_runs_c_then_removes_the_binary() {
    if orbit::lsp::which("cc").is_none() {
        return; // no compiler on this machine
    }
    let app = app("");
    let f = open_file(
        &app,
        "hello.c",
        "#include <stdio.h>\nint main(void) { puts(\"hi from c\"); return 0; }\n",
    );
    feed(&app, "<space>r");
    wait(&app);
    assert_eq!(buffer_named(&app, "*run*").as_deref(), Some("hi from c\n"));
    let leftovers: Vec<_> = std::fs::read_dir(f.parent().unwrap())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(".orbit-run"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    let _ = std::fs::remove_dir_all(f.parent().unwrap());
}

#[test]
fn two_selections_on_one_line_both_run() {
    let app = app("echo A ; echo B");
    feed(&app, "xsecho [AB]<ret><A-!>");
    wait(&app);
    let t = text(&app);
    assert!(t.contains("\nA\n") || t.contains("\nA"), "{t:?}");
    assert!(t.contains('B') && t.matches('B').count() >= 2, "{t:?}");
}

#[test]
fn a_cd_line_reads_quotes_escapes_and_variables() {
    let d = std::env::temp_dir().join(format!("orbit-cdq-{}", std::process::id()));
    std::fs::create_dir_all(d.join("my dir")).unwrap();
    let app = app("");
    for line in [
        format!("cd \"{}/my dir\"", d.display()),
        format!("cd {}/my\\ dir", d.display()),
        "cd $ORBIT_CD_TEST/my\\ dir".to_string(),
    ] {
        std::env::set_var("ORBIT_CD_TEST", &d);
        let app2 = self::app(&line);
        feed(&app2, "<A-!>");
        let ed = app2.rt.editor.borrow();
        assert!(
            ed.buffer()
                .cwd
                .as_ref()
                .is_some_and(|c| c.ends_with("my dir")),
            "{line}: {:?}",
            ed.last_message().map(|m| m.text.clone())
        );
    }
    drop(app);
    let _ = std::fs::remove_dir_all(&d);
}
