//! M4b: editable listings, the folder adapter and git branches, through
//! the real keymap.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use orbit::app::{default_runtime_dir, App, AppOptions};
use orbit_core::Key;

fn app() -> App {
    let a = App::new(AppOptions {
        clean: true,
        config_dir: None,
        runtime_dir: default_runtime_dir(),
        palette: None,
    })
    .unwrap();
    // tests never touch the real trash
    a.rt.exec(
        "orbit.fs.trash = function(p) assert(os.remove(p)) end",
        "=t",
    )
    .unwrap();
    a
}

fn feed(app: &App, keys: &str) {
    for k in Key::parse_seq(keys).unwrap() {
        app.handle_key(k);
    }
}

fn text(app: &App) -> String {
    app.rt.editor.borrow().text().to_string()
}

fn msg(app: &App) -> String {
    let ed = app.rt.editor.borrow();
    ed.last_message()
        .map(|m| m.text.clone())
        .unwrap_or_default()
}

fn temp() -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let d = std::env::temp_dir().join(format!(
        "orbit-adapter-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("sub")).unwrap();
    std::fs::write(d.join("a.txt"), "A").unwrap();
    std::fs::write(d.join("b.txt"), "B").unwrap();
    orbit_core::save::canonical(&d).unwrap()
}

fn open_dir(app: &App, d: &Path) {
    app.open_files(&[d.to_path_buf()]);
}

#[test]
fn a_folder_opens_as_an_editable_listing() {
    let (a, d) = (app(), temp());
    open_dir(&a, &d);
    assert_eq!(text(&a), "sub/\na.txt\nb.txt\n");
    let ed = a.rt.editor.borrow();
    assert_eq!(ed.buffer().kind.as_deref(), Some("adapter"));
    assert_eq!(ed.buffer().name(), format!("{}/", d.display()));
    assert_eq!(ed.buffer().cwd.as_deref(), Some(d.as_path()));
}

#[test]
fn rename_and_move_by_editing() {
    let (a, d) = (app(), temp());
    open_dir(&a, &d);
    feed(&a, "jA2<esc>jghisub/<esc>:w<ret>");
    assert!(d.join("a.txt2").is_file(), "{}", msg(&a));
    assert_eq!(std::fs::read_to_string(d.join("sub/b.txt")).unwrap(), "B");
    assert!(!d.join("b.txt").exists());
    assert_eq!(text(&a), "sub/\na.txt2\n", "listed again");
    assert!(!a.rt.editor.borrow().buffer().modified);
}

#[test]
fn delete_asks_first_and_no_keeps_the_edits() {
    let (a, d) = (app(), temp());
    open_dir(&a, &d);
    feed(&a, "jjxd:w<ret>");
    let label = a.rt.editor.borrow().prompt.as_ref().unwrap().label.clone();
    assert_eq!(label, "rename 0, delete 1, create 0: apply? (y/n)");
    feed(&a, "n<ret>");
    assert!(d.join("b.txt").exists());
    assert_eq!(text(&a), "sub/\na.txt\n", "edits kept");
    feed(&a, ":w<ret>y<ret>");
    assert!(!d.join("b.txt").exists(), "{}", msg(&a));
    assert_eq!(text(&a), "sub/\na.txt\n");
}

#[test]
fn new_lines_create_files_and_folders() {
    let (a, d) = (app(), temp());
    open_dir(&a, &d);
    feed(&a, "geonew.md<ret>deep/er/<esc>:w<ret>");
    assert!(d.join("new.md").is_file(), "{}", msg(&a));
    assert!(d.join("deep/er").is_dir());
    assert!(text(&a).starts_with("deep/\nsub/\n"));
}

#[test]
fn renaming_onto_an_existing_name_fails_safely() {
    let (a, d) = (app(), temp());
    open_dir(&a, &d);
    feed(&a, "jghrb");
    assert_eq!(text(&a), "sub/\nb.txt\nb.txt\n");
    feed(&a, ":w<ret>");
    assert!(msg(&a).contains("already exists"), "{}", msg(&a));
    assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap(), "A");
    assert_eq!(
        text(&a),
        "sub/\nb.txt\nb.txt\n",
        "your edits are kept to fix"
    );
    feed(&a, "u");
    assert_eq!(text(&a), "sub/\na.txt\nb.txt\n");
}

