//! Themes in Helix's TOML format, plus the built-in `terminal` theme that
//! uses the terminal's own palette.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Color {
    Reset,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

pub mod modifier {
    pub const BOLD: u16 = 1;
    pub const DIM: u16 = 2;
    pub const ITALIC: u16 = 4;
    pub const UNDERLINED: u16 = 8;
    pub const SLOW_BLINK: u16 = 16;
    pub const RAPID_BLINK: u16 = 32;
    pub const REVERSED: u16 = 64;
    pub const HIDDEN: u16 = 128;
    pub const CROSSED_OUT: u16 = 256;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Style {
    pub fg: Option<Color>,
    pub bg: Option<Color>,
    pub underline: Option<Color>,
    /// Bit set from [`modifier`].
    pub modifiers: u16,
}

impl Style {
    pub fn fg(c: Color) -> Self {
        Style {
            fg: Some(c),
            ..Default::default()
        }
    }

    pub fn bg(c: Color) -> Self {
        Style {
            bg: Some(c),
            ..Default::default()
        }
    }

    pub fn with(mut self, m: u16) -> Self {
        self.modifiers |= m;
        self
    }

    /// `other` on top of `self`.
    pub fn patch(self, other: Style) -> Style {
        Style {
            fg: other.fg.or(self.fg),
            bg: other.bg.or(self.bg),
            underline: other.underline.or(self.underline),
            modifiers: self.modifiers | other.modifiers,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Background {
    /// Never paint a background; the terminal owns it.
    Terminal,
    Color(Color),
}

/// The terminal's palette as queried at startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TermPalette {
    pub colors: [(u8, u8, u8); 16],
    pub fg: (u8, u8, u8),
    pub bg: (u8, u8, u8),
}

#[derive(Debug, Clone)]
pub struct Theme {
    pub name: String,
    pub styles: HashMap<String, Style>,
    pub background: Background,
}

impl Default for Theme {
    fn default() -> Self {
        Theme::terminal(None)
    }
}

fn named(name: &str) -> Option<Color> {
    Some(match name {
        "reset" | "default" => Color::Reset,
        "black" => Color::Indexed(0),
        "red" => Color::Indexed(1),
        "green" => Color::Indexed(2),
        "yellow" => Color::Indexed(3),
        "blue" => Color::Indexed(4),
        "magenta" => Color::Indexed(5),
        "cyan" => Color::Indexed(6),
        "light-gray" => Color::Indexed(7),
        "gray" => Color::Indexed(8),
        "light-red" => Color::Indexed(9),
        "light-green" => Color::Indexed(10),
        "light-yellow" => Color::Indexed(11),
        "light-blue" => Color::Indexed(12),
        "light-magenta" => Color::Indexed(13),
        "light-cyan" => Color::Indexed(14),
        "white" => Color::Indexed(15),
        _ => return None,
    })
}

/// Grammar capture names (nvim-treesitter style) that Helix themes call
/// something else.
fn alias(scope: &str) -> Option<&'static str> {
    let first = scope.split('.').next()?;
    Some(match first {
        "number" | "float" => "constant.numeric",
        "boolean" => "constant.builtin.boolean",
        "conditional" => "keyword.control.conditional",
        "repeat" => "keyword.control.repeat",
        "include" => "keyword.control.import",
        "exception" => "keyword.control.exception",
        "method" => "function.method",
        "field" | "property" => "variable.other.member",
        "parameter" => "variable.parameter",
        "character" => "constant.character",
        _ => return None,
    })
}

/// `theme_background`: `"terminal"`, `#rrggbb` or a colour name.
pub fn parse_background(s: &str) -> Option<Background> {
    if s == "terminal" {
        return Some(Background::Terminal);
    }
    hex(s).or_else(|| named(s)).map(Background::Color)
}

fn hex(s: &str) -> Option<Color> {
    let h = s.strip_prefix('#')?;
    if h.len() != 6 {
        return None;
    }
    let p = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some(Color::Rgb(p(0)?, p(2)?, p(4)?))
}

fn resolve(s: &str, palette: &HashMap<String, Color>) -> Result<Color, String> {
    palette
        .get(s)
        .copied()
        .or_else(|| hex(s))
        .or_else(|| named(s))
        .ok_or_else(|| format!("unknown colour {s:?}"))
}

fn parse_style(v: &toml::Value, palette: &HashMap<String, Color>) -> Result<Style, String> {
    let mut st = Style::default();
    match v {
        toml::Value::String(s) => st.fg = Some(resolve(s, palette)?),
        toml::Value::Table(t) => {
            if let Some(toml::Value::String(s)) = t.get("fg") {
                st.fg = Some(resolve(s, palette)?);
            }
            if let Some(toml::Value::String(s)) = t.get("bg") {
                st.bg = Some(resolve(s, palette)?);
            }
            if let Some(toml::Value::Table(u)) = t.get("underline") {
                if let Some(toml::Value::String(s)) = u.get("color") {
                    st.underline = Some(resolve(s, palette)?);
                }
                st.modifiers |= modifier::UNDERLINED;
            }
            if let Some(toml::Value::Array(mods)) = t.get("modifiers") {
                for m in mods.iter().filter_map(|m| m.as_str()) {
                    st.modifiers |= match m {
                        "bold" => modifier::BOLD,
                        "dim" => modifier::DIM,
                        "italic" => modifier::ITALIC,
                        "underlined" => modifier::UNDERLINED,
                        "slow_blink" => modifier::SLOW_BLINK,
                        "rapid_blink" => modifier::RAPID_BLINK,
                        "reversed" => modifier::REVERSED,
                        "hidden" => modifier::HIDDEN,
                        "crossed_out" => modifier::CROSSED_OUT,
                        _ => 0,
                    };
                }
            }
        }
        _ => {}
    }
    Ok(st)
}

fn read_table(name: &str, dirs: &[PathBuf]) -> Result<toml::Table, String> {
    for d in dirs {
        let p = d.join(format!("{name}.toml"));
        if p.is_file() {
            let src = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            return src
                .parse()
                .map_err(|e: toml::de::Error| format!("{}: {e}", p.display()));
        }
    }
    Err(format!("theme not found: {name}"))
}

/// A theme's table with its `inherits` chain merged in: the child's keys
/// win, palettes merge key by key.
fn load_table(name: &str, dirs: &[PathBuf], depth: usize) -> Result<toml::Table, String> {
    let mut child = read_table(name, dirs)?;
    let Some(parent) = child
        .remove("inherits")
        .and_then(|v| v.as_str().map(String::from))
    else {
        return Ok(child);
    };
    if depth >= 4 {
        return Err(format!("theme {name}: inherits nested too deeply"));
    }
    let mut merged = load_table(&parent, dirs, depth + 1)?;
    for (k, v) in child {
        match (k.as_str(), merged.get_mut("palette"), v) {
            ("palette", Some(toml::Value::Table(base)), toml::Value::Table(over)) => {
                base.extend(over)
            }
            (_, _, v) => {
                merged.insert(k, v);
            }
        }
    }
    Ok(merged)
}

impl Theme {
    pub fn from_toml(name: &str, src: &str) -> Result<Theme, String> {
        let root: toml::Table = src.parse().map_err(|e: toml::de::Error| e.to_string())?;
        Self::from_table(name, root)
    }

