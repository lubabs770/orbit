//! Terminal drawing and input translation for Orbit. Reads `&Editor`
//! directly; owns no editor state.

pub mod input;
pub mod palette;
pub mod render;
pub mod trail;

pub use ratatui;
pub use render::{draw, Frame, PickerView};
pub use trail::Trail;
