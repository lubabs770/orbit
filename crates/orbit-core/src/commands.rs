//! Native commands (Helix semantics) and the default keymap used by tests.
//! The shipped keymap lives in `runtime/lua/keymap.lua` and must match
//! [`test_defaults`] (checked by a test in the orbit crate).

use ropey::RopeSlice;

use crate::editor::{Args, Editor, Handler, Mode, NativeFn, PromptKind};
use crate::graphemes::{is_line_ending, next_grapheme, prev_grapheme};
use crate::keymap::{Key, Keymaps};
use crate::layout::{Dir, FloatRect};
use crate::movement::{self, WordTarget};
use crate::selection::{Range, Selection};
use crate::transaction::{Assoc, ChangeSet, Transaction};

type R = Result<(), String>;

const COMMANDS: &[(&str, &str, NativeFn)] = &[
    ("move.left", "move left", |e, _| {
        motion(e, |t, r, n, x| movement::move_horizontal(t, r, false, n, x))
    }),
    ("move.right", "move right", |e, _| {
        motion(e, |t, r, n, x| movement::move_horizontal(t, r, true, n, x))
    }),
    ("move.up", "move up", |e, _| vertical(e, false)),
    ("move.down", "move down", |e, _| vertical(e, true)),
    ("fold.create", "fold the selected lines", |e, _| {
        let t = e.text().clone();
        let ranges: Vec<_> = e.selection().iter().copied().collect();
        let buf = e.buffer_mut();
        for r in ranges {
            let first = t.char_to_line(r.from());
            let last = t.char_to_line(r.to().saturating_sub(1).max(r.from()));
            buf.add_fold(first, last, true);
        }
        let first = t.char_to_line(e.selection().primary().from());
        e.set_selection(Selection::point(t.line_to_char(first)));
        Ok(())
    }),
    ("fold.toggle", "open or close the fold here", |e, _| {
        fold_here(e, None)
    }),
    ("fold.open", "open the fold here", |e, _| {
        fold_here(e, Some(false))
    }),
    ("fold.close", "close the fold here", |e, _| {
        fold_here(e, Some(true))
    }),
    ("fold.open_all", "open every fold", |e, _| {
        e.buffer_mut().set_all_folds(false);
        Ok(())
    }),
    ("fold.close_all", "close every fold", |e, _| {
        e.buffer_mut().set_all_folds(true);
        Ok(())
    }),
    ("move.word.next_start", "next word start", |e, _| {
        word(e, WordTarget::NextStart)
    }),
    ("move.word.prev_start", "previous word start", |e, _| {
        word(e, WordTarget::PrevStart)
    }),
    ("move.word.next_end", "next word end", |e, _| {
        word(e, WordTarget::NextEnd)
    }),
    ("move.WORD.next_start", "next WORD start", |e, _| {
        word(e, WordTarget::NextLongStart)
    }),
    ("move.WORD.prev_start", "previous WORD start", |e, _| {
        word(e, WordTarget::PrevLongStart)
    }),
    ("move.WORD.next_end", "next WORD end", |e, _| {
        word(e, WordTarget::NextLongEnd)
    }),
    ("move.line.start", "line start", |e, _| {
        line_pos(e, |t, l| t.line_to_char(l))
    }),
    ("move.line.end", "line end", |e, _| {
        line_pos(e, |t, l| {
            let (s, end) = (t.line_to_char(l), movement::line_end(t, l));
            if end > s {
                prev_grapheme(t, end)
            } else {
                s
            }
        })
    }),
    ("move.line.first_nonblank", "first non-blank", |e, _| {
        line_pos(e, movement::first_nonblank)
    }),
    ("goto.file.start", "file start (or line N)", |e, _| {
        let line = e.count.take().unwrap_or(1);
        goto_line(e, line)
    }),
    ("goto.file.end", "last line", |e, _| {
        let n = movement::line_count(e.text().slice(..));
        goto_line(e, n)
    }),
    ("goto.line", "go to line", |e, a| {
        let n = a
            .first()
            .and_then(|s| s.parse().ok())
            .or(e.count.take())
            .unwrap_or(1);
        goto_line(e, n)
    }),
    ("find.next_char", "find char", |e, a| {
        find(e, a, "find.next_char", true, false)
    }),
    ("find.till_char", "till char", |e, a| {
        find(e, a, "find.till_char", true, true)
    }),
    ("find.prev_char", "find char backward", |e, a| {
        find(e, a, "find.prev_char", false, false)
    }),
    ("find.till_prev_char", "till char backward", |e, a| {
        find(e, a, "find.till_prev_char", false, true)
    }),
    ("select.line", "select line", |e, _| select_line(e)),
    ("select.all", "select all", |e, _| {
        let len = e.text().len_chars();
        e.set_selection(Selection::single(0, len));
        Ok(())
    }),
    ("select.regex", "select regex matches", |e, a| {
        select_regex(e, a)
    }),
    (
        "split.selection.lines",
        "split selection on lines",
        |e, _| split_lines(e),
    ),
    ("select.collapse", "collapse selection", |e, _| {
        let t = e.text().clone();
        let s = e
            .selection()
            .transform(|r| r.put_cursor(t.slice(..), r.cursor(t.slice(..)), false));
        e.set_selection(s);
        Ok(())
    }),
    ("select.flip", "flip selection direction", |e, _| {
        let s = e.selection().transform(|r| r.flip());
        e.set_selection(s);
        Ok(())
    }),
    (
        "select.keep_primary",
        "keep only primary selection",
        |e, _| {
            let s = e.selection().clone().into_primary();
            e.set_selection(s);
            Ok(())
        },
    ),
    ("cursor.copy_below", "add cursor below", |e, _| {
        copy_vertical(e, true)
    }),
    ("cursor.copy_above", "add cursor above", |e, _| {
        copy_vertical(e, false)
    }),
    ("search.forward", "search", |e, a| search(e, a)),
    ("search.next", "next search match", |e, _| {
        repeat(e, 0, |e| search_step(e, true))
    }),
    ("search.prev", "previous search match", |e, _| {
        repeat(e, 0, |e| search_step(e, false))
    }),
    ("edit.delete", "delete selection", |e, _| {
        delete(e)?;
        leave_select(e);
        Ok(())
    }),
    ("edit.change", "change selection", |e, _| change(e)),
    ("edit.yank", "yank selection", |e, _| {
        let n = yank(e);
        e.info(format!("yanked {n} selection(s)"));
        leave_select(e);
        Ok(())
    }),
    ("edit.paste_after", "paste after", |e, _| {
        repeat(e, 0, |e| paste(e, true))
    }),
    ("edit.paste_before", "paste before", |e, _| {
        repeat(e, 0, |e| paste(e, false))
    }),
    ("edit.replace", "replace with char", |e, a| replace(e, a)),
    ("edit.toggle_case", "toggle case", |e, _| {
        map_selected_text(e, |s| {
            s.chars()
                .map(|c| {
                    if c.is_uppercase() {
                        c.to_lowercase().collect::<String>()
                    } else {
                        c.to_uppercase().collect()
                    }
                })
                .collect()
        })
    }),
    ("edit.open_below", "open line below", |e, _| {
        open_line(e, true)
    }),
    ("edit.open_above", "open line above", |e, _| {
        open_line(e, false)
    }),
    ("edit.indent", "indent", |e, _| {
        repeat(e, 0, |e| indent(e, true))
    }),
    ("edit.unindent", "unindent", |e, _| {
        repeat(e, 0, |e| indent(e, false))
    }),
    // `4J` joins four lines: three joins
    ("edit.join", "join lines", |e, _| repeat(e, 1, join)),
    ("edit.undo", "undo", |e, _| {
        let n = e.take_count();
        for _ in 0..n {
            if !e.undo() {
                break;
            }
        }
        Ok(())
    }),
    ("edit.redo", "redo", |e, _| {
        let n = e.take_count();
        for _ in 0..n {
            if !e.redo() {
                break;
            }
        }
        Ok(())
    }),
    (
        "history.earlier",
        "go back in the undo tree (count or time: 10m)",
        |e, a| e.time_travel(a.first().map(String::as_str), true),
    ),
    (
        "history.later",
        "go forward in the undo tree (count or time: 10m)",
        |e, a| e.time_travel(a.first().map(String::as_str), false),
    ),
    ("mode.insert", "insert before selection", |e, _| {
        let s = e.selection().transform(|r| Range::new(r.to(), r.from()));
        e.set_selection(s);
        e.set_mode(Mode::Insert);
        Ok(())
    }),
    ("mode.append", "append after selection", |e, _| {
        let t = e.text().clone();
        let len = t.len_chars();
        let s = e.selection().transform(|r| {
            if r.to() >= len {
                Range::point(len)
            } else {
                Range::new(r.from(), next_grapheme(t.slice(..), r.to()))
            }
        });
        e.set_selection(s);
        e.set_mode(Mode::Insert);
        e.insert_append = true;
        Ok(())
    }),
    ("mode.insert_line_start", "insert at line start", |e, _| {
        line_pos_raw(e, movement::first_nonblank);
        e.set_mode(Mode::Insert);
        Ok(())
    }),
    ("mode.append_line_end", "append at line end", |e, _| {
        line_pos_raw(e, movement::line_end);
        e.set_mode(Mode::Insert);
        e.insert_append = true;
        Ok(())
    }),
    ("mode.normal", "normal mode", |e, _| {
        e.pending_keys.clear();
        if e.mode == Mode::Insert && std::mem::take(&mut e.insert_append) {
            let t = e.text().clone();
            let ts = t.slice(..);
            let s = e.selection().transform(|r| {
                if r.anchor < r.head && next_grapheme(ts, r.anchor) < r.head {
                    Range::new(r.anchor, prev_grapheme(ts, r.head))
                } else {
                    // A cursor left on a line ending (after `A`, `o`, `O`)
                    // moves back onto the last char typed.
                    let c = r.cursor(ts);
                    let on_eol =
                        c >= ts.len_chars() || crate::graphemes::is_line_ending(ts.char(c));
                    let line_start = ts.line_to_char(ts.char_to_line(c.min(ts.len_chars())));
                    if on_eol && c > line_start {
                        Range::point(prev_grapheme(ts, c))
                    } else {
                        r
                    }
                }
            });
            e.set_selection(s);
        }
        e.set_mode(Mode::Normal);
        Ok(())
    }),
    (
        "keys.toggle",
        "show the keys you press, for demos (show_keys)",
        |e, _| {
            e.options.show_keys = !e.options.show_keys;
            Ok(())
        },
    ),
    ("mode.select", "toggle select mode", |e, _| {
        let m = if e.mode == Mode::Select {
            Mode::Normal
        } else {
            Mode::Select
        };
        e.set_mode(m);
        Ok(())
    }),
    ("prompt.command", "command prompt", |e, _| {
        e.open_prompt(PromptKind::Command, ":");
        Ok(())
    }),
    ("insert.newline", "new line", |e, _| insert_newline(e)),
    ("insert.backspace", "delete char before cursor", |e, _| {
        insert_delete(e, false)
    }),
    ("insert.delete", "delete char under cursor", |e, _| {
        insert_delete(e, true)
    }),
    ("insert.tab", "insert indent", |e, _| {
        let s = " ".repeat(e.options.tab_width as usize);
        e.insert_text(&s);
        Ok(())
    }),
    ("file.save", "save file", |e, a| save(e, a, false)),
    (
        "file.save_force",
        "save even if the file changed on disk or is read-only",
        |e, a| save(e, a, true),
    ),
    ("file.quit", "close window / quit", |e, _| quit(e)),
    ("file.quit_force", "quit without saving", |e, _| {
        e.should_quit = true;
        Ok(())
    }),
    ("file.write_quit", "save and quit", |e, a| {
        save(e, a, false)?;
        quit(e)
    }),
    (
        "file.write_quit_force",
        "save (even over changes on disk) and quit",
        |e, a| {
            save(e, a, true)?;
            quit(e)
        },
    ),
    ("file.open", "open file", |e, a| {
        let p = a.first().ok_or("usage: :open <path>")?;
        e.open(std::path::Path::new(p))
            .map(|_| ())
            .map_err(|err| format!("{p}: {err}"))
    }),
    ("buffer.next", "next buffer", |e, _| cycle_buffer(e, true)),
    ("buffer.prev", "previous buffer", |e, _| {
        cycle_buffer(e, false)
    }),
    ("buffer.close", "close buffer", |e, _| close_buffer(e)),
    ("window.split_v", "split side by side", |e, _| {
        e.split(Dir::Vertical);
        Ok(())
    }),
    ("window.split_h", "split stacked", |e, _| {
        e.split(Dir::Horizontal);
        Ok(())
    }),
    ("window.close", "close window", |e, _| e.close_view()),
    ("window.focus_next", "next window", |e, _| {
        let views = e.layout.views();
        let i = views.iter().position(|v| *v == e.focus).unwrap_or(0);
        e.focus = views[(i + 1) % views.len()];
        Ok(())
    }),
    ("window.only", "close other windows", |e, _| {
        let keep = e.focus;
        e.layout.only(keep);
        e.views.retain(|id, _| *id == keep);
        Ok(())
    }),
    ("float.open_scratch", "scratch float", |e, _| {
        let buf = e.new_buffer(ropey::Rope::new(), None);
        let view = e.alloc_view_for(buf);
        let parent = e.focus;
        e.layout
            .open_float(parent, FloatRect::centered(60, 60), view);
        e.focus = view;
        Ok(())
    }),
    ("float.close", "close float", |e, _| {
        let tiled = e.layout.tiled_views();
        if tiled.contains(&e.focus) {
            return Err("not in a float".into());
        }
        e.close_view()
    }),
];

