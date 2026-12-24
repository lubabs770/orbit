//! Files that aren't text open as a short description instead of failing
//! (a picture's format, size in pixels and on disk), ending in a line that
//! opens the file in your viewer: run it with `<A-!>`.

use std::io::Read;
use std::path::Path;

/// What to show for `path`, or `None` if it looks like text.
pub fn describe(path: &Path) -> Option<String> {
    describe_as(path, true)
}

/// What to show for `path`, a file already known not to be text (its
/// first bad byte may be past the part `describe` looks at).
pub fn describe_anyway(path: &Path) -> Option<String> {
    describe_as(path, false)
}

fn describe_as(path: &Path, check: bool) -> Option<String> {
    let mut head = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(64 * 1024)
        .read_to_end(&mut head)
        .ok()?;
    match std::str::from_utf8(&head) {
        _ if !check => {}
        Ok(_) => return None,
        // cut off mid-character at the end of what was read: still text
        Err(e) if e.error_len().is_none() => return None,
        Err(_) => {}
    }
    let name = path.file_name()?.to_string_lossy();
    let bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let what = match picture(&head) {
        Some((format, Some((w, h)))) => format!("{format} picture, {w} × {h}"),
        Some((format, None)) => format!("{format} picture"),
        None => "not text".to_string(),
    };
    Some(format!(
        "{name}: {what}, {}\n\n\
         Orbit doesn't draw pictures yet. To open it in your viewer, run\n\
         the line below with <A-!>:\n\n{}\n",
        size(bytes),
        opener(path)
    ))
}

/// The format and, when the header gives it, the size in pixels.
fn picture(b: &[u8]) -> Option<(&'static str, Option<(u32, u32)>)> {
    let be16 = |i: usize| Some(u16::from_be_bytes(b.get(i..i + 2)?.try_into().ok()?) as u32);
    let le16 = |i: usize| Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?) as u32);
    let be32 = |i: usize| Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?));
    let le32 =
        |i: usize| Some(i32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?).unsigned_abs());
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(("PNG", be32(16).zip(be32(20))));
    }
    if b.starts_with(b"GIF8") {
        return Some(("GIF", le16(6).zip(le16(8))));
    }
    if b.starts_with(b"BM") {
        return Some(("BMP", le32(18).zip(le32(22))));
    }
    if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") {
        return Some(("WebP", None));
    }
    if b.starts_with(b"\xff\xd8") {
        // walk the markers to the frame header (SOFn), which has the size
        let mut i = 2;
        while b.get(i) == Some(&0xff) {
            let m = *b.get(i + 1)?;
            if matches!(m, 0xc0..=0xcf) && !matches!(m, 0xc4 | 0xc8 | 0xcc) {
                return Some(("JPEG", be16(i + 7).zip(be16(i + 5))));
            }
            i += 2 + be16(i + 2)? as usize;
        }
        return Some(("JPEG", None));
    }
    None
}

fn size(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1 << 20) as f64),
        b if b >= 1 << 10 => format!("{:.0} KB", b as f64 / (1 << 10) as f64),
        b => format!("{b} bytes"),
    }
}

/// The shell line that opens `path` with the system's default app.
fn opener(path: &Path) -> String {
    let p = path.display().to_string();
    if cfg!(windows) {
        format!("start \"\" \"{p}\"")
    } else {
        let cmd = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        format!("{cmd} '{}'", p.replace('\'', r"'\''"))
    }
}