#[test]
fn enter_opens_and_minus_goes_up() {
    let (a, d) = (app(), temp());
    std::fs::write(d.join("sub/inner.txt"), "in").unwrap();
    open_dir(&a, &d);
    feed(&a, "<ret>");
    assert_eq!(text(&a), "inner.txt\n");
    feed(&a, "<ret>");
    assert_eq!(text(&a), "in");
    feed(&a, "-");
    assert_eq!(text(&a), "inner.txt\n", "- from a file opens its folder");
    feed(&a, "-");
    assert_eq!(text(&a), "sub/\na.txt\nb.txt\n");
    let ed = a.rt.editor.borrow();
    let line = ed.text().char_to_line(ed.selection().primary().head);
    assert_eq!(line, 0, "the cursor is on the folder we came from");
}

#[test]
fn quit_protects_unapplied_edits() {
    let (a, d) = (app(), temp());
    open_dir(&a, &d);
    feed(&a, "jA2<esc>:q<ret>");
    assert!(!a.rt.editor.borrow().should_quit);
    assert!(msg(&a).contains("unsaved"), "{}", msg(&a));
}

#[test]
fn a_custom_adapter_from_lua() {
    let a = app();
    a.rt.exec(
        r#"
            _G.items = { "one", "two" }
            _G.got = nil
            orbit.adapter.define("words", {
              list = function(ctx) ctx.title = "*words*"; return _G.items end,
              apply = function(ctx, ch)
                _G.got = ch
                _G.items = { "uno", "two", "three" }
              end,
              keys = { ["<ret>"] = function(ctx) orbit.message("item " .. ctx.item.id) end },
            })
            orbit.adapter.open("words")
            "#,
        "=t",
    )
    .unwrap();
    assert_eq!(text(&a), "one\ntwo\n");
    assert_eq!(a.rt.editor.borrow().buffer().name(), "*words*");
    feed(&a, "jA!<esc><ret>");
    assert_eq!(msg(&a), "item two");
    feed(&a, "kghvglcuno<esc>");
    feed(&a, "geothree<esc>:w<ret>");
    let renamed: String = a
        .rt
        .lua
        .load("return _G.got.renamed[1].id .. '>' .. _G.got.renamed[1].text .. ' ' .. _G.got.added[1]")
        .eval()
        .unwrap();
    assert!(
        renamed.starts_with("one>uno") || renamed.starts_with("two>two!"),
        "{renamed}"
    );
    assert_eq!(text(&a), "uno\ntwo\nthree\n");
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Tess")
        .env("GIT_AUTHOR_EMAIL", "tess@example.invalid")
        .env("GIT_COMMITTER_NAME", "Tess")
        .env("GIT_COMMITTER_EMAIL", "tess@example.invalid")
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn git_branches_rename_delete_create_switch() {
    let (a, d) = (app(), temp());
    git(&d, &["init", "-q", "-b", "main"]);
    git(&d, &["add", "."]);
    git(&d, &["commit", "-q", "-m", "one"]);
    git(&d, &["branch", "feature"]);
    git(&d, &["branch", "old"]);
    open_dir(&a, &d);
    feed(&a, ":branches<ret>");
    assert_eq!(text(&a), "feature\nmain\nold\n", "{}", msg(&a));
    assert!(a.rt.editor.borrow().buffer().name().contains("(on main)"));
    // rename feature, delete old, add fresh
    feed(&a, "A-x<esc>jjxdgeofresh<esc>:w<ret>y<ret>");
    let branches = git(&d, &["branch", "--format=%(refname:short)"]);
    assert_eq!(branches, "feature-x\nfresh\nmain\n", "{}", msg(&a));
    assert_eq!(text(&a), "feature-x\nfresh\nmain\n");
    feed(&a, "gg<ret>");
    assert_eq!(git(&d, &["branch", "--show-current"]), "feature-x\n");
}

#[test]
fn the_git_tags_example_works() {
    let (a, d) = (app(), temp());
    git(&d, &["init", "-q", "-b", "main"]);
    git(&d, &["add", "."]);
    git(&d, &["commit", "-q", "-m", "one"]);
    git(&d, &["tag", "v1"]);
    let example = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/git-tags.lua");
    a.rt.exec_file(&example).unwrap();
    open_dir(&a, &d);
    feed(&a, ":git.tags<ret>");
    assert_eq!(text(&a), "v1\n", "{}", msg(&a));
    feed(&a, "A.0<esc>ov2<esc>:w<ret>");
    assert_eq!(git(&d, &["tag", "--list"]), "v1.0\nv2\n", "{}", msg(&a));
}

#[test]
fn moving_a_line_keeps_the_file() {
    let (a, d) = (app(), temp());
    open_dir(&a, &d);
    feed(&a, "jxdp:w<ret>");
    assert!(a.rt.editor.borrow().prompt.is_none(), "nothing to confirm");
    assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap(), "A");
}

