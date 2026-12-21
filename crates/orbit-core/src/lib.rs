//! Orbit's editor core: text, selections, transactions and editor state.
//! Knows nothing about terminals or Lua.

pub mod selection;

pub use ropey::{Rope, RopeSlice};
pub use selection::{Range, Selection};
