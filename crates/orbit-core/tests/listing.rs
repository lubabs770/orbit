//! M4b: which listed line became what, from the keys you'd really press.
use orbit_core::listing::{changes, mark_lines, Changes};
use orbit_core::testing::{editor, feed};

fn run(keys: &str) -> Changes {
    let mut ed = editor("#[a|]#lpha\nbeta\ngamma\n");
    let id = ed.buffer().id;
    let items = ["alpha", "beta", "gamma"]
        .iter()
        .map(|s| (s.to_string(), s.to_string()))
        .collect();
    let lines = mark_lines(ed.buffers.get_mut(&id).unwrap(), items);
    feed(&mut ed, keys);
    changes(&ed.buffers[&id], &lines)
}

fn ch(renamed: &[(&str, &str)], deleted: &[&str], added: &[&str]) -> Changes {
    Changes {
        renamed: renamed
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
        deleted: deleted.iter().map(|s| s.to_string()).collect(),
        added: added.iter().map(|s| s.to_string()).collect(),
    }
}

#[test]
fn nothing_changed() {
    assert_eq!(run(""), ch(&[], &[], &[]));
    assert!(run("").is_empty());
}

#[test]
fn append_and_rename_in_place() {
    assert_eq!(run("A2<esc>"), ch(&[("alpha", "alpha2")], &[], &[]));
    assert_eq!(run("jwcdelta<esc>"), ch(&[("beta", "delta")], &[], &[]));
}

#[test]
fn delete_lines() {
    assert_eq!(run("xd"), ch(&[], &["alpha"], &[]));
    assert_eq!(run("jxd"), ch(&[], &["beta"], &[]));
    assert_eq!(run("jjxd"), ch(&[], &["gamma"], &[]));
    assert_eq!(run("xxd"), ch(&[], &["alpha", "beta"], &[]));
}

#[test]
fn retype_a_whole_line_keeps_its_identity() {
    assert_eq!(
        run("jxcomega<ret><esc>"),
        ch(&[("beta", "omega")], &[], &[])
    );
}

#[test]
fn new_lines_above_and_below_are_added() {
    assert_eq!(run("jOnew<esc>"), ch(&[], &[], &["new"]));
    assert_eq!(run("jonew<esc>"), ch(&[], &[], &["new"]));
    assert_eq!(run("geonew<esc>"), ch(&[], &[], &["new"]));
}

#[test]
fn join_and_empty_lines() {
    assert_eq!(run("J"), ch(&[("alpha", "alpha beta")], &["beta"], &[]));
    assert_eq!(run("jgld"), ch(&[("beta", "bet")], &[], &[]));
    // clearing a line's text without removing the line deletes the item
    assert_eq!(run("jghvgld<esc>"), ch(&[], &["beta"], &[]));
    assert_eq!(
        run("o<esc>"),
        ch(&[], &[], &[]),
        "a blank line adds nothing"
    );
}

#[test]
fn typing_at_the_start_of_a_name_is_a_rename() {
    assert_eq!(run("jghisub/<esc>"), ch(&[("beta", "sub/beta")], &[], &[]));
    assert_eq!(run("ghrA"), ch(&[("alpha", "Alpha")], &[], &[]));
    assert_eq!(run("Ix<esc>"), ch(&[("alpha", "xalpha")], &[], &[]));
}

#[test]
fn delete_one_rename_the_next() {
    assert_eq!(run("xdAX<esc>"), ch(&[("beta", "betaX")], &["alpha"], &[]));
}

#[test]
fn moving_a_line_is_not_delete_and_create() {
    assert_eq!(run("xdp"), ch(&[], &[], &[]));
    assert_eq!(run("ggxdgep"), ch(&[], &[], &[]));
    assert_eq!(run("jxdkP"), ch(&[], &[], &[]));
}

#[test]
fn undo_back_to_the_listing_changes_nothing() {
    assert_eq!(run("%du"), ch(&[], &[], &[]));
    assert_eq!(run("jxd<esc>kxd<esc>uu"), ch(&[], &[], &[]));
}

#[test]
fn a_pasted_copy_is_new() {
    assert_eq!(run("xyp"), ch(&[], &[], &["alpha"]));
}

#[test]
fn renaming_onto_another_name_is_a_rename() {
    assert_eq!(run("jghvglcgamma<esc>"), ch(&[("beta", "gamma")], &[], &[]));
}
