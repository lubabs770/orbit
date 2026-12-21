//! Keystroke test harness with Helix-style selection markers:
//! `#[` … `]#` is the primary range, `#(` … `)#` a secondary one, and `|`
//! marks the head (`#[|foo]#` = head at start, `#[foo|]#` = head at end).

use crate::editor::{Dispatch, Editor};
use crate::keymap::Key;
use crate::selection::{Range, Selection};

pub fn parse(marked: &str) -> (String, Selection) {
    let mut text = String::new();
    let mut ranges = Vec::new();
    let mut primary = 0;
    let chars: Vec<char> = marked.chars().collect();
    let mut i = 0;
    let mut n = 0usize; // chars emitted
    while i < chars.len() {
        if chars[i] == '#' && i + 1 < chars.len() && (chars[i + 1] == '[' || chars[i + 1] == '(') {
            let is_primary = chars[i + 1] == '[';
            let close = if is_primary { ']' } else { ')' };
            i += 2;
            let start = n;
            let mut head = None;
            while !(chars[i] == close && chars.get(i + 1) == Some(&'#')) {
                if chars[i] == '|' {
                    head = Some(n);
                } else {
                    text.push(chars[i]);
                    n += 1;
                }
                i += 1;
            }
            i += 2;
            let end = n;
            let head = head.expect("range needs a | head marker");
            let anchor = if head == start { end } else { start };
            if is_primary {
                primary = ranges.len();
            }
            ranges.push(Range::new(anchor, head));
            continue;
        }
        text.push(chars[i]);
        n += 1;
        i += 1;
    }
    (text, Selection::new(ranges, primary))
}

pub fn render(text: &str, sel: &Selection) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let marks = |i: usize| {
        if i == sel.primary_index() {
            ("#[", "]#")
        } else {
            ("#(", ")#")
        }
    };
    for pos in 0..=chars.len() {
        for (i, r) in sel.iter().enumerate() {
            if !r.is_empty() && r.to() == pos {
                if r.head == pos {
                    out.push('|');
                }
                out.push_str(marks(i).1);
            }
        }
        for (i, r) in sel.iter().enumerate() {
            if r.from() == pos {
                out.push_str(marks(i).0);
                if r.head == pos {
                    out.push('|');
                }
                if r.is_empty() {
                    out.push_str(marks(i).1);
                }
            }
        }
        if pos < chars.len() {
            out.push(chars[pos]);
        }
    }
    out
}

/// Builds an editor from marked text with the default test keymap.
pub fn editor(marked: &str) -> Editor {
    let (text, sel) = parse(marked);
    let mut ed = Editor::new();
    ed.keymaps = crate::commands::test_defaults();
    ed.buffer_mut().text = ropey::Rope::from_str(&text);
    ed.set_selection(sel);
    ed
}

/// Feeds key notation through dispatch, running native commands.
pub fn feed(ed: &mut Editor, keys: &str) {
    for key in Key::parse_seq(keys).expect("valid keys") {
        if let Dispatch::Run { name, args, count } = ed.handle_key(key) {
            ed.count = count;
            if let Err(e) = ed.run_native(&name, &args) {
                ed.error(e);
            }
        }
    }
}

pub fn state(ed: &Editor) -> String {
    render(&ed.text().to_string(), ed.selection())
}

#[track_caller]
pub fn keys(input: &str, keys: &str, expected: &str) {
    let mut ed = editor(input);
    feed(&mut ed, keys);
    assert_eq!(state(&ed), expected, "keys {keys:?} on {input:?}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_roundtrip() {
        for s in [
            "#[f|]#oo",
            "#[|foo]# bar",
            "a#[b|]#c#(d|)#e",
            "#[|]#",
            "x#(|y)#z#[w|]#",
        ] {
            let (t, sel) = parse(s);
            assert_eq!(render(&t, &sel), s, "roundtrip {s}");
        }
    }
}
