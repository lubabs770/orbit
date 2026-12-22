//! M4: folds, through real keys.
use orbit_core::testing::{editor, feed};

fn ed6() -> orbit_core::Editor {
    editor("#[a|]#\nb\nc\nd\ne\nf\n")
}

fn line(ed: &orbit_core::Editor) -> usize {
    let t = ed.text().slice(..);
    t.char_to_line(ed.selection().primary().cursor(t))
}

#[test]
fn zf_folds_the_selected_lines_and_j_steps_over() {
    let mut ed = ed6();
    feed(&mut ed, "jxxxzf");
    let b = ed.buffer();
    assert_eq!(b.fold_lines(), vec![(1, 3, true)]);
    assert!(b.hidden(2) && b.hidden(3) && !b.hidden(1) && !b.hidden(4));
    feed(&mut ed, "gg");
    feed(&mut ed, "j");
    assert_eq!(line(&ed), 1, "onto the fold's first line");
    feed(&mut ed, "j");
    assert_eq!(line(&ed), 4, "over the hidden lines");
    feed(&mut ed, "k");
    assert_eq!(line(&ed), 1, "back onto the fold");
}

#[test]
fn zo_zc_za_and_jumping_in_opens() {
    let mut ed = ed6();
    feed(&mut ed, "jxxxzf");
    feed(&mut ed, "zo");
    assert_eq!(ed.buffer().fold_lines(), vec![(1, 3, false)]);
    feed(&mut ed, "jzc");
    assert_eq!(
        ed.buffer().fold_lines(),
        vec![(1, 3, true)],
        "zc from inside"
    );
    feed(&mut ed, "za");
    assert!(!ed.buffer().fold_lines()[0].2);
    feed(&mut ed, "zaggjj");
    assert_eq!(line(&ed), 4);
    // a search landing inside opens the fold
    feed(&mut ed, "gg/c<ret>");
    assert_eq!(line(&ed), 2);
    assert!(!ed.buffer().fold_lines()[0].2);
}

#[test]
fn folds_follow_edits_and_zr_zm() {
    let mut ed = ed6();
    feed(&mut ed, "jxxxzfggOnew<esc>");
    assert_eq!(ed.buffer().fold_lines(), vec![(2, 4, true)]);
    feed(&mut ed, "zR");
    assert!(!ed.buffer().fold_lines()[0].2);
    feed(&mut ed, "zM");
    assert!(ed.buffer().fold_lines()[0].2);
    assert_eq!(ed.buffer().visible_rows(0, 7), 5);
}
