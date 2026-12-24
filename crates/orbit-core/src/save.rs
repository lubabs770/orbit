//! Atomic file writes: temp file in the same directory, fsync, rename.

use std::io::Write;
use std::path::Path;

use ropey::Rope;

/// `path` with symlinks and `..` resolved, in the plain form: on Windows
/// without the `\\?\` prefix `canonicalize` adds, where `/` stops being a
/// separator (so `dir + "/" + name` from Lua would break).
pub fn canonical(path: &Path) -> std::io::Result<std::path::PathBuf> {
    let p = std::fs::canonicalize(path)?;
    #[cfg(windows)]
    {
        let s = p.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            // not UNC (\\?\UNC\server\share): those need the long form
            if !rest.starts_with("UNC\\") {
                return Ok(std::path::PathBuf::from(rest));
            }
        }
    }
    Ok(p)
}

/// Follows symlinks, including one whose target doesn't exist yet.
fn resolve(path: &Path) -> std::path::PathBuf {
    if let Ok(p) = std::fs::canonicalize(path) {
        return p;
    }
    let mut p = path.to_path_buf();
    for _ in 0..40 {
        match std::fs::read_link(&p) {
            Ok(target) => {
                p = match p.parent() {
                    Some(dir) if target.is_relative() => dir.join(target),
                    _ => target,
                }
            }
            Err(_) => break,
        }
    }
    p
}

/// When the file at `path` was last changed, if it exists.
pub fn modified_time(path: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Refuses to replace a read-only file (the rename would ignore its mode).
pub fn check_writable(path: &Path) -> std::io::Result<()> {
    match std::fs::metadata(resolve(path)) {
        Ok(m) if m.permissions().readonly() => Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "the file is read-only (:w! to write it anyway)",
        )),
        _ => Ok(()),
    }
}

pub fn atomic_write(path: &Path, text: &Rope) -> std::io::Result<()> {
    // Write through symlinks (dotfile setups) instead of replacing them.
    let resolved = resolve(path);
    let path = resolved.as_path();
    let existing = std::fs::metadata(path).ok();
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{name}.orbit-tmp-{}", std::process::id()));
    let result = (|| {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            // An existing file's copy stays private until its permissions
            // are copied over; a new file gets the usual 0666 minus umask.
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(if existing.is_some() { 0o600 } else { 0o666 });
        }
        let _ = std::fs::remove_file(&tmp);
        let mut f = opts.open(&tmp)?;
        for chunk in text.chunks() {
            f.write_all(chunk.as_bytes())?;
        }
        if let Some(meta) = &existing {
            f.set_permissions(meta.permissions())?;
        }
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("orbit-save-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn atomic_write_replaces_without_leftovers() {
        let d = tmpdir("plain");
        let p = d.join("f.txt");
        std::fs::write(&p, "old").unwrap();
        atomic_write(&p, &Rope::from_str("new ✓ text")).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "new ✓ text");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_replaces_and_keeps_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmpdir("perm");
        let p = d.join("f.txt");
        std::fs::write(&p, "old").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o640)).unwrap();
        atomic_write(&p, &Rope::from_str("new text")).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "new text");
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o640
        );
        let leftovers = std::fs::read_dir(&d).unwrap().count();
        assert_eq!(leftovers, 1, "no temp file left behind");
    }

    #[cfg(unix)]
    #[test]
    fn save_through_symlink_keeps_link() {
        let d = tmpdir("link");
        let real = d.join("real.txt");
        let link = d.join("link.txt");
        std::fs::write(&real, "old").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        atomic_write(&link, &Rope::from_str("new")).unwrap();
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "new");
        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
    }

    #[cfg(unix)]
    #[test]
    fn readonly_dir_errors_and_leaves_original() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmpdir("ro");
        let p = d.join("f.txt");
        std::fs::write(&p, "keep").unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o500)).unwrap();
        let r = atomic_write(&p, &Rope::from_str("lost?"));
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        if r.is_ok() {
            // running as root: permissions don't apply; nothing to check
            return;
        }
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "keep");
    }
}
