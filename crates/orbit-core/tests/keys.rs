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
    keys("#[h|]#ello\n", "Ax<esc>", "hello#[x|]#\n");
}

#[test]
fn one_insert_session_is_one_undo_step_and_restores_selection() {
    keys("#[h|]#ello", "ixyz<esc>u", "#[|h]#ello");
    keys("#[h|]#ello", "ixyz<esc>uU", "xyz#[|h]#ello");
}

#[test]
fn change_replaces_selection() {
    keys("#[f|]#oo bar", "wcX<esc>", "X#[|b]#ar");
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

// ---- regressions from the opus core review ----

#[test]
fn buffer_created_mid_group_still_gets_separate_undo_steps() {
    let mut ed = editor("#[a|]#");
    feed(&mut ed, "i");
    ed.run_native("float.open_scratch", &vec![]).unwrap();
    feed(&mut ed, "<esc>ix<esc>iy<esc>u");
    assert_eq!(ed.text().to_string(), "x");
}

#[test]
fn find_keeps_count() {
    keys("#[a|]#,b,c,d", "2f,", "#[a,b,|]#c,d");
}

#[test]
fn many_copies_below_are_linear() {
    let text: String = (0..40).map(|i| format!("line{i}\n")).collect();
    let mut ed = editor(&format!("#[l|]#{}", &text[1..]));
    let start = std::time::Instant::now();
    feed(&mut ed, "30C");
    assert!(
        start.elapsed().as_secs() < 2,
        "30C took {:?}",
        start.elapsed()
    );
    assert_eq!(ed.selection().len(), 31);
}

#[test]
fn insert_prefix_falls_back_to_text() {
    let mut ed = editor("#[a|]#");
    ed.keymaps.set(
        "insert",
        &orbit_core::Key::parse_seq("jk").unwrap(),
        "mode.normal",
    );
    feed(&mut ed, "ija<esc>");
    assert_eq!(ed.text().to_string(), "jaa");
    feed(&mut ed, "ijk");
    assert_eq!(ed.mode, orbit_core::Mode::Normal);
}

#[test]
fn join_with_several_cursors() {
    keys("#[a|]#\nb\n#(c|)#\nd", "J", "#[a|]# b\n#(c|)# d");
}

#[test]
fn huge_count_does_not_hang() {
    keys("#[a|]#bc", "99999999999l", "ab#[c|]#");
    keys("#[a|]#\nb", "99999999999x", "#[a\nb|]#");
}

#[test]
fn multi_cursor_insert_does_not_absorb_neighbour() {
    keys("#[a|]##(b|)#c", "ix<esc>", "x#[|a]#x#(|b)#c");
}

#[test]
fn copy_below_from_newline_cursor() {
    keys("ab#[\n|]#cd\nef", "C", "ab#(\n|)#cd#[\n|]#ef");
}

#[test]
fn open_line_keeps_crlf() {
    keys("#[a|]#b\r\nc\r\n", "ox<esc>", "ab\r\n#[x|]#\r\nc\r\n");
}

#[test]
fn append_line_end_then_escape_lands_on_typed_char() {
    keys("#[a|]#b\ncd", "Ax<esc>", "ab#[x|]#\ncd");
    keys("#[a|]#\nb", "ox<esc>", "a\n#[x|]#\nb");
    keys("#[a|]#b\ncd", "A<esc>", "a#[b|]#\ncd");
}

#[test]
fn save_without_path_errors_and_keeps_modified() {
    let mut ed = editor("#[a|]#");
    feed(&mut ed, "ix<esc>:w<ret>");
    assert!(ed.last_message().unwrap().text.contains("no file name"));
    assert!(ed.buffer().modified);
}

#[cfg(unix)]
#[test]
fn save_readonly_dir_errors_keeps_buffer() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("orbit-ro-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("f.txt");
    std::fs::write(&p, "keep").unwrap();
    let mut ed = editor("#[|]#");
    ed.open(&p).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    feed(&mut ed, "ix<esc>:w<ret>");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    // as root the write succeeds; only check the failure path
    if std::fs::read_to_string(&p).unwrap() == "keep" {
        assert!(ed.last_message().unwrap().text.contains("f.txt"));
        assert!(
            ed.buffer().modified,
            "failed save leaves the buffer modified"
        );
        assert_eq!(ed.text().to_string(), "xkeep");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn save_as_detects_language() {
    let dir = std::env::temp_dir().join(format!("orbit-saveas-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("x.rs");
    let mut ed = editor("#[|]#");
    feed(&mut ed, "ifn main() {}<esc>");
    feed(&mut ed, &format!(":w {}<ret>", p.display()));
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "fn main() {}");
    assert!(ed.buffer().syntax.is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn undo_to_saved_text_clears_modified() {
    let dir = std::env::temp_dir().join(format!("orbit-mod-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("m.txt");
    std::fs::write(&p, "abc").unwrap();
    let mut ed = editor("#[|]#");
    ed.open(&p).unwrap();
    feed(&mut ed, "wd");
    assert!(ed.buffer().modified);
    feed(&mut ed, "u");
    assert!(!ed.buffer().modified, "undo back to the file's text");
    feed(&mut ed, "ix<esc>:w<ret>");
    assert!(!ed.buffer().modified);
    feed(&mut ed, "u");
    assert!(ed.buffer().modified);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn horizontal_scroll_uses_display_columns() {
    let mut ed = editor(&format!("{}#[x|]#", "\t".repeat(40)));
    let view = ed.focus;
    ed.ensure_cursor_visible(
        view,
        orbit_core::Rect {
            x: 0,
            y: 0,
            w: 80,
            h: 10,
        },
    );
    let scroll = ed.views[&view].scroll.1;
    // 40 tabs at width 4 put x at display column 160
    assert!(scroll > 80 && scroll <= 160, "scroll {scroll}");
}

#[test]
fn earlier_later_recover_undone_branch() {
    let mut ed = editor("#[a|]#bc");
    feed(&mut ed, "i1<esc>");
    feed(&mut ed, "u");
    feed(&mut ed, "i2<esc>");
    assert_eq!(ed.text().to_string(), "2abc");
    feed(&mut ed, ":earlier<ret>");
    assert_eq!(
        ed.text().to_string(),
        "1abc",
        "the branch undo abandoned is still there"
    );
    feed(&mut ed, ":earlier 9<ret>");
    assert_eq!(ed.text().to_string(), "abc");
    feed(&mut ed, ":later 2<ret>");
    assert_eq!(ed.text().to_string(), "2abc");
    feed(&mut ed, ":earlier 1h<ret>");
    assert_eq!(ed.text().to_string(), "abc");
    feed(&mut ed, ":later 1x<ret>");
    assert!(
        ed.messages
            .last()
            .is_some_and(|m| m.text.contains("unknown time unit")),
        "{:?}",
        ed.messages.last()
    );
}

#[test]
fn marks_follow_edits() {
    let mut ed = editor("#[a|]#bc def");
    let id = ed.buffer_mut().marks.add(4, 7); // "def"
    feed(&mut ed, "iXY<esc>");
    assert_eq!(
        ed.buffer().marks.get(id),
        Some((6, 9)),
        "moved right by the insert"
    );
    let (s, e) = ed.buffer().marks.get(id).unwrap();
    assert_eq!(ed.text().slice(s..e).to_string(), "def");
    feed(&mut ed, "u");
    assert_eq!(
        ed.buffer().marks.get(id),
        Some((4, 7)),
        "undo maps marks back"
    );
    let point = ed.buffer_mut().marks.add(4, 4); // just before "def"
    feed(&mut ed, "wwiZ<esc>");
    assert_eq!(
        ed.text().to_string(),
        "abc Zdef",
        "typed exactly at the mark"
    );
    assert_eq!(
        ed.buffer().marks.get(point),
        Some((4, 4)),
        "an empty mark stays before text typed at it"
    );
    feed(&mut ed, "%d");
    assert_eq!(
        ed.buffer().marks.get(id),
        Some((0, 0)),
        "deleted text collapses the mark"
    );
}

// ---- M4a: process buffers ----

#[test]
fn quit_asks_once_with_live_processes() {
    let mut ed = editor("#[a|]#");
    let id = ed.new_buffer(orbit_core::Rope::from_str("$ "), None);
    let b = ed.buffers.get_mut(&id).unwrap();
    b.kind = Some("process".into());
    b.title = Some("*sh*".into());
    b.live = true;
    b.modified = true; // a process transcript is never "unsaved"
    feed(&mut ed, ":q<ret>");
    assert!(!ed.should_quit);
    let msg = ed.last_message().unwrap().text.clone();
    assert!(msg.contains("1 process running"), "{msg}");
    // another program started since the warning: warn again
    let id2 = ed.new_buffer(orbit_core::Rope::new(), None);
    ed.buffers.get_mut(&id2).unwrap().live = true;
    feed(&mut ed, ":q<ret>");
    assert!(!ed.should_quit);
    assert!(ed
        .last_message()
        .unwrap()
        .text
        .contains("2 processes running"));
    feed(&mut ed, ":q<ret>");
    assert!(ed.should_quit, "the second :q quits");
}

#[test]
fn process_buffers_keep_no_undo_history() {
    let mut ed = editor("#[a|]#");
    let id = ed.new_buffer(orbit_core::Rope::new(), None);
    ed.show_buffer(id);
    ed.buffers.get_mut(&id).unwrap().kind = Some("process".into());
    feed(&mut ed, "ihello<esc>");
    let t = ed.text().clone();
    ed.apply_to_buffer(
        id,
        orbit_core::Transaction::change(&t, [(5, 5, Some(" out".into()))]),
    );
    feed(&mut ed, "u");
    assert_eq!(ed.text().to_string(), "hello out");
}

#[test]
fn process_buffer_closes_despite_typed_text() {
    let mut ed = editor("#[a|]#");
    let id = ed.new_buffer(orbit_core::Rope::from_str("$ "), None);
    ed.show_buffer(id);
    let b = ed.buffers.get_mut(&id).unwrap();
    b.kind = Some("process".into());
    b.title = Some("*sh*".into());
    b.modified = true;
    assert_eq!(ed.buffers[&id].name(), "*sh*");
    feed(&mut ed, ":bc<ret>");
    assert!(!ed.buffers.contains_key(&id));
}

#[test]
fn prompts_remember_what_was_entered() {
    let mut ed = editor("#[a|]#bc\n");
    feed(&mut ed, ":set tab_width 2<ret>:set tab_width 4<ret>");
    feed(&mut ed, ":<A-p>");
    assert_eq!(ed.prompt.as_ref().unwrap().input, "set tab_width 4");
    feed(&mut ed, "<A-p>");
    assert_eq!(ed.prompt.as_ref().unwrap().input, "set tab_width 2");
    feed(&mut ed, "<A-n><A-n>");
    assert_eq!(
        ed.prompt.as_ref().unwrap().input,
        "",
        "past the newest: empty again"
    );
    feed(&mut ed, "<up><ret>");
    assert_eq!(ed.options.tab_width, 4);
}

#[test]
fn tab_completes_commands_at_the_colon_prompt() {
    let mut ed = editor("#[a|]#bc\n");
    let p = |ed: &orbit_core::Editor| ed.prompt.clone().unwrap();
    // one match: completed, with a space for the argument
    feed(&mut ed, ":them<tab>");
    assert_eq!(p(&ed).input, "theme ");
    feed(&mut ed, "<esc>");
    // several: listed as you type; Tab, Shift-Tab and the arrows move a
    // highlight through them, putting the highlighted one in the input
    feed(&mut ed, ":recov");
    assert!(
        p(&ed).matches.len() >= 2,
        "recover and recover-clear, at least"
    );
    assert_eq!((p(&ed).input.as_str(), p(&ed).match_index), ("recov", None));
    feed(&mut ed, "<tab>");
    assert_eq!(p(&ed).match_index, Some(0));
    assert_eq!(p(&ed).input, p(&ed).matches[0].0);
    feed(&mut ed, "<tab><S-tab>");
    assert_eq!(p(&ed).match_index, Some(0));
    feed(&mut ed, "<down>");
    assert_eq!(p(&ed).match_index, Some(1));
    assert_eq!(p(&ed).input, p(&ed).matches[1].0);
    feed(&mut ed, "<up><up>");
    assert_eq!(p(&ed).match_index, Some(p(&ed).matches.len() - 1), "wraps");
    // typing narrows the list again
    feed(&mut ed, "<esc>:recover-");
    assert_eq!(p(&ed).matches.len(), 1);
    feed(&mut ed, "<esc>");
    // command names too, not only the short words
    feed(&mut ed, ":file.ope<tab>");
    assert_eq!(p(&ed).input, "file.open ");
}

#[test]
fn a_short_word_hides_the_command_it_stands_for() {
    let mut ed = editor("#[a|]#\n");
    let list = |ed: &mut orbit_core::Editor, typed: &str| -> Vec<String> {
        feed(ed, &format!(":{typed}"));
        let m = ed.prompt.take().unwrap().matches;
        m.into_iter().map(|m| m.0).collect()
    };
    let m = list(&mut ed, "b");
    assert!(m.contains(&"bclose".to_string()), "{m:?}");
    assert!(!m.contains(&"buffer.close".to_string()), "{m:?}");
    let m = list(&mut ed, "edit");
    assert!(
        m.contains(&"edit.change".to_string()),
        "no short word: {m:?}"
    );
}

#[test]
fn arrows_recall_history_while_nothing_is_listed() {
    let mut ed = editor("#[a|]#\n");
    feed(&mut ed, ":recover-clear<esc>");
    ed.prompt_history
        .entry(":".into())
        .or_default()
        .push("zzz".into());
    feed(&mut ed, ":<up>");
    assert_eq!(ed.prompt.as_ref().unwrap().input, "zzz");
}

#[test]
fn shift_tab_unindents_in_insert_mode() {
    keys("    #[a|]#b\n", "i<S-tab>", "#[|a]#b\n");
}

#[test]
fn every_tab_completed_word_is_a_command() {
    let mut ed = editor("#[a|]#\n");
    feed(&mut ed, ":<tab>");
    let all = ed.prompt.as_ref().unwrap().matches.clone();
    assert!(all.len() > 30);
    for (w, _) in all {
        assert!(ed.parse_ex(&w).is_ok(), "{w} doesn't parse");
    }
}

#[test]
fn tab_completes_paths_after_edit() {
    let dir = std::env::temp_dir().join(format!("orbit-tabpath-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("main.rs"), "").unwrap();
    std::fs::write(dir.join(".hidden"), "").unwrap();
    let d = dir.display().to_string();
    let mut ed = editor("#[a|]#\n");
    feed(&mut ed, &format!(":e {d}/ma<tab>"));
    assert_eq!(ed.prompt.as_ref().unwrap().input, format!("e {d}/main.rs"));
    feed(&mut ed, "<esc>");
    feed(&mut ed, &format!(":e {d}/"));
    let m: Vec<String> = ed
        .prompt
        .as_ref()
        .unwrap()
        .matches
        .iter()
        .map(|m| m.0.clone())
        .collect();
    assert_eq!(
        m,
        vec![format!("{d}/main.rs"), format!("{d}/src/")],
        "listed as you type, no hidden files"
    );
    // a lone folder goes in and lists its insides
    std::fs::write(dir.join("src/lib.rs"), "").unwrap();
    feed(&mut ed, "s<tab>");
    let p = ed.prompt.clone().unwrap();
    assert_eq!(p.input, format!("e {d}/src/"));
    assert_eq!(p.matches[0].0, format!("{d}/src/lib.rs"));
    let _ = std::fs::remove_dir_all(&dir);
}

fn text_after(input: &str, k: &str) -> String {
    let mut ed = editor(input);
    feed(&mut ed, k);
    ed.text().to_string()
}

#[test]
fn change_at_cursors_one_character_apart() {
    assert_eq!(
        text_after("#[f|]#oo\nfoo\n", "%sfoo<ret>cbar<esc>"),
        "bar\nbar\n"
    );
    assert_eq!(
        text_after("#[o|]#ne two\n", "%s\\w+<ret>cXYZ<esc>"),
        "XYZ XYZ\n"
    );
}

#[test]
fn change_a_line_keeps_its_line_ending() {
    assert_eq!(
        text_after("#[o|]#ne\ntwo\nthree\n", "xcNEW<esc>"),
        "NEW\ntwo\nthree\n"
    );
    assert_eq!(
        text_after("#[o|]#ne\r\ntwo\r\n", "xcN<esc>"),
        "N\r\ntwo\r\n"
    );
}

#[test]
fn caret_and_dollar_match_at_every_line() {
    let mut ed = editor("#[f|]#oo1\nfoo2\nfoo3\n");
    feed(&mut ed, "%s^foo<ret>");
    assert_eq!(ed.selection().len(), 3);
    let mut ed = editor("#[a|]# b\nfoo\nbar foo\n");
    feed(&mut ed, "/^bar<ret>");
    assert_eq!(state(&ed), "a b\nfoo\n#[bar|]# foo\n");
}

#[test]
fn counts_repeat_join_paste_search_and_indent() {
    assert_eq!(text_after("#[a|]#\nb\nc\nd\ne\n", "4J"), "a b c d\ne\n");
    assert_eq!(
        text_after("#[o|]#ne\ntwo\n", "xy3p"),
        "one\none\none\none\ntwo\n"
    );
    assert_eq!(
        text_after("#[a|]#b\n", "2<gt>"),
        format!("{}ab\n", " ".repeat(8))
    );
    let mut ed = editor("#[a|]#1 a2 a3 a4\n");
    feed(&mut ed, "/a\\d<ret>3n");
    assert_eq!(state(&ed), "#[a1|]# a2 a3 a4\n");
}

#[test]
fn enter_in_a_crlf_file_types_crlf() {
    assert_eq!(
        text_after("#[o|]#ne\r\ntwo\r\n", "A<ret>new<esc>"),
        "one\r\nnew\r\ntwo\r\n"
    );
}

#[test]
fn a_message_shows_until_the_next_key() {
    let mut ed = editor("#[o|]#ne\n");
    feed(&mut ed, "p");
    assert_eq!(ed.current_message().unwrap().text, "nothing to paste");
    feed(&mut ed, "i");
    assert!(ed.current_message().is_none());
    assert_eq!(
        ed.last_message().unwrap().text,
        "nothing to paste",
        "kept for :messages"
    );
}

#[test]
fn closing_a_window_goes_back_to_the_one_you_came_from() {
    let mut ed = editor("#[a|]#\n");
    feed(&mut ed, ":vs<ret>:vs<ret>");
    let views = ed.layout.views();
    // focus the first window, open another from it, close that
    ed.focus = views[0];
    feed(&mut ed, ":vs<ret>");
    let came_from = views[0];
    assert_ne!(ed.focus, came_from);
    feed(&mut ed, ":q<ret>");
    assert_eq!(ed.focus, came_from);
}

#[test]
fn soft_wrap_scrolls_by_rows_so_the_cursor_shows() {
    let long = "word ".repeat(200); // 1000 columns: 25 rows at width 40
    let mut ed = editor(&format!("#[f|]#irst\n{long}\ntail 1\ntail 2\n"));
    ed.options.soft_wrap = true;
    feed(&mut ed, "ge");
    let view = ed.focus;
    let area = orbit_core::Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 10,
    };
    ed.ensure_cursor_visible(view, area);
    assert!(
        ed.views[&view].scroll.0 >= 2,
        "scroll {:?}",
        ed.views[&view].scroll
    );
    feed(&mut ed, "gg");
    ed.ensure_cursor_visible(view, area);
    assert_eq!(ed.views[&view].scroll.0, 0);
}

#[test]
fn search_in_select_mode_extends_the_selection() {
    let mut ed = editor("#[x|]# dog cat dog\n");
    feed(&mut ed, "v/dog<ret>");
    assert_eq!(state(&ed), "#[x dog|]# cat dog\n");
    feed(&mut ed, "n");
    assert_eq!(state(&ed), "#[x dog cat dog|]#\n");
    // normal mode still jumps
    let mut ed = editor("#[c|]#at dog cat\n");
    feed(&mut ed, "/dog<ret>");
    assert_eq!(state(&ed), "cat #[dog|]# cat\n");
}

#[test]
fn delete_and_yank_end_select_mode() {
    let mut ed = editor("#[a|]#bc\n");
    feed(&mut ed, "vly");
    assert_eq!(ed.mode, orbit_core::Mode::Normal);
    feed(&mut ed, "vd");
    assert_eq!(ed.mode, orbit_core::Mode::Normal);
}

#[test]
fn recalling_history_drops_the_old_completions() {
    let mut ed = editor("#[a|]#\nb\nc\n");
    feed(&mut ed, ":3<ret>:file.<tab><A-p>");
    let p = ed.prompt.as_ref().unwrap();
    assert_eq!(p.input, "3");
    assert!(p.matches.is_empty());
    feed(&mut ed, "<tab>");
    assert_eq!(
        ed.prompt.as_ref().unwrap().input,
        "3",
        "not the old list's next entry"
    );
}

#[test]
fn up_and_down_keep_the_screen_column() {
    // 漢 is two cells wide: after `ll` the cursor is at screen column 4
    let mut ed = editor("#[漢|]#漢漢x\nabcdefghi\n");
    feed(&mut ed, "llj");
    assert_eq!(state(&ed), "漢漢漢x\nabcd#[e|]#fghi\n");
    // a tab is four columns wide
    let mut ed = editor("\t#[x|]#\nabcdefgh\n");
    feed(&mut ed, "j");
    assert_eq!(state(&ed), "\tx\nabcd#[e|]#fgh\n");
    // the column survives a short line in between
    let mut ed = editor("abcde#[f|]#\nab\nabcdefgh\n");
    feed(&mut ed, "jj");
    assert_eq!(state(&ed), "abcdef\nab\nabcde#[f|]#gh\n");
}

#[test]
fn undo_puts_a_fold_back_where_it_was() {
    let text: String = (1..=20).map(|n| format!("line {n} text\n")).collect();
    let mut ed = editor(&format!("#[{}|]#{}", &text[..1], &text[1..]));
    feed(&mut ed, ":3<ret>xxxxxzf");
    assert_eq!(ed.buffer().fold_lines(), vec![(2, 6, true)]);
    feed(&mut ed, ":3<ret>xd");
    feed(&mut ed, "u");
    assert_eq!(
        ed.buffer().fold_lines(),
        vec![(2, 6, true)],
        "back on line 3"
    );
    feed(&mut ed, "U");
    feed(&mut ed, "u");
    assert_eq!(
        ed.buffer().fold_lines(),
        vec![(2, 6, true)],
        "after redo and undo again"
    );
}
