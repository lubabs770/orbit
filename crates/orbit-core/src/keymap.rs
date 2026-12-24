//! Keys, key notation and per-mode keymap tries.

use std::collections::{BTreeMap, HashMap};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum KeyCode {
    Char(char),
    Esc,
    Enter,
    Tab,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    F(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key {
    pub code: KeyCode,
    pub mods: Mods,
}

impl Key {
    pub fn char(c: char) -> Self {
        Key {
            code: KeyCode::Char(c),
            mods: Mods::default(),
        }
    }

    pub fn code(code: KeyCode) -> Self {
        Key {
            code,
            mods: Mods::default(),
        }
    }

    /// Parses notation like `gg`, `<space>f`, `<C-n>`, `<A-s>`, `<esc>`.
    pub fn parse_seq(s: &str) -> Result<Vec<Key>, String> {
        let mut out = Vec::new();
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '<' && s.contains('>') {
                let mut inner = String::new();
                for c2 in chars.by_ref() {
                    if c2 == '>' {
                        break;
                    }
                    inner.push(c2);
                }
                if inner.is_empty() {
                    out.push(Key::char('<'));
                    continue;
                }
                out.push(Key::parse_one(&inner)?);
            } else {
                out.push(Key::char(c));
            }
        }
        Ok(out)
    }

    fn parse_one(inner: &str) -> Result<Key, String> {
        let mut mods = Mods::default();
        let mut rest = inner;
        while rest.chars().count() > 2 {
            if let Some(r) = rest.strip_prefix("C-") {
                mods.ctrl = true;
                rest = r;
            } else if let Some(r) = rest.strip_prefix("A-") {
                mods.alt = true;
                rest = r;
            } else if let Some(r) = rest.strip_prefix("S-") {
                mods.shift = true;
                rest = r;
            } else {
                break;
            }
        }
        let code = match rest {
            "esc" => KeyCode::Esc,
            "ret" | "enter" | "cr" => KeyCode::Enter,
            "tab" => KeyCode::Tab,
            "bs" | "backspace" => KeyCode::Backspace,
            "del" => KeyCode::Delete,
            "space" => KeyCode::Char(' '),
            "lt" => KeyCode::Char('<'),
            "gt" => KeyCode::Char('>'),
            "minus" => KeyCode::Char('-'),
            "left" => KeyCode::Left,
            "right" => KeyCode::Right,
            "up" => KeyCode::Up,
            "down" => KeyCode::Down,
            "home" => KeyCode::Home,
            "end" => KeyCode::End,
            "pgup" => KeyCode::PageUp,
            "pgdn" => KeyCode::PageDown,
            f if f.len() > 1 && f.starts_with('F') && f[1..].parse::<u8>().is_ok() => {
                KeyCode::F(f[1..].parse().unwrap())
            }
            c if c.chars().count() == 1 => KeyCode::Char(c.chars().next().unwrap()),
            other => return Err(format!("unknown key: <{other}>")),
        };
        Ok(Key { code, mods })
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self.code {
            KeyCode::Char(' ') => "space".to_string(),
            KeyCode::Char(c) => c.to_string(),
            KeyCode::Esc => "esc".into(),
            KeyCode::Enter => "ret".into(),
            KeyCode::Tab => "tab".into(),
            KeyCode::Backspace => "bs".into(),
            KeyCode::Delete => "del".into(),
            KeyCode::Left => "left".into(),
            KeyCode::Right => "right".into(),
            KeyCode::Up => "up".into(),
            KeyCode::Down => "down".into(),
            KeyCode::Home => "home".into(),
            KeyCode::End => "end".into(),
            KeyCode::PageUp => "pgup".into(),
            KeyCode::PageDown => "pgdn".into(),
            KeyCode::F(n) => format!("F{n}"),
        };
        let plain = !self.mods.ctrl && !self.mods.alt && !self.mods.shift;
        if plain && name.chars().count() == 1 {
            return write!(f, "{name}");
        }
        let mut s = String::new();
        if self.mods.ctrl {
            s.push_str("C-");
        }
        if self.mods.alt {
            s.push_str("A-");
        }
        if self.mods.shift {
            s.push_str("S-");
        }
        write!(f, "<{s}{name}>")
    }
}

#[derive(Debug, Default, Clone)]
struct Node {
    command: Option<String>,
    label: Option<String>,
    children: BTreeMap<Key, Node>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    Matched(String),
    /// More keys needed: the possible next keys with a description each.
    Prefix(Vec<(Key, String)>),
    None,
}

#[derive(Debug, Default, Clone)]
pub struct Keymaps {
    modes: HashMap<String, Node>,
}

impl Keymaps {
    pub fn set(&mut self, mode: &str, keys: &[Key], command: &str) {
        let mut node = self.modes.entry(mode.to_string()).or_default();
        for k in keys {
            node = node.children.entry(*k).or_default();
        }
        node.command = Some(command.to_string());
    }

    /// Removes a binding; returns whether one existed.
    pub fn remove(&mut self, mode: &str, keys: &[Key]) -> bool {
        /// Takes the command at `keys` and drops nodes left empty, so a
        /// deleted `zf` stops making `z` a prefix.
        fn take(node: &mut Node, keys: &[Key]) -> bool {
            let Some((k, rest)) = keys.split_first() else {
                return node.command.take().is_some();
            };
            let Some(child) = node.children.get_mut(k) else {
                return false;
            };
            let removed = take(child, rest);
            if child.command.is_none() && child.children.is_empty() {
                node.children.remove(k);
            }
            removed
        }
        self.modes.get_mut(mode).is_some_and(|n| take(n, keys))
    }

    /// Names a prefix group (shown by which-key), e.g. `<space>w` → "window".
    pub fn group(&mut self, mode: &str, prefix: &[Key], label: &str) {
        let mut node = self.modes.entry(mode.to_string()).or_default();
        for k in prefix {
            node = node.children.entry(*k).or_default();
        }
        node.label = Some(label.to_string());
    }

    /// `describe` turns a command name into its description.
    pub fn lookup(&self, mode: &str, keys: &[Key], describe: impl Fn(&str) -> String) -> Lookup {
        let Some(mut node) = self.modes.get(mode) else {
            return Lookup::None;
        };
        for k in keys {
            match node.children.get(k) {
                Some(n) => node = n,
                None => return Lookup::None,
            }
        }
        if node.children.is_empty() {
            return match &node.command {
                Some(c) => Lookup::Matched(c.clone()),
                None => Lookup::None,
            };
        }
        Lookup::Prefix(
            node.children
                .iter()
                .map(|(k, n)| {
                    let d = match (&n.command, &n.label) {
                        (_, Some(l)) => format!("{l}…"),
                        (Some(c), None) => describe(c),
                        (None, None) => "…".to_string(),
                    };
                    (*k, d)
                })
                .collect(),
        )
    }

    /// Every binding as (mode, key notation, command).
    pub fn bindings(&self) -> Vec<(String, String, String)> {
        fn walk(n: &Node, prefix: String, mode: &str, out: &mut Vec<(String, String, String)>) {
            if let Some(c) = &n.command {
                out.push((mode.to_string(), prefix.clone(), c.clone()));
            }
            for (k, child) in &n.children {
                walk(child, format!("{prefix}{k}"), mode, out);
            }
        }
        let mut out = Vec::new();
        for (mode, node) in &self.modes {
            walk(node, String::new(), mode, &mut out);
        }
        out.sort();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deleting_every_binding_under_a_prefix_frees_the_prefix() {
        let mut km = Keymaps::default();
        let k = |s: &str| Key::parse_seq(s).unwrap();
        km.set("normal", &k("zf"), "fold.create");
        km.set("normal", &k("zo"), "fold.open");
        assert!(km.remove("normal", &k("zf")));
        assert!(km.remove("normal", &k("zo")));
        km.set("normal", &k("z"), "move.down");
        assert_eq!(
            km.lookup("normal", &k("z"), |c| c.into()),
            Lookup::Matched("move.down".into())
        );
    }

    #[test]
    fn parses_notation() {
        let k = Key::parse_seq("<space>f").unwrap();
        assert_eq!(k, vec![Key::char(' '), Key::char('f')]);
        let k = Key::parse_seq("<A-s><C-n>gg").unwrap();
        assert!(k[0].mods.alt && k[0].code == KeyCode::Char('s'));
        assert!(k[1].mods.ctrl);
        assert_eq!(k.len(), 4);
        assert_eq!(Key::parse_seq("<esc>").unwrap()[0].code, KeyCode::Esc);
        assert_eq!(format!("{}", Key::parse_seq("<A-s>").unwrap()[0]), "<A-s>");
        assert!(Key::parse_seq("<nope>").is_err());
    }

    #[test]
    fn trie_lookup() {
        let mut km = Keymaps::default();
        km.set("normal", &Key::parse_seq("gg").unwrap(), "goto.file.start");
        km.set("normal", &Key::parse_seq("ge").unwrap(), "goto.file.end");
        km.group("normal", &Key::parse_seq("g").unwrap(), "goto");
        let d = |c: &str| c.to_string();
        assert_eq!(
            km.lookup("normal", &Key::parse_seq("gg").unwrap(), d),
            Lookup::Matched("goto.file.start".into())
        );
        match km.lookup("normal", &Key::parse_seq("g").unwrap(), d) {
            Lookup::Prefix(items) => assert_eq!(items.len(), 2),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            km.lookup("normal", &Key::parse_seq("q").unwrap(), d),
            Lookup::None
        );
    }
}
