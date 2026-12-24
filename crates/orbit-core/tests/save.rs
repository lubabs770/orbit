//! Saving never loses text: other programs' changes, read-only files,
//! failed writes, symlinks, and one file under two names.
use orbit_core::testing::{editor, feed};
use std::path::PathBuf;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("orbit-savetest-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn last_message(ed: &orbit_core::Editor) -> String {
    ed.messages
        .last()
        .map(|m| m.text.clone())
        .unwrap_or_default()
}

#[test]
fn w_refuses_to_overwrite_changes_made_on_disk() {
    let d = dir("disk");
    let f = d.join("b.txt");
    std::fs::write(&f, "two\n").unwrap();
    let mut ed = editor("");
    ed.open(&f).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(&f, "two\nmore\n").unwrap();
    feed(&mut ed, "AY<esc>:w<ret>");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "two\nmore\n");
    assert!(
        last_message(&ed).contains("changed on disk"),
        "{}",
        last_message(&ed)
    );
    feed(&mut ed, ":w!<ret>");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "twoY\n");
    // our own save doesn't count as someone else's change
    feed(&mut ed, "AZ<esc>:w<ret>");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "twoYZ\n");
}

#[cfg(unix)]
#[test]
fn w_refuses_read_only_files_and_new_files_follow_the_umask() {
    use std::os::unix::fs::PermissionsExt;
    let d = dir("ro");
    let f = d.join("ro.txt");
    std::fs::write(&f, "keep\n").unwrap();
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o444)).unwrap();
    let mut ed = editor("");
    ed.open(&f).unwrap();
    feed(&mut ed, "iX<esc>:w<ret>");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "keep\n");
    assert!(last_message(&ed).contains("read-only"));

    let n = d.join("new.txt");
    feed(&mut ed, &format!(":w {}<ret>", n.display()));
    let mode = std::fs::metadata(&n).unwrap().permissions().mode() & 0o777;
    assert_ne!(mode, 0o600, "new files aren't private-only");
}

#[test]
fn a_failed_w_path_keeps_the_buffer_on_its_file() {
    let d = dir("fail");
    let f = d.join("b.txt");
    std::fs::write(&f, "two\n").unwrap();
    let mut ed = editor("");
    ed.open(&f).unwrap();
    let bad = d.join("nope").join("q.txt");
    feed(&mut ed, &format!("iX<esc>:w {}<ret>", bad.display()));
    assert_eq!(ed.buffer().path.as_deref(), Some(f.as_path()));
    feed(&mut ed, &format!(":w {}<ret>", d.display()));
    assert_eq!(ed.buffer().path.as_deref(), Some(f.as_path()));
    feed(&mut ed, ":w<ret>");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "Xtwo\n");
}

#[test]
fn the_same_file_by_another_path_is_the_same_buffer() {
    let d = dir("same");
    std::fs::create_dir_all(d.join("w")).unwrap();
    let f = d.join("w").join("a.txt");
    std::fs::write(&f, "one\n").unwrap();
    let mut ed = editor("");
    let a = ed.open(&f).unwrap();
    let b = ed
        .open(&d.join("w").join("..").join("w").join("a.txt"))
        .unwrap();
    assert_eq!(a, b);
}

#[cfg(unix)]
#[test]
fn saving_through_a_dangling_symlink_creates_its_target() {
    let d = dir("dangle");
    std::os::unix::fs::symlink("real.txt", d.join("dot.txt")).unwrap();
    let mut ed = editor("");
    ed.open(&d.join("dot.txt")).unwrap();
    feed(&mut ed, "ia<esc>:w<ret>");
    assert!(std::fs::symlink_metadata(d.join("dot.txt"))
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(std::fs::read_to_string(d.join("real.txt")).unwrap(), "a");
}

#[test]
fn w_to_another_existing_file_asks_for_a_bang() {
    let d = dir("exists");
    let (a, b) = (d.join("a.txt"), d.join("b.txt"));
    std::fs::write(&a, "aaa").unwrap();
    std::fs::write(&b, "IMPORTANT").unwrap();
    let mut ed = editor("");
    ed.open(&a).unwrap();
    feed(&mut ed, &format!(":w {}<ret>", b.display()));
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "IMPORTANT");
    feed(&mut ed, &format!(":w! {}<ret>", b.display()));
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "aaa");
}

#[cfg(unix)]
#[test]
fn opening_a_named_pipe_is_refused_instead_of_blocking() {
    let d = dir("fifo");
    let f = d.join("fifo");
    assert!(std::process::Command::new("mkfifo")
        .arg(&f)
        .status()
        .unwrap()
        .success());
    let mut ed = editor("");
    let err = ed.open(&f).unwrap_err();
    assert!(err.to_string().contains("not a regular file"));
}

#[test]
fn command_output_never_counts_as_unsaved() {
    let mut ed = editor("");
    let b = ed.new_buffer(orbit_core::Rope::from_str("x"), None);
    let buf = ed.buffers.get_mut(&b).unwrap();
    buf.kind = Some("output".into());
    buf.modified = true;
    assert!(!buf.unsaved());
}

#[test]
fn coming_back_to_a_buffer_resumes_where_the_cursor_was() {
    let d = dir("resume");
    let (a, b) = (d.join("a.txt"), d.join("b.txt"));
    std::fs::write(&a, "one\ntwo\nthree\n").unwrap();
    std::fs::write(&b, "bee\n").unwrap();
    let mut ed = editor("");
    ed.open(&a).unwrap();
    feed(&mut ed, "jj");
    let before = ed.selection().clone();
    ed.open(&b).unwrap();
    ed.open(&a).unwrap();
    assert_eq!(ed.selection(), &before);
    feed(&mut ed, ":bn<ret>:bn<ret>");
    assert_eq!(ed.selection(), &before);
}
