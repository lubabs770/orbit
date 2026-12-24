//! crossterm events → Orbit keys and mouse actions.

use orbit_core::{Key, KeyCode, Mods, ViewId};
use ratatui::crossterm::event::{
    KeyCode as CKey, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};

pub fn to_key(ev: KeyEvent) -> Option<Key> {
    if ev.kind == KeyEventKind::Release {
        return None;
    }
    let m = ev.modifiers;
    let code = match ev.code {
        CKey::Char(c) => KeyCode::Char(c),
        CKey::Esc => KeyCode::Esc,
        CKey::Enter => KeyCode::Enter,
        CKey::Tab => KeyCode::Tab,
        CKey::BackTab => {
            return Some(Key {
                code: KeyCode::Tab,
                mods: Mods {
                    shift: true,
                    ..Mods::default()
                },
            });
        }
        CKey::Backspace => KeyCode::Backspace,
        CKey::Delete => KeyCode::Delete,
        CKey::Left => KeyCode::Left,
        CKey::Right => KeyCode::Right,
        CKey::Up => KeyCode::Up,
        CKey::Down => KeyCode::Down,
        CKey::Home => KeyCode::Home,
        CKey::End => KeyCode::End,
        CKey::PageUp => KeyCode::PageUp,
        CKey::PageDown => KeyCode::PageDown,
        CKey::F(n) => KeyCode::F(n),
        _ => return None,
    };
    // Shift is already in the character (`C`, `%`), so drop it for chars.
    let shift = m.contains(KeyModifiers::SHIFT) && !matches!(code, KeyCode::Char(_));
    Some(Key {
        code,
        mods: Mods {
            ctrl: m.contains(KeyModifiers::CONTROL),
            alt: m.contains(KeyModifiers::ALT),
            shift,
        },
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseAction {
    /// Text position in the view: line and display column (0-based).
    Click {
        view: ViewId,
        line: usize,
        col: usize,
    },
    Drag {
        view: ViewId,
        line: usize,
        col: usize,
    },
    Scroll {
        view: ViewId,
        delta: isize,
    },
}

/// The view under the pointer, and the cell in it.
pub fn cell_at(
    ev: &MouseEvent,
    views: &[(ViewId, ratatui::layout::Rect, (usize, usize))],
) -> Option<(ViewId, u16, u16)> {
    let (v, r, _) = views.iter().rev().find(|(_, r, _)| {
        ev.column >= r.x && ev.column < r.x + r.width && ev.row >= r.y && ev.row < r.y + r.height
    })?;
    Some((*v, ev.column - r.x, ev.row - r.y))
}

/// `views`: each view's text area (after the gutter) and its scroll.
pub fn to_mouse(
    ev: MouseEvent,
    views: &[(ViewId, ratatui::layout::Rect, (usize, usize))],
) -> Option<MouseAction> {
    // Last match wins: floats are listed after the views below them.
    let (view, r, scroll) = views.iter().rev().find(|(_, r, _)| {
        ev.column >= r.x && ev.column < r.x + r.width && ev.row >= r.y && ev.row < r.y + r.height
    })?;
    let line = scroll.0 + (ev.row - r.y) as usize;
    let col = scroll.1 + (ev.column - r.x) as usize;
    match ev.kind {
        MouseEventKind::Down(MouseButton::Left) => Some(MouseAction::Click {
            view: *view,
            line,
            col,
        }),
        MouseEventKind::Drag(MouseButton::Left) => Some(MouseAction::Drag {
            view: *view,
            line,
            col,
        }),
        MouseEventKind::ScrollDown => Some(MouseAction::Scroll {
            view: *view,
            delta: 3,
        }),
        MouseEventKind::ScrollUp => Some(MouseAction::Scroll {
            view: *view,
            delta: -3,
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_folds_into_chars() {
        let k = to_key(KeyEvent::new(
            CKey::Char('C'),
            KeyModifiers::SHIFT | KeyModifiers::ALT,
        ))
        .unwrap();
        assert_eq!(k, Key::parse_seq("<A-C>").unwrap()[0]);
        let k = to_key(KeyEvent::new(CKey::Char('w'), KeyModifiers::CONTROL)).unwrap();
        assert_eq!(k, Key::parse_seq("<C-w>").unwrap()[0]);
        let k = to_key(KeyEvent::new(CKey::Char(' '), KeyModifiers::NONE)).unwrap();
        assert_eq!(k, Key::parse_seq("<space>").unwrap()[0]);
    }
}
