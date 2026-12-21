//! Tree-sitter syntax trees and highlight spans (filled in by Task 5).

use std::path::Path;

use ropey::Rope;

use crate::transaction::EditSpan;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LanguageId {
    Rust,
}

impl LanguageId {
    pub fn detect(_path: &Path, _text: &Rope) -> Option<Self> {
        None
    }
}

#[derive(Debug, Clone)]
pub struct Syntax;

impl Syntax {
    pub fn new(_lang: LanguageId, _text: &Rope) -> Option<Self> {
        None
    }

    pub fn update(&mut self, _new: &Rope, _spans: &[EditSpan]) {}
}
