//! Orbit's editor core: text, selections, transactions and editor state.
//! Knows nothing about terminals or Lua.

pub mod history;
pub mod selection;
pub mod transaction;

pub use history::History;
pub use ropey::{Rope, RopeSlice};
pub use selection::{Range, Selection};
pub use transaction::{Assoc, ChangeSet, EditSpan, Transaction};
