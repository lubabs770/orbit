//! `orbit ssh HOST [PATH]`: Orbit running on another machine, over your
//! own `ssh`. Shell, git, language servers and `:term` are all the host's.
//! Installs Orbit there if it's missing (asking first) and brings your
//! config along when the host has none.

use std::path::Path;
use std::process::Command;

pub const USAGE: &str =
    "usage: orbit ssh HOST [PATH]   (HOST as ssh takes it: name, user@name, an ssh config alias)";

const INSTALL: &str = "https://orbit-editor.pages.dev/install.sh";
/// Bigger configs (themes, plugins) are left behind: copy them yourself.
const MAX_CONFIG: usize = 256 * 1024;

/// Runs `orbit ssh ARGS`; returns the process exit code.
pub fn main(args: &[String]) -> i32 {
    let (host, path) = match parse(args) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    let config = crate::app::default_config_dir().and_then(|c| pack(&c));
    let script = remote_script(env!("CARGO_PKG_VERSION"), config.as_deref(), path);
    // `--`: nothing after it is read as an ssh option
    match Command::new("ssh")
        .args(["-t", "--", host, &format!("sh -c {}", quote(&script))])
        .status()
    {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("orbit ssh: couldn't run ssh: {e}");
            1
        }
    }
}

fn parse(args: &[String]) -> Result<(&str, Option<&str>), String> {
    match args {
        [h, ..] if h == "--help" || h == "-h" => Err(USAGE.into()),
        [h, rest @ ..] if rest.len() <= 1 => {
            if h.is_empty() || h.starts_with('-') {
                return Err(format!("orbit ssh: not a host: {h:?}\n{USAGE}"));
            }
            Ok((h, rest.first().map(String::as_str)))
        }
        _ => Err(USAGE.into()),
    }
}

/// `s` as one word for a POSIX shell.
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The config folder as base64 of a .tar.gz, if it exists and is small.
fn pack(dir: &Path) -> Option<String> {
    if !dir.is_dir() {
        return None;
    }
    let out = Command::new("tar")
        .args(["-czf", "-", "-C"])
        .arg(dir)
        .arg(".")
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let b = crate::clipboard::base64(&out.stdout);
    (b.len() <= MAX_CONFIG).then_some(b)
}

/// The `sh` script run on the host: find or install orbit, copy the
/// config if the host has none, then open `path`.
fn remote_script(version: &str, config: Option<&str>, path: Option<&str>) -> String {
    let mut s = format!(
        r#"o=$(command -v orbit 2>/dev/null || true)
[ -z "$o" ] && [ -x "$HOME/.local/bin/orbit" ] && o=$HOME/.local/bin/orbit
if [ -z "$o" ]; then
  printf 'Orbit is not on %s. Install it to ~/.local? [y/N] ' "$(hostname)"
  read -r a
  case "$a" in y|Y|yes) ;; *) echo "Nothing installed."; exit 1 ;; esac
  curl -fsSL {INSTALL} | sh || exit 1
  o=$HOME/.local/bin/orbit
fi
r=$("$o" --version 2>/dev/null); r=${{r#orbit }}
if [ "$r" != {v} ]; then echo "Note: orbit $r here, {version} on your machine."; sleep 2; fi
"#,
        v = quote(version),
    );
    if let Some(c) = config {
        s.push_str(&format!(
            r#"c=${{XDG_CONFIG_HOME:-$HOME/.config}}/orbit
if [ ! -e "$c" ]; then
  mkdir -p "$c" && printf %s {} | base64 -d | tar -xzf - -C "$c" && echo "Copied your config to $c."
fi
"#,
            quote(c)
        ));
    }
    s.push_str("exec \"$o\"");
    if let Some(p) = path {
        s.push_str(" -- ");
        s.push_str(&quote(p));
    }
    s.push('\n');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn a_host_is_never_an_option() {
        assert!(parse(&s(&["-oProxyCommand=x"])).is_err());
        assert!(parse(&s(&[""])).is_err());
        assert!(parse(&s(&[])).is_err());
        assert!(parse(&s(&["h", "a", "b"])).is_err());
        assert_eq!(
            parse(&s(&["me@box", "src"])).unwrap(),
            ("me@box", Some("src"))
        );
    }

    /// The script, run by a local `sh` with a fake orbit and HOME: the
    /// path arrives as one argument however it's spelled, and the config
    /// is copied only where there is none.
    #[cfg(unix)]
    #[test]
    fn the_script_opens_the_path_and_copies_config_once() {
        let home = std::env::temp_dir().join(format!("orbit-ssh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let bin = home.join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let fake = bin.join("orbit");
        std::fs::write(
            &fake,
            "#!/bin/sh\n[ \"$1\" = --version ] && { echo \"orbit 9.9.9\"; exit; }\nfor a; do echo \"[$a]\"; done\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let src = home.join("src-config");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("init.lua"), "-- mine\n").unwrap();
        let cfg = pack(&src).unwrap();

        let path = "it's a \"dir\" $HOME";
        let run = || {
            let script = remote_script("9.9.9", Some(&cfg), Some(path));
            // as the host gets it: `sh -c 'script'` parsed by a shell
            let out = Command::new("sh")
                .arg("-c")
                .arg(format!("sh -c {}", quote(&script)))
                .env("HOME", &home)
                .env("PATH", "/usr/bin:/bin")
                .env_remove("XDG_CONFIG_HOME")
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let out = run();
        assert!(out.contains("Copied your config"), "{out}");
        assert!(out.contains("[--]\n[it's a \"dir\" $HOME]"), "{out}");
        let copied = home.join(".config/orbit/init.lua");
        assert_eq!(std::fs::read_to_string(&copied).unwrap(), "-- mine\n");
        // the host's own config is left alone
        std::fs::write(&copied, "-- theirs\n").unwrap();
        let out = run();
        assert!(!out.contains("Copied"), "{out}");
        assert_eq!(std::fs::read_to_string(&copied).unwrap(), "-- theirs\n");
        let _ = std::fs::remove_dir_all(&home);
    }
}
