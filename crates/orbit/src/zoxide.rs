//! zoxide: where Orbit takes a folder (`:cd`, `:e`), a name that isn't a
//! real path is looked up with `zoxide query`, and folders Orbit goes to
//! are added with `zoxide add`. Off with `zoxide = false` (and under
//! `--clean`), and a no-op when zoxide isn't installed.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// `ORBIT_ZOXIDE` names another binary (the tests use a fake one).
fn bin() -> Option<PathBuf> {
    let name = std::env::var("ORBIT_ZOXIDE").unwrap_or_else(|_| "zoxide".into());
    crate::lsp::which(&name)
}

/// zoxide's best match for `words`, if it's a folder.
pub fn query(words: &str) -> Option<PathBuf> {
    let out = Command::new(bin()?)
        .arg("query")
        .arg("--")
        .args(words.split_whitespace())
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let p = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    p.is_dir().then_some(p)
}

/// Tells zoxide Orbit went to `dir`, without waiting for it.
pub fn add(dir: &Path) {
    let Some(bin) = bin() else { return };
    let dir = dir.to_path_buf();
    std::thread::spawn(move || {
        let _ = Command::new(bin)
            .arg("add")
            .arg("--")
            .arg(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    });
}
