use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use orbit_core::commands::test_defaults;
use orbit_core::keymap::Lookup;
use orbit_core::testing::editor;
use orbit_core::Key;
use orbit_lua::Runtime;

fn loaded(marked: &str) -> Rc<Runtime> {
    let mut ed = editor(marked);
    ed.keymaps = Default::default();
    let rt = Runtime::new(Rc::new(RefCell::new(ed))).unwrap();
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../runtime/lua");
    rt.load_runtime(&dir).unwrap();
    rt
}

#[test]
fn lua_keymap_matches_test_defaults() {
    let rt = loaded("#[a|]#");
    let ed = rt.editor.borrow();
    for (mode, keys, name) in test_defaults().bindings() {
        let seq = Key::parse_seq(&keys).unwrap();
        match ed.keymaps.lookup(&mode, &seq, |s| s.to_string()) {
            Lookup::Matched(n) => assert_eq!(n, name, "{mode} {keys}"),
            other => panic!("{mode} {keys}: expected {name}, got {other:?}"),
        }
    }
}

#[test]
fn statusline_default_segments() {
    let rt = loaded("é#[a|]#");
    let view = rt.editor.borrow().focus;
    let (left, right) = rt.statusline(view);
    let l: String = left.iter().map(|s| s.text.as_str()).collect();
    let r: String = right.iter().map(|s| s.text.as_str()).collect();
    assert!(l.contains("NOR"), "{l}");
    assert!(r.contains("1:2"), "{r}");
}

#[test]
fn broken_segment_shows_bang() {
    let rt = loaded("#[a|]#");
    rt.exec(
        "table.insert(orbit.statusline.right, function() error('x') end)",
        "t",
    )
    .unwrap();
    let view = rt.editor.borrow().focus;
    let (_, right) = rt.statusline(view);
    assert_eq!(right.last().unwrap().text, "!");
}

#[test]
fn default_theme_shows_a_hint_until_changed() {
    let rt = loaded("#[a|]#");
    let view = rt.editor.borrow().focus;
    let right = |rt: &Runtime| {
        rt.statusline(view)
            .1
            .iter()
            .map(|s| s.text.clone())
            .collect::<String>()
    };
    assert!(
        right(&rt).contains("<space>t: theme preview"),
        "{}",
        right(&rt)
    );
    rt.exec("orbit.option.set('theme', 'onedark')", "t")
        .unwrap();
    assert!(!right(&rt).contains("theme preview"), "{}", right(&rt));
}
