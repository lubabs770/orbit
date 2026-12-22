//! Editable listings (M4b): a buffer whose lines stand for things (files,
//! branches). Each line gets an invisible mark when listed; after you edit
//! the text, `changes` says which item each line now is.
//!
//! A line belongs to the mark that starts exactly at the line's start; of
//! several, a non-empty one wins, then the later one. Failing that, to a
//! mark that starts further along it (text typed before a name pushes the
//! mark along). So retyping a whole line keeps its item, a deleted line's
//! mark (collapsed onto the next line) loses to that line's own, a line
//! joined onto the one above loses its item, and a line with no mark is
//! new. Before any of that, a line that reads exactly as an item was
//! listed is that item: moving a line with `dd`/`p` or undoing back to the
//! listing changes nothing. A pasted copy of a line is new.

use crate::editor::Buffer;

/// One listed item: its id, the text it was listed as, and its mark.
#[derive(Debug, Clone)]
pub struct Line {
    pub id: String,
    pub text: String,
    pub mark: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    /// (id, new text)
    pub renamed: Vec<(String, String)>,
    pub deleted: Vec<String>,
    pub added: Vec<String>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.renamed.is_empty() && self.deleted.is_empty() && self.added.is_empty()
    }
}

/// Marks each of the buffer's first lines with an item (id, text), in
/// order. The buffer's text should already be the items' texts, one per
/// line.
pub fn mark_lines(buf: &mut Buffer, items: Vec<(String, String)>) -> Vec<Line> {
    let mut out = Vec::with_capacity(items.len());
    for (i, (id, text)) in items.into_iter().enumerate() {
        if i >= buf.text.len_lines() {
            break;
        }
        let start = buf.text.line_to_char(i);
        let end = start + text.chars().count();
        let mark = buf.marks.add(start, end);
        out.push(Line { id, text, mark });
    }
    out
}

/// What the edits since `mark_lines` mean.
pub fn changes(buf: &Buffer, lines: &[Line]) -> Changes {
    let t = &buf.text;
    let mut owner: Vec<Option<usize>> = vec![None; t.len_lines()];
    let mut mid_line = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let Some((s, e)) = buf.marks.get(l.mark) else {
            continue;
        };
        let line = t.char_to_line(s);
        if t.line_to_char(line) != s {
            mid_line.push((i, line));
            continue;
        }
        owner[line] = match owner[line] {
            Some(j) => {
                let (sj, ej) = buf.marks.get(lines[j].mark).unwrap_or((0, 0));
                if e > s || ej == sj {
                    Some(i)
                } else {
                    Some(j)
                }
            }
            None => Some(i),
        };
    }
    // text typed at the start of a name pushes its mark along the line:
    // still that line's item, unless the line has one at its start (then
    // this line was joined onto it)
    for (i, line) in mid_line {
        owner[line].get_or_insert(i);
    }
    // a line that reads exactly as some item was listed is that item (a
    // line moved with dd/p, or brought back by undo, has lost its mark);
    // its own mark's item first if that matches
    let texts: Vec<String> = (0..t.len_lines())
        .map(|n| {
            t.line(n)
                .to_string()
                .trim_end_matches(['\n', '\r'])
                .to_string()
        })
        .collect();
    let mut kept = vec![false; lines.len()];
    let mut taken = vec![false; texts.len()];
    // first lines whose own item reads the same, then the rest by text
    for (n, text) in texts.iter().enumerate() {
        if let Some(i) = owner[n].filter(|i| lines[*i].text == *text && !kept[*i]) {
            kept[i] = true;
            taken[n] = true;
        }
    }
    for (n, text) in texts.iter().enumerate() {
        if taken[n] {
            continue;
        }
        if let Some(i) = (0..lines.len()).find(|i| !kept[*i] && lines[*i].text == *text) {
            kept[i] = true;
            taken[n] = true;
        }
    }
    let mut ch = Changes::default();
    for (n, text) in texts.iter().enumerate() {
        if taken[n] || text.trim().is_empty() {
            continue;
        }
        match owner[n] {
            Some(i) if !kept[i] => {
                kept[i] = true;
                ch.renamed.push((lines[i].id.clone(), text.clone()));
            }
            _ => ch.added.push(text.clone()),
        }
    }
    ch.deleted = lines
        .iter()
        .zip(kept)
        .filter(|(_, k)| !k)
        .map(|(l, _)| l.id.clone())
        .collect();
    ch
}