/// A built-in command's function, even when a host or Lua command has
/// replaced it by name (format-on-save wraps `file.save`).
pub fn native(name: &str) -> Option<NativeFn> {
    COMMANDS.iter().find(|c| c.0 == name).map(|c| c.2)
}

pub fn register(ed: &mut Editor) {
    for (name, desc, f) in COMMANDS {
        ed.commands.define(name, desc, Handler::Native(*f));
    }
}

/// Normal-mode bindings (key notation, command). Select mode gets the same
/// set with `v` returning to normal.
pub const NORMAL_KEYS: &[(&str, &str)] = &[
    ("h", "move.left"),
    ("<left>", "move.left"),
    ("l", "move.right"),
    ("<right>", "move.right"),
    ("k", "move.up"),
    ("<up>", "move.up"),
    ("j", "move.down"),
    ("<down>", "move.down"),
    ("w", "move.word.next_start"),
    ("b", "move.word.prev_start"),
    ("e", "move.word.next_end"),
    ("W", "move.WORD.next_start"),
    ("B", "move.WORD.prev_start"),
    ("E", "move.WORD.next_end"),
    ("gh", "move.line.start"),
    ("<home>", "move.line.start"),
    ("gl", "move.line.end"),
    ("<end>", "move.line.end"),
    ("gs", "move.line.first_nonblank"),
    ("gg", "goto.file.start"),
    ("zf", "fold.create"),
    ("zo", "fold.open"),
    ("zc", "fold.close"),
    ("za", "fold.toggle"),
    ("zR", "fold.open_all"),
    ("zM", "fold.close_all"),
    ("ge", "goto.file.end"),
    ("G", "goto.line"),
    ("f", "find.next_char"),
    ("t", "find.till_char"),
    ("F", "find.prev_char"),
    ("T", "find.till_prev_char"),
    ("x", "select.line"),
    ("%", "select.all"),
    ("s", "select.regex"),
    ("<A-s>", "split.selection.lines"),
    (";", "select.collapse"),
    ("<A-;>", "select.flip"),
    (",", "select.keep_primary"),
    ("C", "cursor.copy_below"),
    ("<A-C>", "cursor.copy_above"),
    ("/", "search.forward"),
    ("n", "search.next"),
    ("N", "search.prev"),
    ("d", "edit.delete"),
    ("c", "edit.change"),
    ("y", "edit.yank"),
    ("p", "edit.paste_after"),
    ("P", "edit.paste_before"),
    ("r", "edit.replace"),
    ("~", "edit.toggle_case"),
    ("o", "edit.open_below"),
    ("O", "edit.open_above"),
    ("<gt>", "edit.indent"),
    ("<lt>", "edit.unindent"),
    ("J", "edit.join"),
    ("u", "edit.undo"),
    ("U", "edit.redo"),
    ("i", "mode.insert"),
    ("a", "mode.append"),
    ("I", "mode.insert_line_start"),
    ("A", "mode.append_line_end"),
    ("v", "mode.select"),
    ("<esc>", "mode.normal"),
    (":", "prompt.command"),
    ("<C-w>v", "window.split_v"),
    ("<C-w>s", "window.split_h"),
    ("<C-w>w", "window.focus_next"),
    ("<C-w>q", "window.close"),
    ("<C-w>o", "window.only"),
    ("<space>wv", "window.split_v"),
    ("<space>ws", "window.split_h"),
    ("<space>ww", "window.focus_next"),
    ("<space>wq", "window.close"),
    ("<space>wo", "window.only"),
    ("<space>F", "float.open_scratch"),
    ("<space>q", "float.close"),
];

