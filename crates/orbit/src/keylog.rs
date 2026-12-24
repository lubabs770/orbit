//! The keys overlay (`show_keys`): the keys just pressed, for demos and
//! screencasts.

use std::time::{Duration, Instant};

use orbit_core::{Key, KeyCode};

/// How long the label stays after the last key.
const SHOWN: Duration = Duration::from_secs(1);
const ITEMS: usize = 5;
/// The end of a longer typed text is shown.
const TYPED: usize = 24;

/// How a key is shown.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum As {
    /// On its own.
    Command,
    /// Its character joins the ones typed before it.
    Text,
    /// Characters are left out: it may be a password.
    Private,
}

#[derive(Default)]
pub struct KeyLog {
    /// (what is shown, typed text)
    items: Vec<(String, bool)>,
    until: Option<Instant>,
}

impl KeyLog {
    pub fn push(&mut self, key: &Key, how: As, now: Instant) {
        self.expire(now);
        let typed = match key.code {
            KeyCode::Char(c) if !key.mods.ctrl && !key.mods.alt => Some(c),
            _ => None,
        };
        match (typed, how) {
            (Some(_), As::Private) => return,
            (Some(c), As::Text) => match self.items.last_mut() {
                Some((s, true)) => s.push(c),
                _ => self.items.push((c.to_string(), true)),
            },
            _ => self.items.push((name(key), false)),
        }
        let extra = self.items.len().saturating_sub(ITEMS);
        self.items.drain(..extra);
        self.until = Some(now + SHOWN);
    }

    /// What's typed next joins the last key: `:w`, not `:  w`.
    pub fn join_next(&mut self) {
        if let Some((_, typed)) = self.items.last_mut() {
            *typed = true;
        }
    }

    /// Empties the label once its time is up.
    pub fn expire(&mut self, now: Instant) {
        if self.until.is_some_and(|t| now >= t) {
            self.clear();
        }
    }

    pub fn clear(&mut self) {
        *self = KeyLog::default();
    }

    /// When the label goes away, if there is one.
    pub fn until(&self) -> Option<Instant> {
        self.until
    }

    pub fn label(&self) -> Option<String> {
        let shown = |(s, _): &(String, bool)| {
            let n = s.chars().count();
            if n <= TYPED {
                return s.clone();
            }
            let end: String = s.chars().skip(n - TYPED + 1).collect();
            format!("…{end}")
        };
        (!self.items.is_empty())
            .then(|| self.items.iter().map(shown).collect::<Vec<_>>().join("  "))
    }
}

fn name(key: &Key) -> String {
    let base = match key.code {
        KeyCode::Char(' ') => "space".into(),
        KeyCode::Char(c) if key.mods.ctrl => crate::terminal::control_name(c).to_string(),
        KeyCode::Char(c) => c.to_string(),
        KeyCode::Esc => "esc".into(),
        KeyCode::Enter => "enter".into(),
        KeyCode::Tab => "tab".into(),
        KeyCode::Backspace => "backspace".into(),
        KeyCode::Delete => "delete".into(),
        KeyCode::Left => "left".into(),
        KeyCode::Right => "right".into(),
        KeyCode::Up => "up".into(),
        KeyCode::Down => "down".into(),
        KeyCode::Home => "home".into(),
        KeyCode::End => "end".into(),
        KeyCode::PageUp => "pgup".into(),
        KeyCode::PageDown => "pgdn".into(),
        KeyCode::F(n) => format!("f{n}"),
    };
    let mut s = String::new();
    for (on, m) in [
        (key.mods.ctrl, "ctrl-"),
        (key.mods.alt, "alt-"),
        (key.mods.shift, "shift-"),
    ] {
        if on {
            s.push_str(m);
        }
    }
    s + &base
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push(l: &mut KeyLog, keys: &str, how: As, now: Instant) {
        for k in Key::parse_seq(keys).unwrap() {
            l.push(&k, how, now);
        }
    }

    #[test]
    fn commands_stay_apart_and_text_joins() {
        let (mut l, t) = (KeyLog::default(), Instant::now());
        push(&mut l, "<space>f", As::Command, t);
        push(&mut l, "shap<ret>", As::Text, t);
        assert_eq!(l.label().unwrap(), "space  f  shap  enter");
        l.clear();
        push(&mut l, "sort -r", As::Text, t);
        assert_eq!(l.label().unwrap(), "sort -r");
        l.clear();
        push(&mut l, "xxx<A-!><down><C-4>", As::Command, t);
        assert_eq!(
            l.label().unwrap(),
            "x  x  alt-!  down  ctrl-\\",
            "the last 5"
        );
    }

    #[test]
    fn it_goes_after_a_second_and_starts_over() {
        let (mut l, t) = (KeyLog::default(), Instant::now());
        push(&mut l, "j", As::Command, t);
        let later = t + Duration::from_millis(900);
        push(&mut l, "j", As::Command, later);
        assert_eq!(l.label().unwrap(), "j  j");
        l.expire(later + Duration::from_millis(999));
        assert!(l.label().is_some());
        push(&mut l, "k", As::Command, later + SHOWN);
        assert_eq!(l.label().unwrap(), "k");
        l.expire(later + SHOWN * 2);
        assert_eq!((l.label(), l.until()), (None, None));
    }

    #[test]
    fn private_text_is_left_out() {
        let (mut l, t) = (KeyLog::default(), Instant::now());
        push(&mut l, "hunter 2", As::Private, t);
        assert_eq!(l.label(), None);
        push(&mut l, "<ret><C-c>", As::Private, t);
        assert_eq!(l.label().unwrap(), "enter  ctrl-c");
    }

    #[test]
    fn long_text_shows_its_end() {
        let (mut l, t) = (KeyLog::default(), Instant::now());
        push(&mut l, &"a".repeat(40), As::Text, t);
        push(&mut l, "z", As::Text, t);
        let s = l.label().unwrap();
        assert!(s.starts_with('…') && s.ends_with("az"));
        assert_eq!(s.chars().count(), TYPED);
    }
}
