//! Orbit's editor core: text, selections, transactions and editor state.
//! Knows nothing about terminals or Lua.

pub mod commands;
pub mod editor;
pub mod graphemes;
pub mod history;
pub mod keymap;
pub mod layout;
pub mod movement;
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
pub use selection::{Range, Selection};
pub use transaction::{Assoc, ChangeSet, EditSpan, Transaction};