    fn from_table(name: &str, root: toml::Table) -> Result<Theme, String> {
        let mut palette = HashMap::new();
        if let Some(toml::Value::Table(p)) = root.get("palette") {
            for (k, v) in p {
                if let Some(s) = v.as_str() {
                    let c = hex(s)
                        .or_else(|| named(s))
                        .ok_or_else(|| format!("palette {k}: bad colour {s:?}"))?;
                    palette.insert(k.clone(), c);
                }
            }
        }
        let mut styles = HashMap::new();
        for (k, v) in &root {
            if k == "palette" || k == "background" || k == "inherits" {
                continue;
            }
            // Skip unknown colours instead of rejecting the whole theme.
            if let Ok(st) = parse_style(v, &palette) {
                styles.insert(k.clone(), st);
            }
        }
        let background = match root.get("background").and_then(|v| v.as_str()) {
            Some("terminal") => Background::Terminal,
            Some(c) => Background::Color(resolve(c, &palette)?),
            None => match styles.get("ui.background").and_then(|s| s.bg) {
                Some(c) => Background::Color(c),
                None => Background::Terminal,
            },
        };
        Ok(Theme {
            name: name.to_string(),
            styles,
            background,
        })
    }

    /// Style for a scope with dotted fallback (`a.b.c` → `a.b` → `a`).
    /// This theme with its background replaced (`theme_background`).
    pub fn with_background(mut self, bg: Background) -> Theme {
        let st = self.styles.entry("ui.background".into()).or_default();
        st.bg = match bg {
            Background::Terminal => None,
            Background::Color(c) => Some(c),
        };
        self.background = bg;
        self
    }

    pub fn get(&self, scope: &str) -> Style {
        self.lookup(scope)
            .or_else(|| alias(scope).and_then(|a| self.lookup(a)))
            .unwrap_or_default()
    }

    /// `scope`, then its parents (`keyword.control` → `keyword`).
    fn lookup(&self, scope: &str) -> Option<Style> {
        let mut s = scope;
        loop {
            if let Some(st) = self.styles.get(s) {
                return Some(*st);
            }
            s = &s[..s.rfind('.')?];
        }
    }