pub const INSERT_KEYS: &[(&str, &str)] = &[
    ("<esc>", "mode.normal"),
    ("<ret>", "insert.newline"),
    ("<bs>", "insert.backspace"),
    ("<del>", "insert.delete"),
    ("<tab>", "insert.tab"),
    ("<S-tab>", "edit.unindent"),
    ("<left>", "move.left"),
    ("<right>", "move.right"),
    ("<up>", "move.up"),
    ("<down>", "move.down"),
];

/// The default keymap as data; tests use it without Lua.
pub fn test_defaults() -> Keymaps {
    let mut km = Keymaps::default();
    for mode in ["normal", "select"] {
        for (keys, cmd) in NORMAL_KEYS {
            km.set(mode, &Key::parse_seq(keys).expect("valid default key"), cmd);
        }
    }
    km.set("select", &Key::parse_seq("v").unwrap(), "mode.normal");
    for (keys, cmd) in INSERT_KEYS {
        km.set("insert", &Key::parse_seq(keys).unwrap(), cmd);
    }
    km
}

// ---- helpers ---------------------------------------------------------------

fn motion(e: &mut Editor, f: impl Fn(RopeSlice, Range, usize, bool) -> Range) -> R {
    let n = e.take_count();
    let extend = e.mode == Mode::Select;
    let t = e.text().clone();
    let s = e.selection().transform(|r| f(t.slice(..), r, n, extend));
    e.set_selection(s);
    Ok(())
}

