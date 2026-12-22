//! M3a: the language server client against a fake server
//! (tests/fixtures/fake_lsp.py), end to end through the keymap.
#![cfg(unix)]
use std::path::PathBuf;
use std::time::Duration;

use orbit::app::{default_runtime_dir, App, AppOptions};
use orbit_core::Key;

const T: Duration = Duration::from_secs(10);

/// An app with `text` open as `x.fk` in a fresh folder, served by the fake.
fn app(text: &str) -> (App, PathBuf) {
    let app = App::new(AppOptions {
        clean: true,
        config_dir: None,
        runtime_dir: default_runtime_dir(),
        palette: None,
    })
    .unwrap();
    let server = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_lsp.py");
    app.rt
        .exec(
            &format!(
                "orbit.lsp.languages = {{ fake = {{ extensions = {{'fk'}}, roots = {{}},
                   servers = {{ {{ name = 'fake', cmd = {{ 'python3', {:?} }} }} }} }} }}
                 orbit.formatters = {{}}",
                server.display().to_string()
            ),
            "t",
        )
        .unwrap();
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("orbit-lsp-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("x.fk");
    std::fs::write(&file, text).unwrap();
    app.open_files(std::slice::from_ref(&file));
    assert!(
        app.wait_until(T, |a| a.lsp.borrow().docs.values().next().is_some()),
        "document never opened"
    );
    (app, dir)
}

fn feed(app: &App, keys: &str) {
    for k in Key::parse_seq(keys).unwrap() {
        app.handle_key(k);
        app.poll();
    }
}

fn text(app: &App) -> String {
    app.rt.editor.borrow().text().to_string()
}

fn popup(app: &App) -> Vec<String> {
    app.rt
        .editor
        .borrow()
        .popup
        .as_ref()
        .map(|p| p.lines.clone())
        .unwrap_or_default()
}

fn diag_count(app: &App) -> usize {
    app.rt.editor.borrow().buffer().diagnostics.len()
}

fn cursor(app: &App) -> usize {
    let ed = app.rt.editor.borrow();
    ed.selection().primary().cursor(ed.text().slice(..))
}

#[test]
fn diagnostics_arrive_and_follow_edits() {
    let (app, _d) = app("ok bad\nbad\n");
    assert!(app.wait_until(T, |a| diag_count(a) == 2), "two diagnostics");
    // fix one: the server re-publishes after the change
    feed(&app, "jxd");
    assert!(
        app.wait_until(T, |a| diag_count(a) == 1),
        "one left after the edit"
    );
    feed(&app, "gg]d");
    assert_eq!(cursor(&app), 3, "]d jumps to it");
}

#[test]
fn hover_shows_docs_and_any_key_closes_it() {
    let (app, _d) = app("hello world\n");
    feed(&app, "fwK");
    assert!(app.wait_until(T, |a| !popup(a).is_empty()));
    assert_eq!(popup(&app), vec!["docs for world"]);
    feed(&app, "<esc>");
    assert!(popup(&app).is_empty());
}

#[test]
fn goto_definition_and_references() {
    let (app, _d) = app("target\nx target\n");
    feed(&app, "jfagd");
    assert!(
        app.wait_until(T, |a| cursor(a) == 0),
        "jumped to the first occurrence"
    );
    feed(&app, "gr");
    assert!(
        app.wait_until(T, |a| a.host.borrow().picker.is_some()),
        "references picker"
    );
    assert_eq!(app.host.borrow().picker.as_ref().unwrap().items.len(), 2);
    feed(&app, "<down><ret>");
    assert_eq!(cursor(&app), 9);
}

#[test]
fn completion_pops_up_as_you_type_and_tab_accepts() {
    let (app, _d) = app("\n");
    feed(&app, "ial");
    assert!(app.wait_until(T, |a| !popup(a).is_empty()), "list opened");
    assert_eq!(popup(&app)[0], "alpha  first");
    assert!(
        !popup(&app).iter().any(|l| l == "beta"),
        "filtered by the typed word"
    );
    feed(&app, "<down><tab>");
    assert_eq!(text(&app), "alphabet\n");
    assert!(popup(&app).is_empty());
    // Enter without picking is a newline
    feed(&app, " al");
    assert!(app.wait_until(T, |a| !popup(a).is_empty()));
    feed(&app, "<ret>");
    assert_eq!(text(&app), "alphabet al\n\n");
}

#[test]
fn rename_changes_every_occurrence_in_one_undo_step() {
    let (app, _d) = app("foo\nfoo bar foo\n");
    feed(&app, ":rename baz<ret>");
    assert!(app.wait_until(T, |a| text(a) == "baz\nbaz bar baz\n"));
    feed(&app, "u");
    assert_eq!(text(&app), "foo\nfoo bar foo\n");
}

#[test]
fn code_action_from_the_picker() {
    let (app, _d) = app("a bad b\n");
    assert!(app.wait_until(T, |a| diag_count(a) == 1));
    feed(&app, "w<space>a");
    assert!(app.wait_until(T, |a| a.host.borrow().picker.is_some()));
    feed(&app, "<ret>");
    assert_eq!(text(&app), "a good b\n");
}