    pub fn try_get(&self, scope: &str) -> Option<Style> {
        let st = self.get(scope);
        (st != Style::default()).then_some(st)
    }

    /// The built-in theme that follows the terminal: indexed colours only,
    /// background left to the terminal.
    pub fn terminal(palette: Option<TermPalette>) -> Theme {
        use modifier::*;
        let i = Color::Indexed;
        // `n` parts background to `m` parts foreground, from the terminal's
        // own colours when it told us them
        let mix = |n: u16, m: u16, fallback: Option<Color>| match palette {
            Some(p) => {
                let f = |a: u8, b: u8| ((a as u16 * n + b as u16 * m) / (n + m)) as u8;
                Some(Color::Rgb(
                    f(p.bg.0, p.fg.0),
                    f(p.bg.1, p.fg.1),
                    f(p.bg.2, p.fg.2),
                ))
            }
            None => fallback,
        };
        let selection = mix(4, 1, Some(i(8))).unwrap();
        // a strip a shade off the background, numbers halfway to the text
        let gutter = mix(12, 1, None).map_or(Style::default(), Style::bg);
        let linenr = Style::fg(mix(1, 1, Some(i(8))).unwrap());
        let entries: Vec<(&str, Style)> = vec![
            ("keyword", Style::fg(i(5))),
            ("function", Style::fg(i(4))),
            ("function.macro", Style::fg(i(5))),
            ("string", Style::fg(i(2))),
            ("type", Style::fg(i(3))),
            ("constructor", Style::fg(i(3))),
            ("comment", Style::fg(i(8)).with(ITALIC)),
            ("constant", Style::fg(i(6))),
            ("number", Style::fg(i(6))),
            ("boolean", Style::fg(i(6))),
            ("attribute", Style::fg(i(3))),
            ("label", Style::fg(i(6))),
            ("operator", Style::fg(i(5))),
            ("property", Style::fg(i(4))),
            ("variable.builtin", Style::fg(i(1))),
            ("variable.parameter", Style::fg(i(1))),
            ("escape", Style::fg(i(6))),
            ("punctuation", Style::fg(i(8))),
            ("module", Style::fg(i(4))),
            ("tag", Style::fg(i(1))),
            ("ui.selection", Style::bg(selection)),
            ("ui.cursor", Style::default().with(REVERSED)),
            ("ui.cursor.primary", Style::default().with(REVERSED)),
            ("ui.gutter", gutter),
            ("ui.linenr", linenr),
            ("ui.linenr.selected", Style::default().with(BOLD)),
            ("ui.statusline", Style::default().with(REVERSED)),
            ("ui.statusline.mode", Style::default().with(REVERSED | BOLD)),
            ("ui.window", Style::fg(i(8))),
            ("ui.popup", Style::default()),
            ("ui.popup.border", Style::fg(i(8))),
            ("ui.help", Style::default()),
            ("ui.help.key", Style::fg(i(5)).with(BOLD)),
            ("ui.trail", Style::fg(i(8))),
            ("error", Style::fg(i(1))),
            ("info", Style::fg(i(4))),
        ];
        Theme {
            name: "terminal".into(),
            styles: entries
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
            background: Background::Terminal,
        }
    }

    /// Loads `name` from the first directory that has `<name>.toml`,
    /// following Helix's `inherits = "parent"`.
    pub fn load(
        name: &str,
        dirs: &[PathBuf],
        palette: Option<TermPalette>,
    ) -> Result<Theme, String> {
        if name == "terminal" {
            return Ok(Theme::terminal(palette));
        }
        Self::from_table(name, load_table(name, dirs, 0)?)
    }