/// `j`/`k`: each cursor keeps its display column, and remembers it across
/// shorter lines while `j`/`k` are pressed in a row.
fn vertical(e: &mut Editor, down: bool) -> R {
    let n = e.take_count();
    let extend = e.mode == Mode::Select;
    let tab = e.options.tab_width.max(1) as usize;
    let t = e.text().clone();
    let t = t.slice(..);
    let sel = e.selection().clone();
    let cursors: Vec<usize> = sel.ranges().iter().map(|r| r.cursor(t)).collect();
    let cols = match &e.sticky_cols {
        Some((at, cols)) if *at == cursors => cols.clone(),
        _ => cursors
            .iter()
            .map(|&c| movement::display_col(t, c, tab))
            .collect(),
    };
    let ranges = sel
        .ranges()
        .iter()
        .zip(&cols)
        .map(|(r, &c)| movement::move_vertical(t, *r, down, n, extend, c, tab))
        .collect();
    e.set_selection(Selection::new(ranges, sel.primary_index()));
    step_over_folds(e, down, &cols)?;
    let t = e.text().slice(..);
    let at = e.selection().ranges().iter().map(|r| r.cursor(t)).collect();
    e.sticky_cols = Some((at, cols));
    Ok(())
}

/// After moving up or down: a cursor inside a closed fold keeps going, so
/// a fold counts as one line.
fn step_over_folds(e: &mut Editor, down: bool, cols: &[usize]) -> R {
    if e.buffer().folds.is_empty() {
        return Ok(());
    }
    let extend = e.mode == Mode::Select;
    let tab = e.options.tab_width.max(1) as usize;
    let t = e.text().clone();
    let spans = e.buffer().closed_spans();
    let mut i = 0;
    let s = e.selection().transform(|mut r| {
        let col = cols.get(i).copied().unwrap_or(0);
        i += 1;
        let line = |r: Range| t.char_to_line(r.cursor(t.slice(..)));
        while crate::fold::shown(&spans, line(r)) != line(r) {
            let next = movement::move_vertical(t.slice(..), r, down, 1, extend, col, tab);
            if line(next) == line(r) {
                break;
            }
            r = next;
        }
        r
    });
    e.set_selection(s);
    Ok(())
}

/// The fold at the cursor's line, after closing it puts the cursor on its
/// first line.
fn fold_here(e: &mut Editor, closed: Option<bool>) -> R {
    let t = e.text().clone();
    let line = t.char_to_line(e.selection().primary().cursor(t.slice(..)));
    if !e.buffer_mut().set_fold(line, closed) {
        return Err("no fold here".into());
    }
    if e.buffer().hidden(line) {
        let first = (0..line)
            .rev()
            .find(|l| !e.buffer().hidden(*l))
            .unwrap_or(0);
        e.set_selection(Selection::point(t.line_to_char(first)));
    }
    Ok(())
}

fn word(e: &mut Editor, target: WordTarget) -> R {
    motion(e, |t, r, n, extend| {
        let w = movement::word_move(t, r, n, target);
        if extend {
            r.put_cursor(t, w.cursor(t), true)
        } else {
            w
        }
    })
}

fn line_pos(e: &mut Editor, f: impl Fn(RopeSlice, usize) -> usize) -> R {
    let extend = e.mode == Mode::Select;
    let t = e.text().clone();
    let t = t.slice(..);
    let s = e.selection().transform(|r| {
        let line = t.char_to_line(r.cursor(t));
        r.put_cursor(t, f(t, line), extend)
    });
    e.set_selection(s);
    Ok(())
}

/// Puts a bare point (no width) at `f(line)` for each range.
fn line_pos_raw(e: &mut Editor, f: impl Fn(RopeSlice, usize) -> usize) {
    let t = e.text().clone();
    let t = t.slice(..);
    let s = e
        .selection()
        .transform(|r| Range::point(f(t, t.char_to_line(r.cursor(t)))));
    e.set_selection(s);
}

fn goto_line(e: &mut Editor, line: usize) -> R {
    let t = e.text().clone();
    let t = t.slice(..);
    let last = movement::line_count(t).saturating_sub(1);
    let l = line.saturating_sub(1).min(last);
    let pos = t.line_to_char(l);
    let extend = e.mode == Mode::Select;
    let s = e.selection().transform(|r| r.put_cursor(t, pos, extend));
    e.set_selection(s.into_primary());
    Ok(())
}

