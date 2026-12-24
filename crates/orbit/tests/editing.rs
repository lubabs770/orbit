//! M3b: surround on `m` (runtime/lua/surround.lua) and auto-pairs, through
//! the real keymap.
use orbit::app::{default_runtime_dir, App, AppOptions};
use orbit_core::selection::{Range, Selection};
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
    app.rt
        .editor
        .borrow_mut()
        .set_selection(Selection::point(0));
    app
}

fn feed(app: &App, keys: &str) {
    for k in Key::parse_seq(keys).unwrap() {
        app.handle_key(k);
    }
}

fn text(app: &App) -> String {
    app.rt.editor.borrow().text().to_string()
}

fn select(app: &App, from: usize, to: usize) {
    app.rt
        .editor
        .borrow_mut()
        .set_selection(Selection::single(from, to));
}

fn selected(app: &App) -> String {
    let ed = app.rt.editor.borrow();
    let r = ed.selection().primary();
    ed.text().slice(r.from()..r.to()).to_string()
}

#[test]
fn add_delete_replace() {
    let a = app("foo bar");
    select(&a, 0, 3);
    feed(&a, "ms(");
    assert_eq!(text(&a), "(foo) bar");
    feed(&a, "mr([");
    assert_eq!(text(&a), "[foo] bar");
    feed(&a, "md]");
    assert_eq!(text(&a), "foo bar");
    feed(&a, "u");
    assert_eq!(text(&a), "[foo] bar", "each is one undo step");
}

#[test]
fn select_inside_around_and_match() {
    let a = app("f(a, (b), c)");
    select(&a, 6, 7); // on `b`
    feed(&a, "mi(");
    assert_eq!(selected(&a), "b");
    feed(&a, "ma(");
    assert_eq!(selected(&a), "(b)");
    // from the inner pair outward: the selection is inside the outer one
    feed(&a, "mi(");
    assert_eq!(selected(&a), "b");
    select(&a, 3, 4); // on `,`: the outer pair
    feed(&a, "mi(");
    assert_eq!(selected(&a), "a, (b), c");
    select(&a, 1, 2);
    feed(&a, "mm");
    assert_eq!(app_cursor(&a), 11);
    feed(&a, "mm");
    assert_eq!(app_cursor(&a), 1);
}

fn app_cursor(a: &App) -> usize {
    let ed = a.rt.editor.borrow();
    ed.selection().primary().cursor(ed.text().slice(..))
}

#[test]
fn every_selection_at_once() {
    let a = app("x y");
    a.rt.editor
        .borrow_mut()
        .set_selection(Selection::new(vec![Range::new(0, 1), Range::new(2, 3)], 0));
    feed(&a, "ms\"");
    assert_eq!(text(&a), "\"x\" \"y\"");
    // two cursors in one pair delete it once
    let b = app("(ab)");
    b.rt.editor
        .borrow_mut()
        .set_selection(Selection::new(vec![Range::new(1, 2), Range::new(2, 3)], 0));
    feed(&b, "md(");
    assert_eq!(text(&b), "ab");
}

#[test]
fn quotes_and_missing_pairs() {
    let a = app("say 'hi' now");
    select(&a, 5, 6);
    feed(&a, "mi'");
    assert_eq!(selected(&a), "hi");
    feed(&a, "md{");
    assert_eq!(text(&a), "say 'hi' now", "nothing to delete");
}

#[test]
fn quote_pairs_by_position_and_non_ascii_match() {
    // cursor on the closing quote
    let a = app("x 'hi' y");
    select(&a, 5, 6);
    feed(&a, "md'");
    assert_eq!(text(&a), "x hi y");
    // between two strings there is no pair to delete
    let b = app("'a' x 'b'");
    select(&b, 4, 5);
    feed(&b, "md'");
    assert_eq!(text(&b), "'a' x 'b'");
    // mm on a multi-byte character stays put, without an error
    let c = app("é(x)");
    select(&c, 0, 1); // chars
    feed(&c, "mm");
    assert_eq!(selected(&c), "é");
    let msgs =
        c.rt.editor
            .borrow()
            .messages
            .iter()
            .map(|m| m.text.clone())
            .collect::<Vec<_>>();
    assert!(
        msgs.iter().all(|m| !m.contains("inside a character")),
        "{msgs:?}"
    );
}

#[test]
fn auto_pairs_from_lua() {
    let a = app("");
    feed(&a, "i(<esc>");
    assert_eq!(text(&a), "()");
    a.rt.exec("orbit.pairs('', '')", "t").unwrap();
    feed(&a, "ggdi(<esc>");
    assert!(text(&a).starts_with("("), "{:?}", text(&a));
    assert!(a.rt.exec("orbit.pairs('x', '(')", "t").is_err());
}

#[test]
fn a_terminal_paste_with_cr_line_breaks_inserts_lf() {
    let app = app("");
    app.paste("def f():\r    pass\r\nend\r");
    assert_eq!(text(&app), "def f():\n    pass\nend\n");
}

#[test]
fn a_file_named_on_the_command_line_that_isnt_text_is_described() {
    let d = std::env::temp_dir().join(format!("orbit-cli-bin-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let big = d.join("big.txt");
    let mut bytes = b"line of text\n".repeat(6000);
    bytes.extend_from_slice(b"caf\xe9\n");
    std::fs::write(&big, bytes).unwrap();
    let app = app("");
    app.open_files(&[big]);
    let ed = app.rt.editor.borrow();
    assert_eq!(ed.buffer().kind.as_deref(), Some("binary"));
    assert!(ed.text().to_string().contains("not text"));
}

#[test]
fn messages_is_one_buffer_refreshed_each_time() {
    let a = app("hello\n");
    a.rt.editor.borrow_mut().info("first note");
    feed(&a, ":messages<ret>");
    assert!(text(&a).contains("first note"));
    let id = a.rt.editor.borrow().buffer().id;
    feed(&a, ":bp<ret>");
    a.rt.editor.borrow_mut().info("second note");
    feed(&a, ":messages<ret>");
    let ed = a.rt.editor.borrow();
    assert_eq!(ed.buffer().id, id, "the same buffer");
    assert_eq!(ed.buffer().title.as_deref(), Some("*messages*"));
    assert!(ed.buffer().text.to_string().contains("second note"));
    assert!(!ed.buffer().unsaved(), "nothing for :q to ask about");
}
