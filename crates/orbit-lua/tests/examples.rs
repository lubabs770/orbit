//! The plugins in examples/ load and work.
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use orbit_core::testing::editor;
use orbit_core::Key;
use orbit_lua::Runtime;

fn with_example(marked: &str, file: &str) -> Rc<Runtime> {
    let mut ed = editor(marked);
    ed.keymaps = Default::default();
    let rt = Runtime::new(Rc::new(RefCell::new(ed))).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    rt.load_runtime(&root.join("runtime/lua")).unwrap();
    rt.exec_file(&root.join("examples").join(file)).unwrap();
    rt
}

fn feed(rt: &Runtime, keys: &str) {
    for k in Key::parse_seq(keys).unwrap() {
        let _ = rt.handle_key(k);
    }
}

fn text(rt: &Runtime) -> String {
    rt.editor.borrow().text().to_string()
}

fn last_message(rt: &Runtime) -> String {
    rt.editor
        .borrow()
        .messages
        .last()
        .map(|m| m.text.clone())
        .unwrap_or_default()
}

#[test]
fn surround_wraps_every_selection_in_one_undo_step() {
    let rt = with_example("#[foo|]# #[bar|]#", "surround.lua");
    feed(&rt, "<space>s(");
    assert_eq!(text(&rt), "(foo) (bar)");
    feed(&rt, "u");
    assert_eq!(text(&rt), "foo bar");
    feed(&rt, "U");
    feed(&rt, "<space>sd");
    assert_eq!(text(&rt), "foo bar");
    feed(&rt, "<space>s\"");
    assert_eq!(text(&rt), "\"foo\" \"bar\"");
}

#[test]
fn trim_removes_trailing_whitespace() {
    let rt = with_example("#[a|]#  \nb\t\nc", "trim-whitespace.lua");
    feed(&rt, ":trim<ret>");
    assert_eq!(text(&rt), "a\nb\nc");
    assert!(
        last_message(&rt).contains("trimmed 2"),
        "{}",
        last_message(&rt)
    );
    feed(&rt, ":trim<ret>");
    assert!(last_message(&rt).contains("nothing to trim"));
    feed(&rt, "u");
    assert_eq!(text(&rt), "a  \nb\t\nc", "one undo step");
}

#[test]
fn word_count_segment_and_command() {
    let rt = with_example("#[o|]#ne two  three\nfour", "word-count.lua");
    let view = rt.editor.borrow().focus;
    let right = |rt: &Runtime| {
        rt.statusline(view)
            .1
            .iter()
            .map(|s| s.text.clone())
            .collect::<String>()
    };
    assert!(right(&rt).contains("4w"), "{}", right(&rt));
    feed(&rt, "ifive <esc>");
    assert!(
        right(&rt).contains("5w"),
        "recounted after an edit: {}",
        right(&rt)
    );
    feed(&rt, ":words<ret>");
    assert_eq!(last_message(&rt), "5 words, 2 lines, 24 bytes");
}

#[test]
fn trim_on_save_writes_a_clean_file() {
    let dir = std::env::temp_dir().join(format!("orbit-trim-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("t.txt");
    std::fs::write(&file, "x  \ny\t\n").unwrap();
    let mut ed = editor("#[|]#");
    ed.keymaps = Default::default();
    let rt = Runtime::new(Rc::new(RefCell::new(ed))).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    rt.load_runtime(&root.join("runtime/lua")).unwrap();
    rt.add_lua_path(&root.join("examples")).unwrap();
    rt.exec(r#"require("trim-whitespace").on_save = true"#, "t")
        .unwrap();
    rt.editor.borrow_mut().open(&file).unwrap();
    feed(&rt, ":w<ret>");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "x\ny\n",
        "file on disk trimmed"
    );
    assert!(
        !rt.editor.borrow().buffer().modified,
        "saved again after trimming"
    );
    feed(&rt, "u");
    assert_eq!(text(&rt), "x  \ny\t\n", "the trim is one undo step");
    let _ = std::fs::remove_dir_all(&dir);
}