fn find(e: &mut Editor, a: &Args, name: &str, forward: bool, till: bool) -> R {
    let Some(ch) = a.first().and_then(|s| s.chars().next()) else {
        e.await_char = Some(name.to_string());
        return Ok(());
    };
    let n = e.take_count();
    let extend = e.mode == Mode::Select;
    let t = e.text().clone();
    let t = t.slice(..);
    let s = e.selection().transform(|r| {
        let c = r.cursor(t);
        match movement::find_char(t, c, ch, forward, till, n) {
            Some(p) if extend => r.put_cursor(t, p, true),
            Some(p) if forward => Range::new(c, next_grapheme(t, p)),
            Some(p) => Range::new(next_grapheme(t, c), p),
            None => r,
        }
    });
    e.set_selection(s);
    Ok(())
}

fn select_line(e: &mut Editor) -> R {
    let n = e.take_count();
    let t = e.text().clone();
    let t = t.slice(..);
    let len = t.len_chars();
    let line_start = |l: usize| {
        if l >= t.len_lines() {
            len
        } else {
            t.line_to_char(l)
        }
    };
    let s = e.selection().transform(|r| {
        let start_line = t.char_to_line(r.from());
        let end_line = t.char_to_line(r.to().saturating_sub(1).max(r.from()));
        let (start, end) = (line_start(start_line), line_start(end_line + 1));
        let mut last = end_line + 1;
        if r.from() == start && r.to() == end && r.to() > r.from() {
            last = last.saturating_add(n);
        } else {
            last = last.saturating_add(n - 1);
        }
        Range::new(start, line_start(last))
    });
    e.set_selection(s);
    Ok(())
}

fn select_regex(e: &mut Editor, a: &Args) -> R {
    let Some(pat) = a.first() else {
        e.open_prompt(
            PromptKind::Input {
                command: "select.regex".into(),
            },
            "select:",
        );
        return Ok(());
    };
    let re = regex::RegexBuilder::new(pat)
        .multi_line(true)
        .build()
        .map_err(|err| format!("invalid regex: {err}"))?;
    let t = e.text().clone();
    let mut ranges = Vec::new();
    for r in e.selection().iter() {
        let base = t.char_to_byte(r.from());
        let hay = t.slice(r.from()..r.to()).to_string();
        for m in re.find_iter(&hay) {
            if m.start() == m.end() {
                continue;
            }
            ranges.push(Range::new(
                t.byte_to_char(base + m.start()),
                t.byte_to_char(base + m.end()),
            ));
        }
    }
    if ranges.is_empty() {
        return Err("no matches".into());
    }
    e.set_selection(Selection::new(ranges, 0));
    Ok(())
}

fn split_lines(e: &mut Editor) -> R {
    let t = e.text().clone();
    let t = t.slice(..);
    let mut ranges = Vec::new();
    for r in e.selection().iter() {
        let mut start = r.from();
        for i in r.from()..r.to() {
            if is_line_ending(t.char(i)) {
                if i > start {
                    ranges.push(Range::new(start, i));
                }
                start = i + 1;
            }
        }
        if r.to() > start {
            ranges.push(Range::new(start, r.to()));
        }
    }
    if !ranges.is_empty() {
        e.set_selection(Selection::new(ranges, 0));
    }
    Ok(())
}

fn copy_vertical(e: &mut Editor, down: bool) -> R {
    let n = e.take_count();
    let t = e.text().clone();
    let t = t.slice(..);
    let last = movement::line_count(t).saturating_sub(1);
    let sel = e.selection().clone();
    let at = |pos: usize| {
        let l = t.char_to_line(pos.min(t.len_chars()));
        (l, pos - t.line_to_char(l))
    };
    let place = |l: usize, c: usize| (t.line_to_char(l) + c).min(movement::line_end(t, l));
    let shift = |l: usize| {
        if down {
            (l < last).then(|| l + 1)
        } else {
            l.checked_sub(1)
        }
    };
    // Copy a range onto the next line using the chars it covers (not the
    // raw head, which for a range ending on `\n` is on the next line).
    let copy = |r: &Range| -> Option<Range> {
        let first = if r.is_backward() { r.head } else { r.from() };
        let last_char = r.cursor(t).max(first);
        let (first, last_char) = if r.is_backward() {
            (r.head, prev_grapheme(t, r.anchor).max(r.head))
        } else {
            (first, last_char)
        };
        let ((fl, fc), (ll, lc)) = (at(first), at(last_char));
        let (fl2, ll2) = (shift(fl)?, shift(ll)?);
        let (a, b) = (place(fl2, fc), place(ll2, lc));
        let end = next_grapheme(t, b).max(a);
        Some(if r.is_backward() {
            Range::new(end, a)
        } else {
            Range::new(a, end)
        })
    };
    let mut ranges: Vec<Range> = sel.ranges().to_vec();
    let mut primary = sel.primary_index();
    let mut frontier: Vec<(Range, bool)> = sel
        .iter()
        .enumerate()
        .map(|(i, r)| (*r, i == primary))
        .collect();
    for _ in 0..n {
        let mut next = Vec::new();
        for (r, is_primary) in &frontier {
            if let Some(nr) = copy(r) {
                if *is_primary {
                    primary = ranges.len();
                }
                ranges.push(nr);
                next.push((nr, *is_primary));
            }
        }
        if next.is_empty() {
            break;
        }
        frontier = next;
    }
    e.set_selection(Selection::new(ranges, primary));
    Ok(())
}