    /// Theme names available in `dirs`, plus `terminal`.
    pub fn available(dirs: &[PathBuf]) -> Vec<String> {
        let mut names = vec!["terminal".to_string()];
        for d in dirs {
            let Ok(rd) = std::fs::read_dir(d) else {
                continue;
            };
            for e in rd.flatten() {
                let p: &Path = &e.path();
                if p.extension().is_some_and(|x| x == "toml") {
                    if let Some(s) = p.file_stem().and_then(|s| s.to_str()) {
                        names.push(s.to_string());
                    }
                }
            }
        }
        names.sort();
        names.dedup();
        names
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn terminal_theme_gutter_stands_apart_from_the_text() {
        let p = TermPalette {
            colors: [(0, 0, 0); 16],
            fg: (230, 230, 230),
            bg: (30, 30, 30),
        };
        let t = Theme::terminal(Some(p));
        let gutter = t.get("ui.gutter").bg.expect("a gutter background");
        assert!(
            matches!(gutter, Color::Rgb(r, _, _) if r > 30 && r < 60),
            "{gutter:?}"
        );
        let n = t.get("ui.linenr").fg.expect("number colour");
        assert!(
            matches!(n, Color::Rgb(r, _, _) if r > 100 && r < 160),
            "{n:?}"
        );
        // unknown palette: no strip, the dim indexed colour
        assert_eq!(Theme::terminal(None).get("ui.gutter").bg, None);
    }

    use super::*;

    const SRC: &str = r##"
"keyword" = { fg = "pink", modifiers = ["bold"] }
"comment" = "gray"
"ui.text" = { fg = "#aabbcc" }
"diagnostic.error".underline = { color = "red", style = "curl" }
[palette]
pink = "#ff00aa"
"##;

    #[test]
    fn parses_helix_theme_with_palette() {
        let t = Theme::from_toml("x", SRC).unwrap();
        let k = t.get("keyword");
        assert_eq!(k.fg, Some(Color::Rgb(0xff, 0, 0xaa)));
        assert_eq!(k.modifiers & modifier::BOLD, modifier::BOLD);
        assert_eq!(t.get("comment").fg, Some(Color::Indexed(8)));
        assert_eq!(t.get("ui.text").fg, Some(Color::Rgb(0xaa, 0xbb, 0xcc)));
    }

    #[test]
    fn dotted_fallback() {
        let t = Theme::from_toml("x", SRC).unwrap();
        assert_eq!(t.get("keyword.control.import"), t.get("keyword"));
        assert_eq!(t.get("nope.at.all"), Style::default());
    }

    #[test]
    fn background_default_terminal_when_unset() {
        assert_eq!(
            Theme::from_toml("x", SRC).unwrap().background,
            Background::Terminal
        );
        let t = Theme::from_toml("y", "\"ui.background\" = { bg = \"#101010\" }").unwrap();
        assert_eq!(t.background, Background::Color(Color::Rgb(16, 16, 16)));
        let t = Theme::from_toml(
            "z",
            "background = \"terminal\"\n\"ui.background\" = { bg = \"#101010\" }",
        )
        .unwrap();
        assert_eq!(t.background, Background::Terminal);
    }

    #[test]
    fn terminal_theme_uses_indexed_colors() {
        let t = Theme::terminal(None);
        assert_eq!(t.background, Background::Terminal);
        for (k, st) in &t.styles {
            for c in [st.fg, st.bg].into_iter().flatten() {
                assert!(matches!(c, Color::Indexed(_)), "{k} uses {c:?}");
            }
        }
    }

    #[test]
    fn inherits_merges_parent_and_palette() {
        let dir = std::env::temp_dir().join(format!("orbit-themes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("base.toml"), "keyword = \"accent\"\ncomment = \"dim\"\n[palette]\naccent = \"#ff0000\"\ndim = \"#111111\"\n").unwrap();
        std::fs::write(
            dir.join("kid.toml"),
            "inherits = \"base\"\ncomment = \"#222222\"\n[palette]\naccent = \"#00ff00\"\n",
        )
        .unwrap();
        let t = Theme::load("kid", std::slice::from_ref(&dir), None).unwrap();
        assert_eq!(
            t.get("keyword").fg,
            Some(Color::Rgb(0, 255, 0)),
            "palette override reaches inherited styles"
        );
        assert_eq!(t.get("comment").fg, Some(Color::Rgb(0x22, 0x22, 0x22)));
        std::fs::write(dir.join("loop.toml"), "inherits = \"loop\"\n").unwrap();
        assert!(Theme::load("loop", std::slice::from_ref(&dir), None).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shipped_themes_parse() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../runtime/themes");
        let names = Theme::available(std::slice::from_ref(&dir));
        assert!(names.len() >= 5, "{names:?}");
        for n in names {
            let t = Theme::load(&n, std::slice::from_ref(&dir), None).unwrap();
            assert!(
                n == "terminal" || t.styles.len() > 20,
                "{n} parsed {} styles",
                t.styles.len()
            );
        }
    }
}

#[cfg(test)]
mod alias_tests {
    use super::*;

    #[test]
    fn grammar_names_find_helix_theme_scopes() {
        let t = Theme::from_toml(
            "x",
            "\"constant.numeric\" = \"#d19a66\"\n\"keyword.control.conditional\" = \"#c678dd\"",
        )
        .unwrap();
        assert_eq!(t.get("number").fg, Some(Color::Rgb(0xd1, 0x9a, 0x66)));
        assert_eq!(t.get("conditional").fg, Some(Color::Rgb(0xc6, 0x78, 0xdd)));
    }
}
