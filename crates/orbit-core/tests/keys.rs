use orbit_core::testing::{editor, feed, keys, state};

#[test]
fn word_motion_then_delete() {
    keys("#[f|]#oo bar", "w", "#[foo |]#bar");
    keys("#[f|]#oo bar", "wd", "#[b|]#ar");
    keys("#[f|]#oo bar", "e", "#[foo|]# bar");
    keys("foo #[b|]#ar", "b", "#[|foo ]#bar");
}

#[test]
fn line_select_delete() {
    keys("#[a|]#\nb\nc", "xd", "#[b|]#\nc");
    keys("#[a|]#\nb\nc", "xx", "#[a\nb\n|]#c");
    keys("a\n#[b|]#\nc", "2x", "a\n#[b\nc|]#");
}

#[test]
fn add_cursors_below() {
    keys("#[a|]#b\ncd\nef", "CC", "#(a|)#b\n#(c|)#d\n#[e|]#f");
}

#[test]
fn insert_and_append() {
    keys("#[a|]#", "ix<esc>", "x#[|a]#");
    keys("#[a|]#b", "ax<esc>", "#[ax|]#b");
    keys("#[h|]#ello", "Ax<esc>", "hello#[x|]#");
    keys("#[h|]#ello\n", "Ax<esc>", "hellox#[\n|]#");
}

#[test]
fn one_insert_session_is_one_undo_step_and_restores_selection() {
    keys("#[h|]#ello", "ixyz<esc>u", "#[|h]#ello");
    keys("#[h|]#ello", "ixyz<esc>uU", "xyz#[|h]#ello");
}

#[test]
fn change_replaces_selection() {
    keys("#[f|]#oo bar", "wcX<esc>", "X#[b|]#ar");
}

#[test]
fn empty_buffer_never_panics() {
    for k in [
        "d",
        "x",
        "xd",
        "w",
        "b",
        "e",
        "j",
        "k",
        "gg",
        "ge",
        "C",
        "p",
        "J",
        "o<esc>",
        "A<bs><esc>",
        "u",
        "U",
        "%d",
        ";",
        "<gt>",
        "<lt>",
        "rx",
        "~",
        "s<ret>",
        "/a<ret>",
        "n",
        "<A-s>",
        "f",
        "fx",
    ] {
        let mut ed = editor("#[|]#");
        feed(&mut ed, k);
        let _ = state(&ed);
    }
    keys("#[|]#", "dxd", "#[|]#");
}

#[test]
fn trailing_newline_buffer() {
    for k in [
        "j", "ge", "x", "xd", "gl", "A", "o", "w", "e", "C", "xJ", "jx",
    ] {
        let mut ed = editor("#[a|]#\n");
        feed(&mut ed, k);
        let _ = state(&ed);
    }
}

#[test]
fn graphemes_move_as_one() {
    keys("#[👍|]#é", "l", "👍#[é|]#");
    keys("a#[e\u{301}|]#b", "l", "ae\u{301}#[b|]#");
    keys("👍#[é|]#", "h", "#[👍|]#é");
}

#[test]
fn many_cursors_merge_and_delete() {
    let mut ed = editor("#[a|]#b\ncd");
    feed(&mut ed, "CCCCd");
    assert_eq!(state(&ed), "#(b|)#\n#[d|]#");
}

#[test]
fn counts() {
    keys("#[a|]#bcdef", "3l", "abc#[d|]#ef");
    keys("#[a|]#\nb\nc\nd", "3G", "a\nb\n#[c|]#\nd");
    keys("#[o|]#ne two three", "2w", "one #[two |]#three");
}

#[test]
fn find_and_replace_char() {
    keys("#[a|]#,b,c", "f,", "#[a,|]#b,c");
    keys("#[a|]#bc", "rx", "#[x|]#bc");
    keys("#[a|]#bc", "vlrx", "#[xx|]#c");
}

#[test]
fn yank_paste() {
    keys("#[a|]#b", "yp", "a#[a|]#b");
    keys("#[a|]#\nb", "xyp", "a\n#[a\n|]#b");
}

#[test]
fn select_regex_and_split() {
    let mut ed = editor("#[|foo bar foo]#");
    feed(&mut ed, "sfoo<ret>");
    assert_eq!(state(&ed), "#[foo|]# bar #(foo|)#");
    keys("#[a\nb|]#", "<A-s>", "#[a|]#\n#(b|)#");
}

#[test]
fn search_next() {
    let mut ed = editor("#[x|]# ab ab");
    feed(&mut ed, "/ab<ret>");
    assert_eq!(state(&ed), "x #[ab|]# ab");
    feed(&mut ed, "n");
    assert_eq!(state(&ed), "x ab #[ab|]#");
}

#[test]
fn open_line_with_indent() {
    keys("  #[a|]#", "ob<esc>", "  a\n  #[b|]#");
}

#[test]
fn indent_join_toggle_case() {
    keys("#[a|]#\nb", "<gt>", "    #[a|]#\nb");
    keys("#[a|]#\n  b", "J", "#[a|]# b");
    keys("#[a|]#B", "vl~", "#[Ab|]#");
}

#[test]
fn select_mode_extends() {
    keys("#[a|]#bc", "vll", "#[abc|]#");
    keys("#[a|]#bc", "vll<esc>l", "ab#[c|]#");
}

#[test]
fn command_prompt_goto_line() {
    keys("#[a|]#\nb\nc", ":3<ret>", "a\nb\n#[c|]#");
}

#[test]
fn quit_refuses_unsaved() {
    let mut ed = editor("#[a|]#");
    feed(&mut ed, "ix<esc>:q<ret>");
    assert!(!ed.should_quit);
    assert!(ed.last_message().unwrap().text.contains("unsaved"));
    feed(&mut ed, ":q!<ret>");
    assert!(ed.should_quit);
}
