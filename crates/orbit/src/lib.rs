//! The Orbit application: wiring, the terminal loop, the JSON-RPC state
//! socket and `orbit ctl`.

pub mod adapter;
pub mod agent;
pub mod ai;
pub mod app;
pub mod cli;
pub mod clipboard;
pub mod ctl;
pub mod fsinfo;
pub mod git;
pub mod jobs;
pub mod keylog;
pub mod lsp;
pub mod mcp;
pub mod picker;
pub mod picture;
pub mod process;
pub mod recovery;
pub mod rpc;
pub mod run;
pub mod shell;
pub mod ssh;
pub mod terminal;
pub mod zoxide;

use std::path::Path;

/// Makes sure `dir` is private to this user: a real directory (not a
/// symlink), owned by us, closed to group and others. With `create`,
/// missing directories are made 0700 first. Guards the socket folder and
/// the crash-recovery folder, which may sit in a shared /tmp.
pub fn private_dir(dir: &Path, create: bool) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        if create {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
        }
        let meta = std::fs::symlink_metadata(dir)?;
        let deny = |why: &str| {
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("{}: {why}", dir.display()),
            ))
        };
        if !meta.file_type().is_dir() {
            return deny("not a directory (or a symlink)");
        }
        // SAFETY: getuid has no preconditions and cannot fail.
        if meta.uid() != unsafe { libc::getuid() } {
            return deny("owned by another user");
        }
        if meta.mode() & 0o077 != 0 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        if create {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::metadata(dir).map(|_| ())
    }
}

#[cfg(all(test, unix))]
mod tests {
    #[test]
    fn private_dir_rejects_symlinks_and_tightens_mode() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("orbit-priv-{}", std::process::id()));
        let d = base.join("a/b");
        super::private_dir(&d, true).unwrap();
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&d), 0o700);
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
        super::private_dir(&d, false).unwrap();
        assert_eq!(mode(&d), 0o700, "loose mode tightened");
        let link = base.join("link");
        std::os::unix::fs::symlink(&d, &link).unwrap();
        assert!(
            super::private_dir(&link, true).is_err(),
            "symlinked dir refused"
        );
        assert!(super::private_dir(&base.join("missing"), false).is_err());
        std::fs::remove_dir_all(&base).unwrap();
    }
}