fn search(e: &mut Editor, a: &Args) -> R {
    let Some(pat) = a.first() else {
        e.open_prompt(
            PromptKind::Input {
                command: "search.forward".into(),
            },
            "search:",
        );
        return Ok(());
    };
    regex::RegexBuilder::new(pat)
        .multi_line(true)
        .build()
        .map_err(|err| format!("invalid regex: {err}"))?;
    e.last_search = Some(pat.clone());
    search_step(e, true)
}

fn search_step(e: &mut Editor, forward: bool) -> R {
    let pat = e.last_search.clone().ok_or("no search pattern (use /)")?;
    let re = regex::RegexBuilder::new(&pat)
        .multi_line(true)
        .build()
        .map_err(|err| err.to_string())?;
    let t = e.text().clone();
    let hay = t.to_string();
    let prim = e.selection().primary();
    let (from_b, to_b) = (t.char_to_byte(prim.from()), t.char_to_byte(prim.to()));
    let matches: Vec<_> = re
        .find_iter(&hay)
        .filter(|m| m.start() != m.end())
        .collect();
    if matches.is_empty() {
        return Err(format!("no matches for {pat}"));
    }
    let m = if forward {
        matches
            .iter()
            .find(|m| m.start() >= to_b)
            .or(matches.first())
    } else {
        matches
            .iter()
            .rev()
            .find(|m| m.end() <= from_b)
            .or(matches.last())
    }
    .unwrap();
    let (start, end) = (t.byte_to_char(m.start()), t.byte_to_char(m.end()));
    if e.mode == Mode::Select {
        // select mode extends, as movements do: the primary keeps its
        // anchor and reaches over the match
        let mut ranges = e.selection().ranges().to_vec();
        let i = e.selection().primary_index();
        let anchor = ranges[i].anchor;
        ranges[i] = if end > anchor {
            Range::new(anchor.min(start), end)
        } else {
            Range::new(anchor, start)
        };
        e.set_selection(Selection::new(ranges, i));
    } else {
        e.set_selection(Selection::single(start, end));
    }
    Ok(())
}

/// An action ends select mode, as in Helix.
fn leave_select(e: &mut Editor) {
    if e.mode == Mode::Select {
        e.set_mode(Mode::Normal);
    }
}

/// Copies selected text into the default register; returns the count.
fn yank(e: &mut Editor) -> usize {
    let t = e.text().clone();
    let frags: Vec<String> = e
        .selection()
        .iter()
        .map(|r| t.slice(r.from()..r.to()).to_string())
        .collect();
    let n = frags.len();
    e.registers.insert('"', frags);
    n
}

fn delete(e: &mut Editor) -> R {
    yank(e);
    let t = e.text().clone();
    let changes: Vec<_> = e
        .selection()
        .iter()
        .map(|r| (r.from(), r.to(), None))
        .collect();
    e.apply(Transaction::change(&t, changes));
    Ok(())
}

/// Runs `f` as many times as the count says, less `fewer` (at least once).
fn repeat(e: &mut Editor, fewer: usize, f: impl Fn(&mut Editor) -> R) -> R {
    let n = e.take_count().saturating_sub(fewer).max(1);
    for _ in 0..n {
        f(e)?;
    }
    Ok(())
}

/// Deletes the selections and enters insert mode. Whole lines keep their
/// line ending, so `xc` replaces a line instead of joining the next one.
fn change(e: &mut Editor) -> R {
    yank(e);
    let t = e.text().clone();
    let ts = t.slice(..);
    let changes: Vec<_> = e
        .selection()
        .iter()
        .map(|r| {
            let (from, mut to) = (r.from(), r.to());
            let whole_line = to > from
                && ts.char(to - 1) == '\n'
                && ts.line_to_char(ts.char_to_line(from)) == from;
            if whole_line {
                to -= 1;
                if to > from && ts.char(to - 1) == '\r' {
                    to -= 1;
                }
            }
            (from, to, None)
        })
        .collect();
    e.apply(Transaction::change(&t, changes));
    e.set_mode(Mode::Insert);
    Ok(())
}

fn paste(e: &mut Editor, after: bool) -> R {
    let frags = e.registers.get(&'"').cloned().unwrap_or_default();
    if frags.is_empty() {
        return Err("nothing to paste".into());
    }
    let t = e.text().clone();
    let ts = t.slice(..);
    let len = t.len_chars();
    let sel = e.selection().clone();
    let mut changes: Vec<(usize, usize, Option<String>)> = Vec::new();
    for (i, r) in sel.iter().enumerate() {
        let mut frag = if frags.len() == sel.len() {
            frags[i].clone()
        } else {
            frags.join("\n")
        };
        let linewise = frag.ends_with('\n');
        let pos = match (linewise, after) {
            (true, true) => {
                let l = ts.char_to_line(r.to().saturating_sub(1).max(r.from()));
                if l + 1 >= ts.len_lines() {
                    if len > 0 && t.char(len - 1) != '\n' {
                        frag = format!("\n{}", frag.trim_end_matches('\n'));
                    }
                    len
                } else {
                    ts.line_to_char(l + 1)
                }
            }
            (true, false) => ts.line_to_char(ts.char_to_line(r.from())),
            (false, true) => r.to(),
            (false, false) => r.from(),
        };
        changes.push((pos, pos, Some(frag)));
    }
    changes.sort_by_key(|c| c.0);
    changes.dedup_by_key(|c| c.0);
    let cs = ChangeSet::from_changes(len, changes.clone());
    let ranges = changes
        .iter()
        .map(|(p, _, s)| {
            let start = cs.map_pos(*p, Assoc::Before);
            Range::new(start, start + s.as_ref().map_or(0, |s| s.chars().count()))
        })
        .collect();
    e.apply(Transaction {
        changes: cs,
        selection: Some(Selection::new(ranges, sel.primary_index())),
    });
    Ok(())
}

