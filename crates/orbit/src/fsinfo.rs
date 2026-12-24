//! File details for folder listings: `ls -l` style permissions and owner
//! names (Unix only; other systems show blanks).

/// `drwxr-xr-x` from a Unix mode (`l` for a symlink).
#[cfg(unix)]
pub fn mode_string(mode: u32, link: bool) -> String {
    let kind = if link {
        'l'
    } else if mode & 0o170000 == 0o040000 {
        'd'
    } else {
        '-'
    };
    let mut s = String::with_capacity(10);
    s.push(kind);
    for shift in [6, 3, 0] {
        let bits = (mode >> shift) & 7;
        s.push(if bits & 4 != 0 { 'r' } else { '-' });
        s.push(if bits & 2 != 0 { 'w' } else { '-' });
        s.push(if bits & 1 != 0 { 'x' } else { '-' });
    }
    s
}

/// The user name for `uid`, or the number when there is none.
#[cfg(unix)]
pub fn user_name(uid: u32) -> String {
    let mut buf = vec![0 as libc::c_char; 4096];
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut out: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: getpwuid_r writes into our buffers; `out` is null or `&pw`.
    let ok = unsafe { libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr(), buf.len(), &mut out) };
    if ok != 0 || out.is_null() {
        return uid.to_string();
    }
    // SAFETY: pw_name points into `buf`, NUL-terminated.
    unsafe { std::ffi::CStr::from_ptr(pw.pw_name) }
        .to_string_lossy()
        .into_owned()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn modes_read_like_ls() {
        assert_eq!(mode_string(0o100644, false), "-rw-r--r--");
        assert_eq!(mode_string(0o040755, false), "drwxr-xr-x");
        assert_eq!(mode_string(0o120777, true), "lrwxrwxrwx");
    }

    #[test]
    fn our_own_uid_has_a_name() {
        let me = unsafe { libc::getuid() };
        assert!(!user_name(me).is_empty());
    }
}
