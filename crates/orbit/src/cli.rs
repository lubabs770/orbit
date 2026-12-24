//! Command-line arguments, parsed by hand.

use std::path::PathBuf;

#[derive(Debug, Default, PartialEq)]
pub struct Cli {
    pub clean: bool,
    pub version: bool,
    pub help: bool,
    /// Print which language servers, formatters and linters are installed.
    pub health: bool,
    pub files: Vec<PathBuf>,
    /// `orbit ctl ...` arguments, if that's what was run.
    pub ctl: Option<Vec<String>>,
    /// `orbit mcp ...` arguments.
    pub mcp: Option<Vec<String>>,
    /// `orbit ssh ...` arguments.
    pub ssh: Option<Vec<String>>,
}

pub const HELP: &str = "usage:
  orbit [--clean] [FILES..]   edit files (--clean skips your config)
  orbit ctl <...>             talk to a running orbit (orbit ctl --help)
  orbit mcp [--no-shell]      an MCP server for agents, driving the running orbit
  orbit ssh HOST [PATH]       orbit on another machine (installs it there if asked)
  orbit --health              which language servers and formatters are installed
  orbit --version | --help";

pub fn parse(args: &[String]) -> Result<Cli, String> {
    let mut cli = Cli::default();
    if args.first().map(String::as_str) == Some("ctl") {
        cli.ctl = Some(args[1..].to_vec());
        return Ok(cli);
    }
    if args.first().map(String::as_str) == Some("mcp") {
        cli.mcp = Some(args[1..].to_vec());
        return Ok(cli);
    }
    if args.first().map(String::as_str) == Some("ssh") {
        cli.ssh = Some(args[1..].to_vec());
        return Ok(cli);
    }
    let mut only_files = false;
    for a in args {
        match a.as_str() {
            _ if only_files => cli.files.push(a.into()),
            "--" => only_files = true,
            "--clean" => cli.clean = true,
            "--version" | "-V" => cli.version = true,
            "--help" | "-h" => cli.help = true,
            "--health" => cli.health = true,
            s if s.starts_with('-') && s.len() > 1 => {
                return Err(format!("unknown option {s}\n\n{HELP}"))
            }
            _ => cli.files.push(a.into()),
        }
    }
    Ok(cli)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn cli_parses_flags_and_files() {
        let c = parse(&s(&["--clean", "a.rs", "--", "-weird"])).unwrap();
        assert!(c.clean);
        assert_eq!(
            c.files,
            vec![PathBuf::from("a.rs"), PathBuf::from("-weird")]
        );
        assert!(parse(&s(&["--nope"])).is_err());
        assert_eq!(
            parse(&s(&["ctl", "state"])).unwrap().ctl,
            Some(s(&["state"]))
        );
        assert!(parse(&s(&["-V"])).unwrap().version);
    }
}
