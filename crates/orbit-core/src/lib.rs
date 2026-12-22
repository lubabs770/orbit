//! Orbit's editor core: text, selections, transactions and editor state.
//! Knows nothing about terminals or Lua.

pub mod commands;
pub mod diagnostics;
pub mod editor;
pub mod fold;
pub mod graphemes;
pub mod history;
pub mod keymap;
pub mod layout;
pub mod listing;
pub mod movement;
pub mod pairs;
pub mod save;
pub mod selection;
pub mod syntax;
pub mod testing;
pub mod theme;
pub mod transaction;

pub use editor::{Args, Buffer, BufferId, Dispatch, Editor, EditorEvent, Handler, Mode, Options};
pub use history::History;
pub use keymap::{Key, KeyCode, Keymaps, Lookup, Mods};
pub use layout::{Rect, ViewId};
pub use ropey::{Rope, RopeSlice};

/// Converts a 0-based byte offset to a char index, rejecting offsets past
/// the end or inside a character. Shared by the Lua API and the socket.
pub fn byte_to_char_checked(text: &Rope, b: usize) -> Result<usize, String> {
    if b > text.len_bytes() {
        return Err(format!(
            "offset {b} out of bounds (length {} bytes)",
            text.len_bytes()
        ));
    }
    let c = text.byte_to_char(b);
    if text.char_to_byte(c) != b {
        return Err(format!("offset {b} is inside a character"));
    }
    Ok(c)
}
pub use selection::{Range, Selection};
pub use transaction::{Assoc, ChangeSet, EditSpan, Transaction};
