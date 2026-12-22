//! M3b: git change markers, hunk jumps and resets, blame, against a real
//! repository in a temp folder.
#![cfg(unix)]
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use orbit::app::{default_runtime_dir, App, AppOptions};
use orbit_core::diagnostics::HunkKind;
use orbit_core::Key;

const T: Duration = Duration::from_secs(10);

fn sh(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

/// A repo with x.txt committed as "a b c d" (one per line), then changed on
/// disk: b → B, and "new" added at the end.
fn repo() -> (PathBuf, PathBuf) {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("orbit-git-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    sh(&dir, &["init", "-q"]);
    sh(&dir, &["config", "user.name", "Tess"]);
    sh(&dir, &["config", "user.email", "tess@example.invalid"]);
    let file = dir.join("x.txt");
    std::fs::write(&file, "a\nb\nc\nd\n").unwrap();
    sh(&dir, &["add", "x.txt"]);
    sh(&dir, &["commit", "-q", "-m", "first"]);
    std::fs::write(&file, "a\nB\nc\nd\nnew\n").unwrap();
    (dir, file)
}

fn app(file: &Path) -> App {
    let app = App::new(AppOptions {
        clean: true,
        config_dir: None,
        runtime_dir: default_runtime_dir(),
        palette: None,
    })
    .unwrap();
    app.open_files(&[file.to_path_buf()]);
    assert!(
        app.wait_until(T, |a| hunks(a).len() == 2),
        "hunks: {:?}",
        hunks(&app)
    );
    app
}

fn hunks(app: &App) -> Vec<(usize, usize, HunkKind)> {
    let ed = app.rt.editor.borrow();
    ed.buffer()
        .hunk_lines()
        .iter()
        .map(|(f, l, h)| (*f, *l, h.kind))
        .collect()
}

fn feed(app: &App, keys: &str) {
    for k in Key::parse_seq(keys).unwrap() {
        app.handle_key(k);
        app.poll();
    }
}

fn line(app: &App) -> usize {
    let ed = app.rt.editor.borrow();
    let t = ed.text().slice(..);
    t.char_to_line(ed.selection().primary().cursor(t))
}

#[test]
fn markers_jumps_and_reset() {
    let (dir, file) = repo();
    let app = app(&file);
    assert_eq!(
        hunks(&app),
        vec![(1, 1, HunkKind::Changed), (4, 4, HunkKind::Added)]
    );
    feed(&app, "]g");
    assert_eq!(line(&app), 1);
    feed(&app, "]g");
    assert_eq!(line(&app), 4);
    feed(&app, "[g");
    assert_eq!(line(&app), 1);
    // put the index's line back, then save: one change left
    feed(&app, "<space>gr");
    assert_eq!(
        app.rt.editor.borrow().text().to_string(),
        "a\nb\nc\nd\nnew\n"
    );
    feed(&app, ":w<ret>");
    assert!(
        app.wait_until(T, |a| hunks(a).len() == 1),
        "{:?}",
        hunks(&app)
    );
    let n: usize = app.rt.lua.load("return #orbit.git.hunks()").eval().unwrap();
    assert_eq!(n, 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn blame_popup_view_and_lua() {
    let (dir, file) = repo();
    let app = app(&file);
    feed(&app, "<space>gb");
    assert!(app.wait_until(T, |a| a.rt.editor.borrow().popup.is_some()));
    let lines = app.rt.editor.borrow().popup.as_ref().unwrap().lines.clone();
    assert!(lines[0].ends_with("Tess"), "{lines:?}");
    assert_eq!(lines[2], "first");
    let author: String = app
        .rt
        .lua
        .load("return orbit.git.blame(1).author")
        .eval()
        .unwrap();
    assert_eq!(author, "Tess");
    let committed: bool = app
        .rt
        .lua
        .load("return orbit.git.blame(2).committed")
        .eval()
        .unwrap();
    assert!(!committed, "line 2 is changed and not committed");
    feed(&app, "<esc>:blame<ret>");
    assert!(app.wait_until(T, |a| a.rt.editor.borrow().buffer().name()
        == "*blame x.txt*"));
    assert!(app.rt.editor.borrow().text().to_string().contains("Tess"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn inline_blame_when_asked() {
    let (dir, file) = repo();
    let app = App::new(AppOptions {
        clean: true,
        config_dir: None,
        runtime_dir: default_runtime_dir(),
        palette: None,
    })
    .unwrap();
    app.rt
        .exec("orbit.option.set('git_blame_inline', true)", "t")
        .unwrap();
    app.open_files(std::slice::from_ref(&file));
    assert!(app.wait_until(T, |a| a.rt.editor.borrow().buffer().blame.len() == 5));
    let b = app.rt.editor.borrow().buffer().blame.clone();
    assert!(
        b[0].starts_with("Tess, ") && b[0].ends_with(" · first"),
        "{b:?}"
    );
    assert_eq!(b[1], "not committed yet");
    let _ = std::fs::remove_dir_all(dir);
}