fn map_selected_text(e: &mut Editor, f: impl Fn(&str) -> String) -> R {
    let t = e.text().clone();
    let sel = e.selection().clone();
    let changes: Vec<_> = sel
        .iter()
        .map(|r| {
            (
                r.from(),
                r.to(),
                Some(f(&t.slice(r.from()..r.to()).to_string())),
            )
        })
        .collect();
    let txn = Transaction::change(&t, changes);
    // Map from/to explicitly so the replaced text stays selected.
    let new_sel = sel.with_ranges(
        sel.iter()
            .map(|r| {
                let from = txn.changes.map_pos(r.from(), Assoc::Before);
                let to = txn.changes.map_pos(r.to(), Assoc::Before).max(from);
                if r.is_backward() {
                    Range::new(to, from)
                } else {
                    Range::new(from, to)
                }
            })
            .collect(),
    );
    e.apply(txn.with_selection(new_sel));
    Ok(())
}

fn replace(e: &mut Editor, a: &Args) -> R {
    let Some(ch) = a.first().cloned() else {
        e.await_char = Some("edit.replace".into());
        return Ok(());
    };
    use unicode_segmentation::UnicodeSegmentation;
    map_selected_text(e, |s| {
        s.graphemes(true)
            .map(|g| {
                if g.chars().all(is_line_ending) {
                    g.to_string()
                } else {
                    ch.clone()
                }
            })
            .collect()
    })
}

fn line_indent(t: RopeSlice, line: usize) -> String {
    t.line(line)
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect()
}

fn open_line(e: &mut Editor, below: bool) -> R {
    let t = e.text().clone();
    let ts = t.slice(..);
    let sel = e.selection().clone();
    let mut lines: Vec<usize> = sel
        .iter()
        .map(|r| {
            ts.char_to_line(if below {
                r.to().saturating_sub(1).max(r.from())
            } else {
                r.from()
            })
        })
        .collect();
    lines.dedup();
    let mut changes = Vec::new();
    for l in &lines {
        let indent = line_indent(ts, *l);
        let nl = if ts.line(*l).to_string().ends_with("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        if below {
            changes.push((
                movement::line_end(ts, *l),
                movement::line_end(ts, *l),
                Some(format!("{nl}{indent}")),
            ));
        } else {
            let s = ts.line_to_char(*l);
            changes.push((s, s, Some(format!("{indent}{nl}"))));
        }
    }
    let cs = ChangeSet::from_changes(t.len_chars(), changes.clone());
    let ranges = changes
        .iter()
        .map(|(p, _, s)| {
            let s = s.as_ref().unwrap();
            let start = cs.map_pos(*p, Assoc::Before);
            let nl_len = if s.contains("\r\n") { 2 } else { 1 };
            let cursor = if below {
                start + s.chars().count()
            } else {
                start + s.chars().count() - nl_len
            };
            Range::point(cursor)
        })
        .collect();
    e.apply(Transaction {
        changes: cs,
        selection: Some(Selection::new(ranges, 0)),
    });
    e.set_mode(Mode::Insert);
    e.insert_append = true;
    Ok(())
}

fn selected_lines(e: &Editor) -> Vec<usize> {
    let t = e.text().slice(..);
    let mut lines = Vec::new();
    for r in e.selection().iter() {
        let a = t.char_to_line(r.from());
        let b = t.char_to_line(r.to().saturating_sub(1).max(r.from()));
        lines.extend(a..=b);
    }
    lines.sort_unstable();
    lines.dedup();
    lines
}

fn indent(e: &mut Editor, more: bool) -> R {
    let width = e.options.tab_width as usize;
    let t = e.text().clone();
    let ts = t.slice(..);
    let mut changes = Vec::new();
    for l in selected_lines(e) {
        let s = ts.line_to_char(l);
        if more {
            if movement::line_end(ts, l) > s {
                changes.push((s, s, Some(" ".repeat(width))));
            }
        } else {
            let ind = line_indent(ts, l);
            let remove = if ind.starts_with('\t') {
                1
            } else {
                ind.chars().take(width).take_while(|c| *c == ' ').count()
            };
            if remove > 0 {
                changes.push((s, s + remove, None));
            }
        }
    }
    e.apply(Transaction::change(&t, changes));
    Ok(())
}

fn join(e: &mut Editor) -> R {
    let t = e.text().clone();
    let ts = t.slice(..);
    let last = movement::line_count(ts).saturating_sub(1);
    // Per range: a one-line range joins with the next line; a multi-line
    // range joins its own lines.
    let mut lines = Vec::new();
    for r in e.selection().iter() {
        let a = ts.char_to_line(r.from());
        let b = ts.char_to_line(r.to().saturating_sub(1).max(r.from()));
        if a == b {
            lines.push(a);
        } else {
            lines.extend(a..b);
        }
    }
    lines.sort_unstable();
    lines.dedup();
    let mut changes = Vec::new();
    for l in lines {
        if l >= last {
            continue;
        }
        let end = movement::line_end(ts, l);
        let nb = movement::first_nonblank(ts, l + 1);
        let next_empty = nb == movement::line_end(ts, l + 1);
        changes.push((
            end,
            nb,
            Some(if next_empty {
                String::new()
            } else {
                " ".into()
            }),
        ));
    }
    e.apply(Transaction::change(&t, changes));
    Ok(())
}