#[test]
fn a_stale_answer_is_refused() {
    let (a, d) = (app(), temp());
    open_dir(&a, &d);
    feed(&a, "jxd:w<ret><esc>u:adapter.confirm y<ret>");
    assert!(d.join("a.txt").exists());
    assert!(msg(&a).contains("changed since"), "{}", msg(&a));
}

#[test]
fn wq_quits_only_after_yes() {
    let (a, d) = (app(), temp());
    open_dir(&a, &d);
    feed(&a, "jxd:wq<ret>");
    assert!(!a.rt.editor.borrow().should_quit);
    feed(&a, "y<ret>");
    assert!(!d.join("a.txt").exists());
    assert!(a.rt.editor.borrow().should_quit);
}

#[test]
fn case_only_rename_and_enter_on_an_edited_line() {
    let (a, d) = (app(), temp());
    open_dir(&a, &d);
    feed(&a, "jA2<esc><ret>");
    assert_eq!(text(&a), "A", "opens the listed a.txt, not a.txt2");
    // back in the folder, the unapplied `2` is still there: undo it
    feed(&a, "-ughrA:w<ret>");
    let names: Vec<_> = std::fs::read_dir(&d)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert!(
        names.contains(&"A.txt".to_string()),
        "{names:?} {}",
        msg(&a)
    );
}

#[test]
fn coming_back_to_a_folder_keeps_edits_not_yet_applied() {
    let (a, d) = (app(), temp());
    open_dir(&a, &d);
    feed(&a, "jA.renamed<esc>");
    let edited = text(&a);
    feed(&a, "-");
    open_dir(&a, &d);
    assert_eq!(text(&a), edited);
}

fn details(app: &App) -> Vec<Vec<String>> {
    let ed = app.rt.editor.borrow();
    let mut d: Vec<_> = ed
        .buffer()
        .line_details
        .iter()
        .map(|(_, c)| c.clone())
        .collect();
    d.sort();
    d
}

#[test]
fn details_sit_beside_the_names_and_paren_toggles_them() {
    let (a, d) = (app(), temp());
    open_dir(&a, &d);
    assert_eq!(text(&a), "sub/\na.txt\nb.txt\n", "names only in the text");
    let det = details(&a);
    assert_eq!(det.len(), 3);
    #[cfg(unix)]
    assert!(det.iter().any(|c| c[0].starts_with("-rw")), "{det:?}");
    assert_eq!(det[0].len(), 5, "perms, owner, size, created, modified");
    // drawn dimmed before the name, never typed into the buffer
    let row = |w: u16| {
        let mut buf = orbit_tui::ratatui::buffer::Buffer::empty(
            orbit_tui::ratatui::layout::Rect::new(0, 0, w, 8),
        );
        let ed = a.rt.editor.borrow();
        let f = orbit_tui::Frame {
            editor: &ed,
            statusline: (vec![], vec![]),
            which_key: None,
            picker: None,
            trail: None,
            now: std::time::Instant::now(),
        };
        let area = buf.area;
        orbit_tui::draw(&mut buf, area, &f);
        (0..w)
            .map(|x| buf[(x, 1)].symbol().to_string())
            .collect::<String>()
    };
    // Windows has no Unix permissions: that column is blank there
    #[cfg(unix)]
    {
        let wide = row(100);
        let (perm, name) = (wide.find("rw"), wide.find("a.txt"));
        assert!(perm.is_some() && perm < name, "{wide}");
    }
    // a narrow window drops columns from the left before squeezing names
    let narrow = row(36);
    assert!(
        narrow.contains("a.txt") && !narrow.contains("rw"),
        "{narrow}"
    );
    // ( hides them, ( brings them back, the cursor stays on its item
    feed(&a, "j(");
    assert!(details(&a).is_empty());
    assert_eq!(text(&a), "sub/\na.txt\nb.txt\n");
    feed(&a, "(");
    assert_eq!(details(&a).len(), 3);
    feed(&a, "A2<esc>:w<ret>");
    assert!(
        d.join("a.txt2").is_file(),
        "rename still works: {}",
        msg(&a)
    );
}

