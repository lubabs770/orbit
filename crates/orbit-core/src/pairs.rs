//! Auto-pairs: typing an opener inserts its closer, typing a closer that is
//! already there steps over it, backspace inside an empty pair deletes both.
//! Every rule applies at every cursor.

use crate::editor::{map_insert_range, Editor};
use crate::selection::Range;
use crate::transaction::{ChangeSet, Transaction};

/// The pairs for files without an entry of their own.
pub const DEFAULT: &str = "()[]{}\"\"''``";

/// Default pairs per file extension (Rust and Lisps don't pair `'`).
pub fn defaults() -> std::collections::HashMap<String, String> {
    let no_quote = "()[]{}\"\"``";
    let mut m: std::collections::HashMap<String, String> =
        ["rs", "lisp", "el", "clj", "scm", "rkt", "fnl"]
            .iter()
            .map(|e| (e.to_string(), no_quote.to_string()))
            .collect();
    m.insert(String::new(), DEFAULT.into());
    m
}

fn table(ed: &Editor) -> Vec<(char, char)> {
    let ext = ed
        .buffer()
        .path
        .as_ref()
        .and_then(|p| p.extension())
        .and_then(|e| e.to_str())
        .unwrap_or("");
    let s = ed
        .pairs
        .get(ext)
        .or_else(|| ed.pairs.get(""))
        .map_or(DEFAULT, String::as_str);
    let c: Vec<char> = s.chars().collect();
    c.as_chunks::<2>().0.iter().map(|[o, k]| (*o, *k)).collect()
}

enum Act {
    Plain,
    Pair(char),
    Skip,
}

/// Types `c` at every cursor, pairing where the rules say so.
pub fn type_char(ed: &mut Editor, c: char) {
    let table = table(ed);
    if !ed.options.auto_pairs || !table.iter().any(|(o, k)| *o == c || *k == c) {
        return ed.insert_text(&c.to_string());
    }
    let doc = ed.text().clone();
    let t = doc.slice(..);
    let at = |i: usize| (i < t.len_chars()).then(|| t.char(i));
    let act = |p: usize| {
        let next = at(p);
        let prev = p.checked_sub(1).map(|i| t.char(i));
        let closer_next =
            next.is_none_or(|n| n.is_whitespace() || table.iter().any(|(_, k)| *k == n));
        match table.iter().find(|(o, k)| *o == c || *k == c) {
            Some(&(o, k)) if o == k => {
                if next == Some(c) {
                    Act::Skip
                } else if closer_next && !prev.is_some_and(|p| p.is_alphanumeric() || p == c) {
                    Act::Pair(k)
                } else {
                    Act::Plain
                }
            }
            Some(&(o, k)) if c == o => {
                if closer_next {
                    Act::Pair(k)
                } else {
                    Act::Plain
                }
            }
            _ if next == Some(c) => Act::Skip,
            _ => Act::Plain,
        }
    };
    let sel = ed.selection().clone();
    let mut points: Vec<usize> = sel.iter().map(|r| r.cursor(t)).collect();
    points.sort_unstable();
    points.dedup();
    let changes: Vec<_> = points
        .iter()
        .filter_map(|&p| match act(p) {
            Act::Plain => Some((p, p, Some(c.to_string()))),
            Act::Pair(k) => Some((p, p, Some(format!("{c}{k}")))),
            Act::Skip => None,
        })
        .collect();
    let cs = ChangeSet::from_changes(doc.len_chars(), changes);
    let new_sel = sel.transform(|r| {
        let m = map_insert_range(&cs, r, t);
        // a wide selection keeps its far end, as map_insert_range does
        let both = r.anchor == r.cursor(t) || r.anchor == r.head;
        match act(r.cursor(t)) {
            Act::Plain => m,
            // the cursor goes between the pair, or past the closer
            Act::Pair(_) => shift(m, -1, both),
            Act::Skip => shift(m, 1, both),
        }
    });
    if !cs.is_empty() {
        ed.apply(Transaction {
            changes: cs,
            selection: None,
        });
    }
    ed.set_selection(new_sel);
    ed.finish_command();
}

fn shift(r: Range, by: isize, both: bool) -> Range {
    let s = |x: usize| (x as isize + by).max(0) as usize;
    Range::new(if both { s(r.anchor) } else { r.anchor }, s(r.head))
}

/// For backspace at `p`: the span to delete when `p` sits inside an empty
/// pair, both characters.
pub fn backspace_span(ed: &Editor, t: ropey::RopeSlice, p: usize) -> Option<(usize, usize)> {
    if !ed.options.auto_pairs || p == 0 || p >= t.len_chars() {
        return None;
    }
    let (o, k) = (t.char(p - 1), t.char(p));
    table(ed).contains(&(o, k)).then_some((p - 1, p + 1))
}

#[cfg(test)]
mod tests {
    use crate::testing::{editor, feed};

    fn run(text: &str, keys: &str) -> String {
        let mut ed = editor(text);
        feed(&mut ed, keys);
        ed.text().to_string()
    }

    #[test]
    fn pairs_skip_and_backspace() {
        // brackets pair, the closer is stepped over
        assert_eq!(run("", "i(x)<esc>"), "(x)");
        assert_eq!(run("", "i(<bs><esc>"), "");
        // quotes pair only before a space or closer, never after a letter
        assert_eq!(run("", "i\"a\"<esc>"), "\"a\"");
        assert_eq!(run("", "idon't<esc>"), "don't");
        // no pairing in front of a word
        assert_eq!(run("word", "i(<esc>"), "(word");
        // every cursor
        assert_eq!(run("#[a|]#\nb", "Ci[<esc>"), "[a\n[b");
        assert_eq!(run("#[ |]#\n ", "Ci[<esc>"), "[] \n[] ");
        // a wide selection keeps its start
        let mut ed = editor("x#[ foo|]#");
        feed(&mut ed, "i(");
        let r = ed.selection().primary();
        // "x() foo": the cursor between the pair, the far end still after "foo"
        assert_eq!(ed.text().to_string(), "x() foo");
        assert_eq!((r.head, r.anchor), (2, 7), "{r:?}");
    }

    #[test]
    fn can_be_turned_off() {
        let mut ed = editor("");
        ed.options.auto_pairs = false;
        feed(&mut ed, "i(<esc>");
        assert_eq!(ed.text().to_string(), "(");
    }
}