fn insert_newline(e: &mut Editor) -> R {
    let t = e.text().clone();
    let ts = t.slice(..);
    let sel = e.selection().clone();
    let mut points: Vec<usize> = sel.iter().map(|r| r.cursor(ts)).collect();
    points.sort_unstable();
    points.dedup();
    let changes: Vec<_> = points
        .iter()
        .map(|p| {
            let indent = line_indent(ts, ts.char_to_line(*p));
            let col = p - ts.line_to_char(ts.char_to_line(*p));
            let indent: String = indent.chars().take(col).collect();
            // Match the line's own ending so CRLF files stay CRLF.
            let line = ts.line(ts.char_to_line(*p));
            let nl = if line.len_chars() >= 2 && line.char(line.len_chars() - 2) == '\r' {
                "\r\n"
            } else {
                "\n"
            };
            (*p, *p, Some(format!("{nl}{indent}")))
        })
        .collect();
    let cs = ChangeSet::from_changes(t.len_chars(), changes);
    let new_sel = sel.transform(|r| crate::editor::map_insert_range(&cs, r, ts));
    e.apply(Transaction {
        changes: cs,
        selection: Some(new_sel),
    });
    Ok(())
}

fn insert_delete(e: &mut Editor, forward: bool) -> R {
    let t = e.text().clone();
    let ts = t.slice(..);
    let mut spans: Vec<(usize, usize)> = e
        .selection()
        .iter()
        .map(|r| {
            let c = r.cursor(ts);
            if forward {
                (c, next_grapheme(ts, c))
            } else {
                crate::pairs::backspace_span(e, ts, c).unwrap_or((prev_grapheme(ts, c), c))
            }
        })
        .filter(|(a, b)| a < b)
        .collect();
    spans.sort_unstable();
    spans.dedup();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (a, b) in spans {
        match merged.last_mut() {
            Some(last) if a < last.1 => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    e.apply(Transaction::change(
        &t,
        merged.into_iter().map(|(a, b)| (a, b, None)),
    ));
    Ok(())
}

fn save(e: &mut Editor, a: &Args, force: bool) -> R {
    let target = match a.first() {
        Some(p) => {
            let path = std::path::Path::new(p);
            Some(if path.is_absolute() {
                path.to_path_buf()
            } else {
                std::env::current_dir()
                    .map_err(|e| e.to_string())?
                    .join(path)
            })
        }
        None => None,
    };
    let renamed = target.is_some() && target != e.buffer().path;
    let path = target
        .or_else(|| e.buffer().path.clone())
        .ok_or("no file name: use :w <path>")?;
    let shown = path.display().to_string();
    if !force {
        // Writing over a file another program changed since we read it.
        let known = if renamed { None } else { e.buffer().disk_mtime };
        if let (Some(known), Some(now)) = (known, crate::save::modified_time(&path)) {
            if now != known {
                return Err(format!(
                    "{shown} changed on disk since it was opened (:w! to overwrite it)"
                ));
            }
        }
        if renamed && std::fs::metadata(&path).is_ok_and(|m| m.is_file()) {
            return Err(format!("{shown} already exists (:w! to overwrite it)"));
        }
        crate::save::check_writable(&path).map_err(|err| format!("{shown}: {err}"))?;
    }
    if std::fs::metadata(&path).is_ok_and(|m| m.is_dir()) {
        return Err(format!("{shown} is a folder"));
    }
    let text = e.text().clone();
    crate::save::atomic_write(&path, &text).map_err(|err| format!("{shown}: {err}"))?;
    // Only a write that worked renames the buffer.
    let buf = e.buffer_mut();
    if buf.path.as_ref() != Some(&path) {
        if buf.syntax.is_none() {
            buf.syntax = crate::syntax::LanguageId::detect(&path, &buf.text)
                .and_then(|lang| crate::syntax::Syntax::new(lang, &buf.text));
        }
        buf.path = Some(path.clone());
    }
    buf.disk_mtime = crate::save::modified_time(&path);
    buf.history.mark_saved();
    buf.modified = false;
    let id = buf.id;
    e.events
        .push(crate::editor::EditorEvent::BufferSaved { buffer: id });
    e.info(format!("written {shown} ({} bytes)", text.len_bytes()));
    Ok(())
}

fn quit(e: &mut Editor) -> R {
    if e.layout.views().len() > 1 {
        return e.close_view();
    }
    if let Some(b) = e.buffers.values().find(|b| b.unsaved()) {
        return Err(format!(
            "unsaved changes in {} (:w to save, :q! to discard)",
            b.name()
        ));
    }
    let live: Vec<_> = e
        .buffers
        .values()
        .filter(|b| b.live)
        .map(|b| b.id)
        .collect();
    if !live.is_empty() && e.quit_warned != live {
        let s = if live.len() == 1 { "" } else { "es" };
        let live_n = live.len();
        e.quit_warned = live;
        return Err(format!(
            "{live_n} process{s} running: :q again stops them and quits"
        ));
    }
    e.should_quit = true;
    Ok(())
}

fn cycle_buffer(e: &mut Editor, forward: bool) -> R {
    let ids: Vec<_> = e.buffers.keys().copied().collect();
    let cur = e.view().buffer;
    let i = ids.iter().position(|b| *b == cur).unwrap_or(0);
    let next = if forward {
        ids[(i + 1) % ids.len()]
    } else {
        ids[(i + ids.len() - 1) % ids.len()]
    };
    e.show_buffer(next);
    Ok(())
}

fn close_buffer(e: &mut Editor) -> R {
    let cur = e.view().buffer;
    if e.buffers[&cur].unsaved() {
        return Err(format!("unsaved changes in {}", e.buffers[&cur].name()));
    }
    e.buffers.remove(&cur);
    let replacement = match e.buffers.keys().next().copied() {
        Some(b) => b,
        None => e.new_buffer(ropey::Rope::new(), None),
    };
    let ids: Vec<_> = e
        .views
        .values()
        .filter(|v| v.buffer == cur)
        .map(|v| v.id)
        .collect();
    let focus = e.focus;
    for id in ids {
        e.focus = id;
        e.show_buffer(replacement);
    }
    e.focus = focus;
    Ok(())
}