#[test]
fn columns_are_chosen_in_lua() {
    let (a, d) = (app(), temp());
    a.rt.exec(
        r#"orbit.dired.columns = { "size", function(e) return e.dir and "D" or "F" end }"#,
        "=t",
    )
    .unwrap();
    open_dir(&a, &d);
    let det = details(&a);
    assert!(
        det.contains(&vec!["-".to_string(), "D".to_string()]),
        "{det:?}"
    );
    assert!(
        det.contains(&vec!["    1".to_string(), "F".to_string()]),
        "{det:?}"
    );
}

/// Only Orbit's own preview window: the desktop ones open real windows.
fn in_orbit_previews_only(a: &App) {
    a.rt.exec(
        "orbit.dired.previewers = { orbit.dired.previewers[#orbit.dired.previewers] }",
        "=test",
    )
    .unwrap();
}

#[test]
fn space_space_previews_a_file_in_a_window_and_esc_closes_it() {
    let (a, d) = (app(), temp());
    std::fs::write(d.join("a.txt"), "first line\nsecond\n").unwrap();
    open_dir(&a, &d);
    in_orbit_previews_only(&a);
    let listing = a.rt.editor.borrow().focus;
    let buffers = a.rt.editor.borrow().buffers.len();
    feed(&a, "j<space><space>");
    {
        let ed = a.rt.editor.borrow();
        assert_eq!(ed.buffer().kind.as_deref(), Some("preview"), "{}", msg(&a));
        assert_eq!(ed.text().to_string(), "first line\nsecond\n");
        assert!(!ed.layout.tiled_views().contains(&ed.focus), "in a float");
        assert!(!ed.buffer().unsaved(), "nothing for :q to ask about");
    }
    feed(&a, "<esc>");
    let ed = a.rt.editor.borrow();
    assert_eq!(ed.focus, listing, "back in the folder");
    assert_eq!(ed.buffers.len(), buffers, "the preview buffer is gone");
}

#[test]
fn previewing_a_folder_lists_it_and_space_space_again_closes() {
    let (a, d) = (app(), temp());
    std::fs::write(d.join("sub/inner.rs"), "fn main() {}\n").unwrap();
    open_dir(&a, &d);
    in_orbit_previews_only(&a);
    feed(&a, "<space><space>");
    assert_eq!(text(&a), "inner.rs\n");
    feed(&a, "<space><space>");
    assert_eq!(
        a.rt.editor.borrow().buffer().kind.as_deref(),
        Some("adapter")
    );
}

#[test]
fn preview_gets_every_selected_line_primary_first() {
    let (a, d) = (app(), temp());
    open_dir(&a, &d);
    a.rt.exec(
        "orbit.dired.previewers = { { available = function() return true end, \
           run = function(p) seen = p return true end } }",
        "=test",
    )
    .unwrap();
    feed(&a, "jxx<space><space>"); // a.txt and b.txt
    let seen: Vec<String> = a.rt.lua.load("seen").eval().unwrap();
    // compared as paths: Windows takes `dir/a.txt` as well as `dir\a.txt`
    let seen: Vec<PathBuf> = seen.iter().map(PathBuf::from).collect();
    assert_eq!(seen, vec![d.join("a.txt"), d.join("b.txt")]);
}

#[test]
fn preview_outside_a_folder_says_where_it_works() {
    let a = app();
    feed(&a, "<space><space>");
    assert!(msg(&a).contains("folder listing"), "{}", msg(&a));
}
