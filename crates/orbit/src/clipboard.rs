//! The system clipboard without extra crates: OSC 52 (works over SSH)
//! plus the platform's own tool when present.

use std::io::Write;
use std::process::{Command, Stdio};

/// Copy tools tried in order; the first that runs wins.
fn copy_tools() -> &'static [&'static [&'static str]] {
    if cfg!(target_os = "macos") {
        &[&["pbcopy"]]
    } else if cfg!(windows) {
        &[&["clip.exe"]]
    } else {
        &[
            &["wl-copy"],
            &["xclip", "-selection", "clipboard"],
            &["xsel", "--clipboard", "--input"],
        ]
    }
}

fn paste_tools() -> &'static [&'static [&'static str]] {
    if cfg!(target_os = "macos") {
        &[&["pbpaste"]]
    } else if cfg!(windows) {
        &[&[
            "powershell.exe",
            "-NoProfile",
            "-Command",
            "Get-Clipboard -Raw",
        ]]
    } else {
        &[
            &["wl-paste", "--no-newline"],
            &["xclip", "-selection", "clipboard", "-o"],
            &["xsel", "--clipboard", "--output"],
        ]
    }
}

/// OSC 52 "set clipboard" sequence for `text`.
pub fn osc52(text: &str) -> String {
    format!("\x1b]52;c;{}\x07", base64(text.as_bytes()))
}

pub fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                out.push(T[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// In an SSH session: the clipboard tools here belong to the remote
/// machine, not the one you sit at.
pub fn over_ssh() -> bool {
    std::env::var_os("SSH_CONNECTION").is_some() || std::env::var_os("SSH_TTY").is_some()
}

thread_local! {
    /// What Orbit last copied over SSH, for `paste()`: the remote clipboard
    /// never sees it, and your own can't be read back.
    static LAST_COPY: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

fn write_osc52_now(text: &str) -> Result<&'static str, String> {
    let mut out = std::io::stdout();
    out.write_all(osc52(text).as_bytes())
        .map_err(|e| e.to_string())?;
    out.flush().map_err(|e| e.to_string())?;
    Ok("terminal (OSC 52)")
}

/// Copies `text`. Returns which method worked. Over SSH the terminal
/// (OSC 52) goes first, so it reaches your machine's clipboard.
pub fn copy(text: &str, write_osc52: bool) -> Result<&'static str, String> {
    copy_with(text, write_osc52, over_ssh())
}

fn copy_with(text: &str, write_osc52: bool, ssh: bool) -> Result<&'static str, String> {
    if ssh {
        LAST_COPY.with(|l| *l.borrow_mut() = Some(text.to_string()));
        if write_osc52 {
            return write_osc52_now(text);
        }
        return Ok("orbit only (over SSH; OSC 52 off)");
    }
    for tool in copy_tools() {
        let child = Command::new(tool[0])
            .args(&tool[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut child) = child {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            if child.wait().is_ok_and(|s| s.success()) {
                return Ok(tool[0]);
            }
        }
    }
    if write_osc52 {
        return write_osc52_now(text);
    }
    Err("no clipboard tool found".into())
}

/// Over SSH: what Orbit last copied (your own clipboard comes in through
/// the terminal's paste, Cmd-V / Ctrl-Shift-V).
pub fn paste() -> Result<String, String> {
    if over_ssh() {
        return LAST_COPY
            .with(|l| l.borrow().clone())
            .ok_or_else(|| "over SSH: paste with your terminal (Cmd-V / Ctrl-Shift-V)".into());
    }
    for tool in paste_tools() {
        if let Ok(out) = Command::new(tool[0])
            .args(&tool[1..])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
        {
            if out.status.success() {
                let mut s = String::from_utf8_lossy(&out.stdout).into_owned();
                if cfg!(windows) && s.ends_with("\r\n") {
                    s.truncate(s.len() - 2);
                }
                return Ok(s);
            }
        }
    }
    Err("no clipboard tool found (install wl-clipboard or xclip)".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn over_ssh_copy_skips_the_remote_tools() {
        // write_osc52 false: tests never write escape codes
        assert_eq!(
            copy_with("hi", false, true).unwrap(),
            "orbit only (over SSH; OSC 52 off)"
        );
        assert_eq!(
            LAST_COPY.with(|l| l.borrow().clone()).as_deref(),
            Some("hi")
        );
    }

    #[test]
    fn base64_matches_rfc4648() {
        for (i, o) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(i.as_bytes()), o);
        }
        assert_eq!(osc52("hi"), "\x1b]52;c;aGk=\x07");
    }
}
