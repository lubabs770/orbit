//! Unsaved buffers survive a crash: the panic hook restores the terminal
//! and writes modified buffers to `<state>/orbit/recovery/`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Weak;

use orbit_core::Editor;

/// `$XDG_STATE_HOME/orbit/recovery`, `~/.local/state/...`,
/// `%LOCALAPPDATA%\orbit\recovery`.
pub fn recovery_dir() -> PathBuf {
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_STATE_HOME")
            .filter(|x| !x.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
    };
    match base {
        Some(b) => b.join("orbit").join("recovery"),
        // no home: a per-user folder in temp, checked by private_dir
        None => std::env::temp_dir().join(format!(
            "orbit-recovery-{}",
            std::env::var("USER")
                .or_else(|_| std::env::var("USERNAME"))
                .unwrap_or_default()
        )),
    }
}

/// `<file>.orbit-path`: the sidecar holding the buffer's original path.
fn sidecar(file: &Path) -> PathBuf {
    let mut s = file.as_os_str().to_owned();
    s.push(".orbit-path");
    PathBuf::from(s)
}

/// Creates `path` only if new, readable by this user alone.
fn write_private(path: &Path, data: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)?.write_all(data.as_bytes())
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Writes every modified buffer; returns how many were written.
pub fn write_recovery(ed: &Editor, dir: &Path) -> std::io::Result<usize> {
    crate::private_dir(dir, true)?;
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut n = 0;
    for b in ed.buffers.values().filter(|b| b.unsaved()) {
        let file = dir.join(format!("{ts}-{}-{}", b.id, sanitize(&b.name())));
        write_private(&file, &b.text.to_string())?;
        let original = b
            .path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        write_private(&sidecar(&file), &original)?;
        n += 1;
    }
    Ok(n)
}

/// Recovered files: (content file, original path if it had one).
pub fn list(dir: &Path) -> Vec<(PathBuf, Option<PathBuf>)> {
    // a folder someone else controls could plant content and target paths
    if crate::private_dir(dir, false).is_err() {
        return Vec::new();
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<_> = rd
        .flatten()
        .map(|e| e.path())
        // a sidecar is `<content>.orbit-path` next to its content file
        .filter(|p| {
            !p.to_str()
                .and_then(|s| s.strip_suffix(".orbit-path"))
                .is_some_and(|content| Path::new(content).is_file())
        })
        .map(|p| {
            let orig = std::fs::read_to_string(sidecar(&p))
                .ok()
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);
            (p, orig)
        })
        .collect();
    out.sort();
    out
}

/// Opens recovered buffers (marked modified, with their original paths).
pub fn recover(ed: &mut Editor, dir: &Path) -> usize {
    let items = list(dir);
    for (file, orig) in &items {
        if let Ok(text) = std::fs::read_to_string(file) {
            let id = ed.new_buffer(orbit_core::Rope::from_str(&text), orig.clone());
            if let Some(b) = ed.buffers.get_mut(&id) {
                b.modified = true;
            }
            ed.show_buffer(id);
        }
    }
    items.len()
}

pub fn clear(dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        r => r,
    }
}

thread_local! {
    static EDITOR: RefCell<Option<Weak<RefCell<Editor>>>> = const { RefCell::new(None) };
    /// Set once this panic's buffers were saved, so they're saved once.
    static SAVED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Installs a panic hook that restores the terminal first (`restore` must
/// not panic), then tries to save unsaved buffers. Call as early as
/// possible; attach the editor later with [`watch_editor`].
pub fn install_panic_hook(restore: fn()) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore();
        // Fails while the editor is borrowed (a panic inside a command);
        // `save_after_unwind` covers that case once the borrow is gone.
        let saved = EDITOR.try_with(|e| {
            let weak = e.try_borrow().ok()?.clone()?;
            let ed = weak.upgrade()?;
            let ed = ed.try_borrow().ok()?;
            write_recovery(&ed, &recovery_dir()).ok()
        });
        previous(info);
        if let Ok(Some(n)) = saved {
            let _ = SAVED.try_with(|s| s.set(true));
            report(n);
        }
    }));
}

pub fn watch_editor(editor: Weak<RefCell<Editor>>) {
    EDITOR.with(|e| *e.borrow_mut() = Some(editor));
}

/// After catching a panic: saves buffers unless the hook already did.
pub fn save_after_unwind(editor: &RefCell<Editor>) {
    if SAVED.with(|s| s.get()) {
        return;
    }
    if let Ok(ed) = editor.try_borrow() {
        if let Ok(n) = write_recovery(&ed, &recovery_dir()) {
            report(n);
        }
    }
}

fn report(n: usize) {
    if n > 0 {
        eprintln!(
            "orbit: saved {n} unsaved buffer(s) to {}; run :recover next time",
            recovery_dir().display()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_writes_modified_buffers() {
        let dir = std::env::temp_dir().join(format!("orbit-recovery-test-{}", std::process::id()));
        let _ = clear(&dir);
        let mut ed = orbit_core::testing::editor("#[a|]#bc");
        assert_eq!(
            write_recovery(&ed, &dir).unwrap(),
            0,
            "nothing modified yet"
        );
        ed.insert_text("X");
        let id = ed.new_buffer(
            orbit_core::Rope::from_str("saved"),
            Some(PathBuf::from("/tmp/x.txt")),
        );
        ed.buffers.get_mut(&id).unwrap().modified = true;
        assert_eq!(write_recovery(&ed, &dir).unwrap(), 2);
        let items = list(&dir);
        assert_eq!(items.len(), 2);
        assert!(items
            .iter()
            .any(|(_, o)| o.as_deref() == Some(Path::new("/tmp/x.txt"))));
        let mut fresh = Editor::new();
        assert_eq!(recover(&mut fresh, &dir), 2);
        assert!(fresh
            .buffers
            .values()
            .any(|b| b.text == "Xabc" && b.modified));
        clear(&dir).unwrap();
        assert!(list(&dir).is_empty());
    }

    #[test]
    fn panic_while_borrowed_still_saves_after_unwind() {
        let dir = recovery_dir();
        let before = list(&dir).len();
        let ed = std::rc::Rc::new(RefCell::new(orbit_core::testing::editor("#[a|]#")));
        ed.borrow_mut().insert_text("unsaved");
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _held = ed.borrow_mut();
            panic!("inside a command");
        }));
        assert!(r.is_err());
        save_after_unwind(&ed);
        let after = list(&dir);
        assert_eq!(after.len(), before + 1);
        // clean up only what this test wrote
        let newest = after
            .iter()
            .max_by_key(|(p, _)| std::fs::metadata(p).and_then(|m| m.modified()).ok())
            .unwrap();
        let _ = std::fs::remove_file(&newest.0);
        let _ = std::fs::remove_file(sidecar(&newest.0));
    }

    #[test]
    fn buffer_named_like_a_sidecar_keeps_its_text() {
        let dir = std::env::temp_dir().join(format!("orbit-rec-side-{}", std::process::id()));
        let mut ed = orbit_core::testing::editor("#[a|]#");
        ed.buffer_mut().path = Some(PathBuf::from("/x/notes.orbit-path"));
        ed.insert_text("unsaved");
        assert_eq!(write_recovery(&ed, &dir).unwrap(), 1);
        let items = list(&dir);
        assert_eq!(items.len(), 1);
        assert_eq!(std::fs::read_to_string(&items[0].0).unwrap(), "unsaveda");
        assert_eq!(
            items[0].1.as_deref(),
            Some(Path::new("/x/notes.orbit-path"))
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&items[0].0).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        clear(&dir).unwrap();
    }
}
