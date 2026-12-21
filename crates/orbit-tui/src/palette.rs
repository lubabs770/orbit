//! Asks the terminal for its 16 colours and fg/bg (OSC 4/10/11).

use std::time::Duration;

use orbit_core::theme::TermPalette;

/// Parses replies like `ESC]4;1;rgb:cccc/0000/0000 BEL` and
/// `ESC]11;rgb:1e1e/1e1e/1e1e ESC\`. Needs fg, bg and all 16 colours.
pub fn parse(bytes: &[u8]) -> Option<TermPalette> {
    let s = String::from_utf8_lossy(bytes);
    let mut colors: [Option<(u8, u8, u8)>; 16] = [None; 16];
    let (mut fg, mut bg) = (None, None);
    for part in s.split("\x1b]").skip(1) {
        let body = part.split(['\x07', '\x1b']).next().unwrap_or("");
        let mut fields = body.split(';');
        let kind = fields.next().unwrap_or("");
        match kind {
            "4" => {
                let idx: usize = fields.next()?.parse().ok()?;
                if let (Some(c), true) = (fields.next().and_then(rgb), idx < 16) {
                    colors[idx] = Some(c);
                }
            }
            "10" => fg = fields.next().and_then(rgb),
            "11" => bg = fields.next().and_then(rgb),
            _ => {}
        }
    }
    let mut out = [(0, 0, 0); 16];
    for (o, c) in out.iter_mut().zip(colors) {
        *o = c?;
    }
    Some(TermPalette {
        colors: out,
        fg: fg?,
        bg: bg?,
    })
}

fn rgb(s: &str) -> Option<(u8, u8, u8)> {
    let s = s.strip_prefix("rgb:")?;
    let mut it = s.split('/').map(|h| {
        let h = h.get(..4).unwrap_or(h);
        let v = u32::from_str_radix(h, 16).ok()?;
        let max = (1u32 << (4 * h.len().min(4))) - 1;
        Some((v * 255 / max.max(1)) as u8)
    });
    Some((it.next()??, it.next()??, it.next()??))
}

/// Queries the controlling terminal. Call with raw mode on and before any
/// thread reads input. Waits for the terminal's DA1 reply (at most 1 s, or
/// `timeout` if longer). Returns `None` on Windows or when the terminal
/// doesn't report its colours.
pub fn query(timeout: Duration) -> Option<TermPalette> {
    #[cfg(unix)]
    {
        unix::query(timeout)
    }
    #[cfg(not(unix))]
    {
        let _ = timeout;
        None
    }
}

#[cfg(unix)]
mod unix {
    use std::io::{Read, Write};
    use std::os::unix::fs::OpenOptionsExt;
    use std::time::{Duration, Instant};

    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    const O_NONBLOCK: i32 = 0x0004;
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    )))]
    const O_NONBLOCK: i32 = 0o4000;

    pub fn query(timeout: Duration) -> Option<super::TermPalette> {
        let mut tty = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(O_NONBLOCK)
            .open("/dev/tty")
            .ok()?;
        let mut q = String::new();
        for i in 0..16 {
            q.push_str(&format!("\x1b]4;{i};?\x07"));
        }
        // DA1 last: every terminal answers it, so it marks the end.
        q.push_str("\x1b]10;?\x07\x1b]11;?\x07\x1b[c");
        tty.write_all(q.as_bytes()).ok()?;
        tty.flush().ok()?;
        // Stop at the DA1 reply, which ends every answer. Waiting for it
        // (rather than stopping at `timeout`) keeps slow replies over SSH
        // from arriving later as keystrokes. `timeout` is the floor.
        let deadline = Instant::now() + timeout.max(Duration::from_secs(1));
        let mut got = Vec::new();
        let mut buf = [0u8; 1024];
        while Instant::now() < deadline {
            match tty.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    got.extend_from_slice(&buf[..n]);
                    if da1_seen(&got) {
                        break;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2))
                }
                Err(_) => break,
            }
        }
        super::parse(&got)
    }

    fn da1_seen(b: &[u8]) -> bool {
        b.windows(3).any(|w| w == b"\x1b[?") && b.last() == Some(&b'c')
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_osc_response() {
        let mut s = String::new();
        for i in 0..16 {
            s.push_str(&format!("\x1b]4;{i};rgb:{i:02x}{i:02x}/0000/ffff\x07"));
        }
        s.push_str("\x1b]10;rgb:cccc/cccc/cccc\x1b\\\x1b]11;rgb:1e/1e/1e\x07\x1b[?62;22c");
        let p = parse(s.as_bytes()).unwrap();
        assert_eq!(p.colors[1], (1, 0, 255));
        assert_eq!(p.colors[15], (15, 0, 255));
        assert_eq!(p.fg, (0xcc, 0xcc, 0xcc));
        assert_eq!(p.bg, (0x1e, 0x1e, 0x1e));
        assert!(
            parse(b"\x1b]11;rgb:0/0/0\x07\x1b[?62c").is_none(),
            "missing colours"
        );
    }

    #[test]
    fn overlong_components_do_not_overflow() {
        assert_eq!(rgb("rgb:ffffffffff/0/0"), Some((255, 0, 0)));
    }
}