#[test]
fn format_on_save_uses_the_server() {
    let (app, dir) = app("a  \nb\t\n");
    feed(&app, ":w<ret>");
    let msgs: Vec<String> = app
        .rt
        .editor
        .borrow()
        .messages
        .iter()
        .map(|m| m.text.clone())
        .collect();
    assert_eq!(text(&app), "a\nb\n", "{msgs:?}");
    assert_eq!(std::fs::read_to_string(dir.join("x.fk")).unwrap(), "a\nb\n");
    app.rt
        .exec("orbit.option.set('format_on_save', false)", "t")
        .unwrap();
    feed(&app, "ic  <esc>:w<ret>");
    assert_eq!(
        std::fs::read_to_string(dir.join("x.fk")).unwrap(),
        "c  a\nb\n"
    );
}

#[test]
fn external_formatter_wins_and_symbols_list() {
    let (app, dir) = app("b\na\n");
    app.rt.exec("orbit.formatters.fk = 'sort'", "t").unwrap();
    feed(&app, ":w<ret>");
    assert_eq!(std::fs::read_to_string(dir.join("x.fk")).unwrap(), "a\nb\n");
    feed(&app, "<space>s");
    assert!(app.wait_until(T, |a| a.host.borrow().picker.is_some()));
    let items = app.host.borrow().picker.as_ref().unwrap().items.clone();
    assert_eq!(items, vec!["main  function", "  inner  variable"]);
}

#[test]
fn health_lists_servers() {
    let (app, _d) = app("x\n");
    feed(&app, ":health<ret>");
    let t = text(&app);
    assert!(t.contains("fake (fk)"), "{t}");
    assert!(t.contains("✓ server fake"), "{t}");
}

#[test]
fn completion_after_backspace_keeps_text_after_the_cursor() {
    let (app, _d) = app(")\n");
    feed(&app, "ial");
    assert!(app.wait_until(T, |a| !popup(a).is_empty()));
    feed(&app, "<bs><tab>");
    assert_eq!(text(&app), "alpha)\n");
}

#[test]
fn ctrl_x_completes_words_without_a_server() {
    let app = App::new(AppOptions {
        clean: true,
        config_dir: None,
        runtime_dir: default_runtime_dir(),
        palette: None,
    })
    .unwrap();
    app.rt
        .exec("orbit.option.set('completion_auto', false)", "t")
        .unwrap();
    feed(&app, "ihello<ret>he");
    assert!(popup(&app).is_empty(), "not automatic");
    feed(&app, "<C-x>");
    assert_eq!(popup(&app), vec!["hello"]);
    feed(&app, "<tab>");
    assert!(text(&app).starts_with("hello"));
}

/// Against a real server (clangd), when installed: `cargo test -- --ignored`.
#[test]
#[ignore]
fn real_clangd_smoke() {
    if orbit::lsp::which("clangd").is_none() {
        return;
    }
    let app = App::new(AppOptions {
        clean: true,
        config_dir: None,
        runtime_dir: default_runtime_dir(),
        palette: None,
    })
    .unwrap();
    let dir = std::env::temp_dir().join(format!("orbit-clangd-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let main = dir.join("main.c");
    std::fs::write(
        &main,
        "int square(int n) { return n * n; }\nint main(void) { return square(missing); }\n",
    )
    .unwrap();
    app.open_files(std::slice::from_ref(&main));
    let ok = app.wait_until(Duration::from_secs(30), |a| diag_count(a) > 0);
    let msgs: Vec<String> = app
        .rt
        .editor
        .borrow()
        .messages
        .iter()
        .map(|m| m.text.clone())
        .collect();
    assert!(ok, "clangd reported the undeclared name: {msgs:?}");
    feed(&app, "jfsK");
    assert!(
        app.wait_until(Duration::from_secs(10), |a| !popup(a).is_empty()),
        "hover"
    );
    assert!(
        popup(&app).join(" ").contains("square"),
        "{:?}",
        popup(&app)
    );
    feed(&app, "gd");
    assert!(
        app.wait_until(Duration::from_secs(10), |a| cursor(a) < 20),
        "definition on line 1"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore]
fn repro_wq_with_clangd() {
    let app = App::new(AppOptions {
        clean: true,
        config_dir: None,
        runtime_dir: default_runtime_dir(),
        palette: None,
    })
    .unwrap();
    let dir = std::env::temp_dir().join(format!("orbit-wq-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let main = dir.join("foarek.c");
    std::fs::write(
        &main,
        "#include <stdio.h>\n\n\nint main(void){\n\nprintf(\"hello\");\n\nreturn 0;\n}\n",
    )
    .unwrap();
    app.open_files(std::slice::from_ref(&main));
    std::thread::sleep(Duration::from_secs(3));
    app.poll();
    feed(&app, "5ggoprin");
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(100));
        app.poll();
    }
    eprintln!(
        "popup open: {:?} mode={:?}",
        app.rt.editor.borrow().popup.is_some(),
        app.rt.editor.borrow().mode
    );
    feed(&app, "<esc>");
    eprintln!(
        "after esc: popup={:?} mode={:?}",
        app.rt.editor.borrow().popup.is_some(),
        app.rt.editor.borrow().mode
    );
    feed(&app, ":wq<ret>");
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(100));
        app.poll();
    }
    let ed = app.rt.editor.borrow();
    let msgs: Vec<String> = ed.messages.iter().map(|m| m.text.clone()).collect();
    eprintln!(
        "quit={} modified={} disk={:?}\nmsgs={msgs:#?}",
        ed.should_quit,
        ed.buffer().modified,
        std::fs::read_to_string(&main).unwrap()
    );
}
