//! What the language server client does for the user: hover, goto,
//! references, symbols, completion, signature help, rename, code actions,
//! formatting, diagnostics, `:health`. Each is a named command.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher};
use orbit_core::diagnostics::{Popup, Report, Severity};
use orbit_core::editor::PromptKind;
use orbit_core::{BufferId, Editor, Rope, Transaction};
use orbit_lua::Runtime;
use serde_json::{json, Value};

use super::{
    char_to_pos, configs, pos_to_char, range_to_chars, uri_to_path, which, Completion,
    CompletionItem, Handled, Lsp, Pending,
};
use crate::app::Host;
use crate::picker::{Picker, PickerKind};

pub const COMMANDS: &[(&str, &str)] = &[
    (
        "lsp.hover",
        "show documentation for the symbol under the cursor",
    ),
    ("lsp.definition", "go to definition"),
    ("lsp.type_definition", "go to type definition"),
    ("lsp.implementation", "go to implementation"),
    ("lsp.references", "list references"),
    ("lsp.symbols", "list symbols in this file"),
    ("lsp.rename", "rename the symbol under the cursor"),
    (
        "lsp.code_actions",
        "list code actions (quick fixes, refactors)",
    ),
    ("lsp.format", "format the file"),
    ("lsp.complete", "open the completion list"),
    ("lsp.signature", "show the signature of the call"),
    ("lsp.restart", "restart language servers"),
    ("diagnostics.next", "next diagnostic"),
    ("diagnostics.prev", "previous diagnostic"),
    ("diagnostics.picker", "list diagnostics in this file"),
    ("diagnostics.workspace", "list diagnostics in the workspace"),
    ("diagnostics.show", "show the diagnostics on this line"),
    ("health", "check language servers, formatters and linters"),
    (
        "file.save",
        "save file (formats first when format_on_save is on)",
    ),
    ("file.write_quit", "save and quit"),
];

const SYNC_TIMEOUT: Duration = Duration::from_secs(3);

/// Runs a command from this module; `None` if `name` isn't ours.
pub fn run(
    rt: &Runtime,
    lsp: &RefCell<Lsp>,
    host: &RefCell<Host>,
    shell: &RefCell<crate::shell::Shell>,
    name: &str,
    args: &orbit_core::Args,
) -> Option<Result<(), String>> {
    let arg = args.join(" ");
    Some(match name {
        "lsp.hover" => cursor_request(rt, lsp, "textDocument/hover", json!({}), Pending::Hover),
        "lsp.definition" => goto(rt, lsp, "textDocument/definition"),
        "lsp.type_definition" => goto(rt, lsp, "textDocument/typeDefinition"),
        "lsp.implementation" => goto(rt, lsp, "textDocument/implementation"),
        "lsp.references" => cursor_request(
            rt,
            lsp,
            "textDocument/references",
            json!({ "context": { "includeDeclaration": true } }),
            Pending::References,
        ),
        "lsp.symbols" => {
            let buf = rt.editor.borrow().buffer().id;
            doc_request(
                rt,
                lsp,
                "textDocument/documentSymbol",
                json!({}),
                Pending::Symbols(buf),
            )
        }
        "lsp.rename" if arg.trim().is_empty() => {
            rt.editor.borrow_mut().open_prompt(
                PromptKind::Input {
                    command: name.into(),
                },
                "rename to:",
            );
            Ok(())
        }
        "lsp.rename" => cursor_request(
            rt,
            lsp,
            "textDocument/rename",
            json!({ "newName": arg.trim() }),
            Pending::Rename,
        ),
        "lsp.code_actions" => code_actions(rt, lsp),
        "lsp.format" => {
            let buf = rt.editor.borrow().buffer().id;
            format_buffer(rt, lsp, host, buf).map(|did| {
                if !did {
                    rt.editor.borrow_mut().info("no formatter for this file");
                }
            })
        }
        "lsp.complete" => {
            request_completion(rt, lsp, None);
            Ok(())
        }
        "lsp.signature" => cursor_request(
            rt,
            lsp,
            "textDocument/signatureHelp",
            json!({}),
            Pending::Signature,
        ),
        "lsp.restart" => {
            lsp.borrow_mut().stop_all();
            lsp.borrow_mut().sync(rt);
            rt.editor.borrow_mut().info("language servers restarted");
            Ok(())
        }
        "diagnostics.next" | "diagnostics.prev" => jump_diagnostic(rt, name == "diagnostics.next"),
        "diagnostics.picker" => diagnostics_picker(rt, lsp, host, false),
        "diagnostics.workspace" => diagnostics_picker(rt, lsp, host, true),
        "diagnostics.show" => {
            show_line_diagnostics(rt);
            Ok(())
        }
        "health" => {
            let text = health(rt);
            let mut ed = rt.editor.borrow_mut();
            let id = ed.new_buffer(Rope::from_str(&text), None);
            ed.show_buffer(id);
            Ok(())
        }
        "file.save" | "file.write_quit" => save(rt, lsp, host, shell, name, args),
        _ => return None,
    })
}

// ---------------------------------------------------------------- requests

/// The current buffer's server, URI and encoding, with everything synced.
fn current_doc(
    rt: &Runtime,
    lsp: &RefCell<Lsp>,
) -> Result<(usize, String, bool, BufferId), String> {
    lsp.borrow_mut().sync(rt);
    let buf = rt.editor.borrow().buffer().id;
    let (s, uri, utf8) = lsp
        .borrow()
        .doc(buf)
        .ok_or("no language server for this file (see :health)")?;
    Ok((s, uri, utf8, buf))
}

fn doc_request(
    rt: &Runtime,
    lsp: &RefCell<Lsp>,
    method: &str,
    extra: Value,
    what: Pending,
) -> Result<(), String> {
    let (s, uri, _, _) = current_doc(rt, lsp)?;
    let mut params = json!({ "textDocument": { "uri": uri } });
    merge(&mut params, extra);
    lsp.borrow_mut().request(s, method, params, what);
    Ok(())
}

fn cursor_request(
    rt: &Runtime,
    lsp: &RefCell<Lsp>,
    method: &str,
    extra: Value,
    what: Pending,
) -> Result<(), String> {
    let (s, uri, utf8, _) = current_doc(rt, lsp)?;
    let pos = {
        let ed = rt.editor.borrow();
        let c = ed.selection().primary().cursor(ed.text().slice(..));
        char_to_pos(ed.text(), c, utf8)
    };
    let mut params = json!({ "textDocument": { "uri": uri }, "position": pos });
    merge(&mut params, extra);
    lsp.borrow_mut().request(s, method, params, what);
    Ok(())
}

fn goto(rt: &Runtime, lsp: &RefCell<Lsp>, method: &'static str) -> Result<(), String> {
    cursor_request(rt, lsp, method, json!({}), Pending::Goto(method))
}

fn merge(a: &mut Value, b: Value) {
    if let (Some(a), Value::Object(b)) = (a.as_object_mut(), b) {
        a.extend(b);
    }
}

fn code_actions(rt: &Runtime, lsp: &RefCell<Lsp>) -> Result<(), String> {
    let (s, uri, utf8, buf) = current_doc(rt, lsp)?;
    let (range, lines) = {
        let ed = rt.editor.borrow();
        let r = ed.selection().primary();
        let t = ed.text();
        let (a, b) = (r.from(), r.to().max(r.from()));
        let lines = t.char_to_line(a.min(t.len_chars()))..=t.char_to_line(b.min(t.len_chars()));
        (
            json!({ "start": char_to_pos(t, a, utf8), "end": char_to_pos(t, b, utf8) }),
            lines,
        )
    };
    let diags: Vec<Value> = lsp
        .borrow()
        .raw_diags
        .get(&uri)
        .map(|v| {
            v.iter()
                .filter(|d| {
                    let (a, b) = (d["range"]["start"]["line"].as_u64(), d["range"]["end"]["line"].as_u64());
                    matches!((a, b), (Some(a), Some(b)) if (a as usize) <= *lines.end() && (b as usize) >= *lines.start())
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    lsp.borrow_mut().request(
        s,
        "textDocument/codeAction",
        json!({ "textDocument": { "uri": uri }, "range": range, "context": { "diagnostics": diags } }),
        Pending::Actions(buf),
    );
    Ok(())
}

// ------------------------------------------------------------- completion

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Start of the word being typed at the primary cursor, and the cursor.
fn word_start(ed: &Editor) -> (usize, usize) {
    let t = ed.text();
    let c = ed
        .selection()
        .primary()
        .cursor(t.slice(..))
        .min(t.len_chars());
    let mut s = c;
    while s > 0 && is_word(t.char(s - 1)) {
        s -= 1;
    }
    (s, c)
}

/// Asks for completions at the primary cursor (`trigger`: the character
/// that was just typed, if it is a trigger character). Buffers without a
/// server complete words from open buffers.
pub fn request_completion(rt: &Runtime, lsp: &RefCell<Lsp>, trigger: Option<char>) {
    lsp.borrow_mut().sync(rt);
    let (buf, version, cursor, start) = {
        let ed = rt.editor.borrow();
        let (s, c) = word_start(&ed);
        (ed.buffer().id, ed.buffer().version, c, s)
    };
    let doc = lsp.borrow().doc(buf);
    match doc {
        Some((s, uri, utf8)) => {
            let pos = char_to_pos(&rt.editor.borrow().buffer().text, cursor, utf8);
            let context = match trigger {
                Some(ch) => json!({ "triggerKind": 2, "triggerCharacter": ch.to_string() }),
                None => json!({ "triggerKind": 1 }),
            };
            lsp.borrow_mut().request(
                s,
                "textDocument/completion",
                json!({ "textDocument": { "uri": uri }, "position": pos, "context": context }),
                Pending::Completion {
                    buf,
                    version,
                    cursor,
                },
            );
        }
        None if cursor - start >= 2 => show_completion(rt, lsp, buf, Vec::new(), false),
        None => close_completion(rt, lsp),
    }
}

/// Trigger characters of the current buffer's server.
pub fn trigger_chars(rt: &Runtime, lsp: &RefCell<Lsp>, signature: bool) -> Vec<char> {
    let buf = rt.editor.borrow().buffer().id;
    let l = lsp.borrow();
    let Some(s) = l.doc(buf).and_then(|(s, _, _)| l.server(s)) else {
        return Vec::new();
    };
    let key = if signature {
        "signatureHelpProvider"
    } else {
        "completionProvider"
    };
    s.caps[key]["triggerCharacters"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|c| c.as_str()?.chars().next())
                .collect()
        })
        .unwrap_or_default()
}

fn completion_items(result: &Value, text: &Rope, utf8: bool) -> (Vec<CompletionItem>, bool) {
    let (list, incomplete) = match result {
        Value::Array(a) => (a.clone(), false),
        Value::Object(o) => (
            o.get("items")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
            o.get("isIncomplete")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        ),
        _ => (Vec::new(), false),
    };
    let mut items: Vec<(String, CompletionItem)> = list
        .iter()
        .filter_map(|it| {
            let label = it["label"].as_str()?.to_string();
            let edit = &it["textEdit"];
            let (insert, range) = if let Some(t) = edit["newText"].as_str() {
                let r = if edit["range"].is_object() {
                    &edit["range"]
                } else {
                    &edit["replace"]
                };
                (t.to_string(), Some(range_to_chars(text, r, utf8)))
            } else {
                (
                    it["insertText"].as_str().unwrap_or(&label).to_string(),
                    None,
                )
            };
            let extra = it["additionalTextEdits"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|e| {
                            let (s, z) = range_to_chars(text, &e["range"], utf8);
                            Some((s, z, e["newText"].as_str()?.to_string()))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let sort = it["sortText"].as_str().unwrap_or(&label).to_string();
            Some((
                sort,
                CompletionItem {
                    filter: it["filterText"].as_str().unwrap_or(&label).to_string(),
                    detail: it["detail"]
                        .as_str()
                        .unwrap_or("")
                        .lines()
                        .next()
                        .unwrap_or("")
                        .to_string(),
                    label,
                    insert,
                    range,
                    extra,
                },
            ))
        })
        .collect();
    items.sort_by(|a, b| a.0.cmp(&b.0));
    (items.into_iter().map(|(_, i)| i).collect(), incomplete)
}

/// Words of at least 3 characters from open buffers, cached per buffer
/// version.
fn buffer_words(ed: &Editor, lsp: &RefCell<Lsp>, prefix: &str) -> Vec<CompletionItem> {
    let mut cache = std::mem::take(&mut lsp.borrow_mut().words);
    cache.retain(|id, _| ed.buffers.contains_key(id));
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for b in ed.buffers.values() {
        if b.text.len_chars() > 2_000_000 {
            continue;
        }
        let entry = cache.entry(b.id).or_insert((u64::MAX, Vec::new()));
        if entry.0 != b.version {
            let mut words: Vec<String> = b
                .text
                .to_string()
                .split(|c: char| !is_word(c))
                .filter(|w| w.chars().count() >= 3)
                .map(String::from)
                .collect();
            words.sort_unstable();
            words.dedup();
            *entry = (b.version, words);
        }
        for w in &entry.1 {
            if w != prefix && seen.insert(w.clone()) {
                out.push(CompletionItem {
                    label: w.clone(),
                    detail: String::new(),
                    filter: w.clone(),
                    insert: w.clone(),
                    range: None,
                    extra: Vec::new(),
                });
            }
        }
    }
    lsp.borrow_mut().words = cache;
    out
}

struct Cand<'a>(usize, &'a str);
impl AsRef<str> for Cand<'_> {
    fn as_ref(&self) -> &str {
        self.1
    }
}

/// Ranks `items` against the typed word; keeps the server's order on ties.
fn rank(items: &[CompletionItem], prefix: &str) -> Vec<usize> {
    if prefix.is_empty() {
        return (0..items.len().min(200)).collect();
    }
    let mut matcher = Matcher::new(Config::DEFAULT);
    let pattern = Pattern::parse(prefix, CaseMatching::Smart, Normalization::Smart);
    let mut ranked = pattern.match_list(
        items.iter().enumerate().map(|(i, it)| Cand(i, &it.filter)),
        &mut matcher,
    );
    ranked.sort_by_key(|(c, score)| (std::cmp::Reverse(*score), c.0));
    ranked.into_iter().take(200).map(|(c, _)| c.0).collect()
}

fn show_completion(
    rt: &Runtime,
    lsp: &RefCell<Lsp>,
    buf: BufferId,
    mut items: Vec<CompletionItem>,
    incomplete: bool,
) {
    let prefix = {
        let ed = rt.editor.borrow();
        let (s, c) = word_start(&ed);
        ed.text().slice(s..c).to_string()
    };
    if prefix.chars().count() >= 2 {
        let words = buffer_words(&rt.editor.borrow(), lsp, &prefix);
        let have: std::collections::HashSet<String> =
            items.iter().map(|i| i.label.clone()).collect();
        items.extend(words.into_iter().filter(|w| !have.contains(&w.label)));
    }
    let shown = rank(&items, &prefix);
    if shown.is_empty() {
        return close_completion(rt, lsp);
    }
    let cursor = word_start(&rt.editor.borrow()).1;
    lsp.borrow_mut().completion = Some(Completion {
        buf,
        items,
        shown,
        selected: 0,
        moved: false,
        incomplete,
        cursor,
    });
    refresh_popup(rt, lsp);
}

fn refresh_popup(rt: &Runtime, lsp: &RefCell<Lsp>) {
    let l = lsp.borrow();
    let Some(c) = &l.completion else { return };
    let lines = c
        .shown
        .iter()
        .map(|i| {
            let it = &c.items[*i];
            if it.detail.is_empty() {
                it.label.clone()
            } else {
                format!("{}  {}", it.label, it.detail)
            }
        })
        .collect();
    rt.editor.borrow_mut().popup = Some(Popup {
        title: String::new(),
        lines,
        selected: Some(c.selected),
        above: false,
        kind: "completion".into(),
    });
}

pub fn close_completion(rt: &Runtime, lsp: &RefCell<Lsp>) {
    lsp.borrow_mut().completion = None;
    let mut ed = rt.editor.borrow_mut();
    if ed.popup.as_ref().is_some_and(|p| p.kind == "completion") {
        ed.popup = None;
    }
}

/// Refilters the open list after typing; asks the server again when its
/// list was incomplete. Closes when the word is gone.
pub fn refilter(rt: &Runtime, lsp: &RefCell<Lsp>) {
    let (prefix, empty) = {
        let ed = rt.editor.borrow();
        let (s, c) = word_start(&ed);
        (ed.text().slice(s..c).to_string(), s == c)
    };
    let incomplete = lsp
        .borrow()
        .completion
        .as_ref()
        .is_some_and(|c| c.incomplete);
    if empty {
        return close_completion(rt, lsp);
    }
    if incomplete {
        return request_completion(rt, lsp, None);
    }
    let mut l = lsp.borrow_mut();
    let Some(c) = l.completion.as_mut() else {
        return;
    };
    c.shown = rank(&c.items, &prefix);
    c.selected = 0;
    c.moved = false;
    let none = c.shown.is_empty();
    drop(l);
    if none {
        close_completion(rt, lsp);
    } else {
        refresh_popup(rt, lsp);
    }
}

pub fn move_completion(rt: &Runtime, lsp: &RefCell<Lsp>, delta: isize) {
    if let Some(c) = lsp.borrow_mut().completion.as_mut() {
        let n = c.shown.len() as isize;
        c.selected = (c.selected as isize + delta).rem_euclid(n.max(1)) as usize;
        c.moved = true;
    }
    refresh_popup(rt, lsp);
}

/// Inserts the selected item at every cursor (the typed word replaced),
/// plus its extra edits (imports), as one undo step.
pub fn accept_completion(rt: &Runtime, lsp: &RefCell<Lsp>) {
    let item = {
        let l = lsp.borrow();
        l.completion.as_ref().and_then(|c| {
            c.shown
                .get(c.selected)
                .map(|i| (c.items[*i].clone(), c.cursor))
        })
    };
    close_completion(rt, lsp);
    let Some((item, reply_cursor)) = item else {
        return;
    };
    rt.as_command(|| {
        let mut ed = rt.editor.borrow_mut();
        let (start, cursor) = word_start(&ed);
        // the server's range is for the text when it replied: typing or
        // backspacing since then moved its end with the cursor
        let (from, to) = match item.range {
            Some((f, t)) => {
                let t = (t as isize + cursor as isize - reply_cursor as isize).max(cursor as isize);
                (f.min(cursor), t as usize)
            }
            None => (start, cursor),
        };
        // the same span around every cursor
        let (back, ahead) = (cursor.saturating_sub(from), to.saturating_sub(cursor));
        let doc = ed.text().clone();
        let t = doc.slice(..);
        let mut spans: Vec<(usize, usize)> = ed
            .selection()
            .iter()
            .map(|r| {
                let c = r.cursor(t).min(doc.len_chars());
                (c.saturating_sub(back), (c + ahead).min(doc.len_chars()))
            })
            .collect();
        spans.sort_unstable();
        spans.dedup();
        if spans.iter().any(|(a, b)| a < b) {
            let txn = Transaction::change(&doc, spans.iter().map(|(a, b)| (*a, *b, None)));
            let view = ed.focus;
            ed.apply_to(view, txn);
        }
        ed.insert_text(&item.insert);
        if !item.extra.is_empty() {
            // extra edits were computed against the text before this
            let doc_now = ed.text().clone();
            let shift_at = from;
            let delta = doc_now.len_chars() as isize - doc.len_chars() as isize;
            let mut edits: Vec<(usize, usize, Option<String>)> = item
                .extra
                .iter()
                .filter(|(a, b, _)| *b <= shift_at || *a >= to)
                .map(|(a, b, s)| {
                    let m = |x: usize| {
                        if x >= to {
                            (x as isize + delta) as usize
                        } else {
                            x
                        }
                    };
                    (m(*a), m(*b), Some(s.clone()))
                })
                .collect();
            edits.sort_by_key(|e| (e.0, e.1));
            let txn = Transaction::change(&doc_now, edits);
            let view = ed.focus;
            ed.apply_to(view, txn);
        }
    });
}

// ----------------------------------------------------------------- replies

/// Handles a server message the protocol layer passed up.
pub fn apply_handled(rt: &Runtime, lsp: &RefCell<Lsp>, host: &RefCell<Host>, h: Handled) {
    match h {
        Handled::Notification(s, method, params) => notification(rt, lsp, s, &method, params),
        Handled::ApplyEdit(s, id, edit) => {
            let ok = apply_workspace_edit(rt, lsp, s, &edit).is_ok();
            lsp.borrow_mut().answer_apply_edit(s, id, ok);
        }
        Handled::Reply(s, what, result) => reply(rt, lsp, host, s, what, result),
    }
}

fn notification(rt: &Runtime, lsp: &RefCell<Lsp>, s: usize, method: &str, params: Value) {
    match method {
        "textDocument/publishDiagnostics" => {
            let Some(uri) = params["uri"].as_str() else {
                return;
            };
            let list = params["diagnostics"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let (name, utf8) = match lsp.borrow().server(s) {
                Some(srv) => (srv.name.clone(), srv.utf8),
                None => return,
            };
            lsp.borrow_mut()
                .raw_diags
                .insert(uri.to_string(), list.clone());
            let Some(path) = uri_to_path(uri) else { return };
            let mut ed = rt.editor.borrow_mut();
            let Some(id) = buffer_for_path(&ed, &path) else {
                return;
            };
            let b = ed.buffers.get_mut(&id).unwrap();
            let reports = list
                .iter()
                .map(|d| {
                    let (from, to) = range_to_chars(&b.text, &d["range"], utf8);
                    Report {
                        from,
                        to,
                        severity: Severity::from_lsp(d["severity"].as_u64().unwrap_or(1)),
                        message: d["message"].as_str().unwrap_or("").to_string(),
                    }
                })
                .collect();
            b.set_diagnostics(&name, reports);
        }
        "window/showMessage" => {
            let text = params["message"].as_str().unwrap_or("").to_string();
            let mut ed = rt.editor.borrow_mut();
            if params["type"].as_u64() == Some(1) {
                ed.error(text);
            } else {
                ed.info(text);
            }
        }
        _ => {}
    }
}

fn buffer_for_path(ed: &Editor, path: &Path) -> Option<BufferId> {
    let canon = path.canonicalize().ok();
    ed.buffers
        .values()
        .find(|b| {
            b.path.as_deref() == Some(path)
                || (canon.is_some() && b.path.as_ref().and_then(|p| p.canonicalize().ok()) == canon)
        })
        .map(|b| b.id)
}

fn reply(
    rt: &Runtime,
    lsp: &RefCell<Lsp>,
    host: &RefCell<Host>,
    s: usize,
    what: Pending,
    result: Value,
) {
    let utf8 = lsp.borrow().server(s).is_some_and(|srv| srv.utf8);
    match what {
        Pending::Hover => {
            let text = hover_text(&result["contents"]);
            let mut ed = rt.editor.borrow_mut();
            if text.trim().is_empty() {
                ed.info("no documentation here");
            } else {
                ed.popup = Some(Popup {
                    lines: text.lines().take(30).map(String::from).collect(),
                    kind: "hover".into(),
                    ..Default::default()
                });
            }
        }
        Pending::Goto(_) | Pending::References => {
            let locs = locations(&result);
            match locs.as_slice() {
                [] => rt.editor.borrow_mut().info("nothing found"),
                [(uri, pos)] if !matches!(what, Pending::References) => {
                    jump_to(rt, uri, pos, utf8);
                }
                _ => location_picker(rt, host, "references", locs, utf8),
            }
        }
        Pending::Symbols(buf) => {
            let Some(uri) = lsp.borrow().docs.get(&buf).map(|d| d.uri.clone()) else {
                return;
            };
            let mut items = Vec::new();
            flatten_symbols(&result, 0, &uri, &mut items);
            if items.is_empty() {
                rt.editor.borrow_mut().info("no symbols");
                return;
            }
            let (labels, locs): (Vec<String>, Vec<(String, Value)>) = items.into_iter().unzip();
            let locs = locs
                .into_iter()
                .map(|(u, p)| (uri_to_path(&u).unwrap_or_default(), p, utf8))
                .collect();
            host.borrow_mut().picker =
                Some(Picker::new(PickerKind::Locations(locs), "symbols", labels));
        }
        Pending::Completion {
            buf,
            version,
            cursor,
        } => {
            let ok = {
                let ed = rt.editor.borrow();
                let b = ed.buffer();
                b.id == buf
                    && b.version == version
                    && ed.mode == orbit_core::Mode::Insert
                    && ed.selection().primary().cursor(b.text.slice(..)) == cursor
            };
            if !ok {
                return; // stale: a newer request is on its way
            }
            let (items, incomplete) =
                completion_items(&result, &rt.editor.borrow().buffer().text, utf8);
            show_completion(rt, lsp, buf, items, incomplete);
        }
        Pending::Signature => {
            let sigs = result["signatures"].as_array().cloned().unwrap_or_default();
            let active = result["activeSignature"].as_u64().unwrap_or(0) as usize;
            let mut ed = rt.editor.borrow_mut();
            match sigs
                .get(active)
                .or(sigs.first())
                .and_then(|s| s["label"].as_str())
            {
                Some(label) if ed.mode == orbit_core::Mode::Insert => {
                    ed.popup = Some(Popup {
                        lines: vec![label.to_string()],
                        above: true,
                        kind: "signature".into(),
                        ..Default::default()
                    });
                }
                _ => {
                    if ed.popup.as_ref().is_some_and(|p| p.kind == "signature") {
                        ed.popup = None;
                    }
                }
            }
        }
        Pending::Rename => {
            if let Err(e) = apply_workspace_edit(rt, lsp, s, &result) {
                rt.editor.borrow_mut().error(e);
            }
        }
        Pending::Actions(_) => {
            let actions: Vec<Value> = result.as_array().cloned().unwrap_or_default();
            if actions.is_empty() {
                rt.editor.borrow_mut().info("no code actions here");
                return;
            }
            let titles = actions
                .iter()
                .map(|a| a["title"].as_str().unwrap_or("?").to_string())
                .collect();
            host.borrow_mut().picker = Some(Picker::new(
                PickerKind::Actions(s, actions),
                "code actions",
                titles,
            ));
        }
        Pending::Resolve => run_action(rt, lsp, s, &result, false),
        Pending::Format { buf, version } => {
            let current = rt.editor.borrow().buffers.get(&buf).map(|b| b.version);
            if current == Some(version) {
                let edits = result.as_array().cloned().unwrap_or_default();
                rt.as_command(|| apply_text_edits(&mut rt.editor.borrow_mut(), buf, &edits, utf8));
            }
        }
        Pending::Init | Pending::Ignore => {}
    }
}

fn hover_text(c: &Value) -> String {
    let raw = match c {
        Value::String(s) => s.clone(),
        Value::Object(o) => o
            .get("value")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        Value::Array(a) => a.iter().map(hover_text).collect::<Vec<_>>().join("\n\n"),
        _ => String::new(),
    };
    raw.lines()
        .filter(|l| !l.trim_start().starts_with("```"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Location | Location[] | LocationLink[] → (uri, start position).
fn locations(v: &Value) -> Vec<(String, Value)> {
    let one = |l: &Value| -> Option<(String, Value)> {
        let uri = l["uri"].as_str().or(l["targetUri"].as_str())?;
        let range = if l["range"].is_object() {
            &l["range"]
        } else {
            &l["targetSelectionRange"]
        };
        Some((uri.to_string(), range["start"].clone()))
    };
    match v {
        Value::Array(a) => a.iter().filter_map(one).collect(),
        Value::Object(_) => one(v).into_iter().collect(),
        _ => Vec::new(),
    }
}

fn flatten_symbols(v: &Value, depth: usize, uri: &str, out: &mut Vec<(String, (String, Value))>) {
    for s in v.as_array().into_iter().flatten() {
        let name = s["name"].as_str().unwrap_or("?");
        let kind = symbol_kind(s["kind"].as_u64().unwrap_or(0));
        let (u, pos) = if s["location"].is_object() {
            (
                s["location"]["uri"].as_str().unwrap_or(uri).to_string(),
                s["location"]["range"]["start"].clone(),
            )
        } else {
            (uri.to_string(), s["selectionRange"]["start"].clone())
        };
        out.push((format!("{}{name}  {kind}", "  ".repeat(depth)), (u, pos)));
        flatten_symbols(&s["children"], depth + 1, uri, out);
    }
}

fn symbol_kind(k: u64) -> &'static str {
    match k {
        2 => "module",
        5 => "class",
        6 => "method",
        8 => "field",
        9 => "constructor",
        10 => "enum",
        11 => "interface",
        12 => "function",
        13 => "variable",
        14 => "constant",
        22 => "enum member",
        23 => "struct",
        26 => "type parameter",
        _ => "",
    }
}

fn location_picker(
    rt: &Runtime,
    host: &RefCell<Host>,
    title: &str,
    locs: Vec<(String, Value)>,
    utf8: bool,
) {
    let cwd = std::env::current_dir().unwrap_or_default();
    let ed = rt.editor.borrow();
    let mut labels = Vec::new();
    let mut targets = Vec::new();
    for (uri, pos) in locs {
        let Some(path) = uri_to_path(&uri) else {
            continue;
        };
        let line = pos["line"].as_u64().unwrap_or(0) as usize;
        let shown = path
            .strip_prefix(&cwd)
            .unwrap_or(&path)
            .display()
            .to_string();
        let text = buffer_for_path(&ed, &path)
            .map(|id| ed.buffers[&id].text.clone())
            .or_else(|| {
                std::fs::read_to_string(&path)
                    .ok()
                    .map(|s| Rope::from_str(&s))
            })
            .filter(|t| line < t.len_lines())
            .map(|t| t.line(line).to_string().trim().to_string())
            .unwrap_or_default();
        labels.push(format!("{shown}:{}  {text}", line + 1));
        targets.push((path, pos, utf8));
    }
    drop(ed);
    host.borrow_mut().picker = Some(Picker::new(PickerKind::Locations(targets), title, labels));
}

/// Opens `uri` and puts the cursor at `pos`.
pub fn jump_to(rt: &Runtime, uri: &str, pos: &Value, utf8: bool) {
    if let Some(p) = uri_to_path(uri) {
        jump_to_path(rt, &p, pos, utf8);
    }
}

pub fn jump_to_path(rt: &Runtime, path: &Path, pos: &Value, utf8: bool) {
    if let Err(e) = rt.dispatch("file.open", &vec![path.display().to_string()], None) {
        rt.editor.borrow_mut().error(e);
        return;
    }
    let mut ed = rt.editor.borrow_mut();
    let c = pos_to_char(ed.text(), pos, utf8);
    ed.set_selection(orbit_core::selection::Selection::point(c));
    ed.finish_command();
}

/// Applies a code action picked from the list (resolving it first if the
/// server sends edits lazily).
pub fn run_action(rt: &Runtime, lsp: &RefCell<Lsp>, s: usize, action: &Value, may_resolve: bool) {
    let resolvable = lsp
        .borrow()
        .server(s)
        .is_some_and(|srv| srv.caps["codeActionProvider"]["resolveProvider"] == true);
    if action["edit"].is_null() && action["command"].is_null() && may_resolve && resolvable {
        lsp.borrow_mut()
            .request(s, "codeAction/resolve", action.clone(), Pending::Resolve);
        return;
    }
    if action["edit"].is_object() {
        if let Err(e) = apply_workspace_edit(rt, lsp, s, &action["edit"]) {
            rt.editor.borrow_mut().error(e);
            return;
        }
    }
    // a bare Command has `command` as a string; a CodeAction nests one
    let cmd = if action["command"].is_string() {
        action.clone()
    } else {
        action["command"].clone()
    };
    if let Some(name) = cmd["command"].as_str() {
        lsp.borrow_mut().request(
            s,
            "workspace/executeCommand",
            json!({ "command": name, "arguments": cmd["arguments"] }),
            Pending::Ignore,
        );
    }
}

// ------------------------------------------------------------------- edits

/// Applies LSP TextEdits to `buf` as one transaction.
pub fn apply_text_edits(ed: &mut Editor, buf: BufferId, edits: &[Value], utf8: bool) {
    let Some(b) = ed.buffers.get(&buf) else {
        return;
    };
    let doc = b.text.clone();
    let mut changes: Vec<(usize, usize, Option<String>)> = edits
        .iter()
        .filter_map(|e| {
            let (a, z) = range_to_chars(&doc, &e["range"], utf8);
            Some((a, z, Some(e["newText"].as_str()?.to_string())))
        })
        .collect();
    changes.sort_by_key(|c| (c.0, c.1));
    // overlapping edits are a server bug: keep the first of each overlap
    let mut last_end = 0;
    changes.retain(|c| {
        let ok = c.0 >= last_end;
        if ok {
            last_end = c.1;
        }
        ok
    });
    if !changes.is_empty() {
        ed.apply_to_buffer(buf, Transaction::change(&doc, changes));
    }
}

/// Applies a WorkspaceEdit: files that aren't open are opened (not shown)
/// and left modified for you to review and save.
pub fn apply_workspace_edit(
    rt: &Runtime,
    lsp: &RefCell<Lsp>,
    s: usize,
    edit: &Value,
) -> Result<(), String> {
    let utf8 = lsp.borrow().server(s).is_some_and(|srv| srv.utf8);
    let mut per_file: Vec<(String, Vec<Value>)> = Vec::new();
    if let Some(changes) = edit["changes"].as_object() {
        for (uri, edits) in changes {
            per_file.push((uri.clone(), edits.as_array().cloned().unwrap_or_default()));
        }
    }
    let mut skipped = 0;
    for dc in edit["documentChanges"].as_array().into_iter().flatten() {
        match dc["textDocument"]["uri"].as_str() {
            Some(uri) => per_file.push((
                uri.to_string(),
                dc["edits"].as_array().cloned().unwrap_or_default(),
            )),
            None => skipped += 1, // create / rename / delete file
        }
    }
    if per_file.is_empty() && skipped == 0 {
        return Err("nothing to change".into());
    }
    let mut files = 0;
    rt.as_command(|| -> Result<(), String> {
        let mut ed = rt.editor.borrow_mut();
        for (uri, edits) in &per_file {
            let path = uri_to_path(uri).ok_or_else(|| format!("not a file: {uri}"))?;
            let id = match buffer_for_path(&ed, &path) {
                Some(id) => id,
                None => {
                    let text = std::fs::read_to_string(&path)
                        .map_err(|e| format!("{}: {e}", path.display()))?;
                    ed.new_buffer(Rope::from_str(&text), Some(path.clone()))
                }
            };
            apply_text_edits(&mut ed, id, edits, utf8);
            files += 1;
        }
        Ok(())
    })?;
    let mut ed = rt.editor.borrow_mut();
    let note = if skipped > 0 {
        format!(" ({skipped} file operation(s) not supported, skipped)")
    } else {
        String::new()
    };
    if files > 1 {
        ed.info(format!("changed {files} files: review and :w each{note}"));
    } else if !note.is_empty() {
        ed.info(note.trim().to_string());
    }
    Ok(())
}

// --------------------------------------------------------- formatting

/// Formats `buf` now (an external formatter if one is configured and found,
/// else the language server), as one undo step. `Ok(false)`: no formatter.
pub fn format_buffer(
    rt: &Runtime,
    lsp: &RefCell<Lsp>,
    host: &RefCell<Host>,
    buf: BufferId,
) -> Result<bool, String> {
    let path = rt
        .editor
        .borrow()
        .buffers
        .get(&buf)
        .and_then(|b| b.path.clone());
    if let Some(cmd) = path.as_ref().and_then(|p| external_formatter(rt, p)) {
        return run_formatter(rt, buf, &cmd, path.as_ref().unwrap()).map(|_| true);
    }
    lsp.borrow_mut().sync(rt);
    let Some((s, uri, utf8)) = lsp.borrow().doc(buf) else {
        return Ok(false);
    };
    // a server still starting up: its capabilities aren't known yet
    let end = Instant::now() + SYNC_TIMEOUT;
    pump(rt, lsp, host, end, |l| {
        l.server(s).is_none_or(|srv| srv.ready)
    });
    let supported = lsp.borrow().server(s).is_some_and(|srv| {
        let c = &srv.caps["documentFormattingProvider"];
        c == true || c.is_object()
    });
    if !supported {
        return Ok(false);
    }
    let (tab, version) = {
        let ed = rt.editor.borrow();
        (ed.options.tab_width, ed.buffers[&buf].version)
    };
    let id = lsp
        .borrow_mut()
        .request(
            s,
            "textDocument/formatting",
            json!({ "textDocument": { "uri": uri },
                    "options": { "tabSize": tab, "insertSpaces": true } }),
            Pending::Format { buf, version },
        )
        .ok_or("server gone")?;
    // wait for the reply, handling everything else meanwhile
    let end = Instant::now() + SYNC_TIMEOUT;
    if !pump(rt, lsp, host, end, |l| !l.pending.contains_key(&(s, id))) {
        lsp.borrow_mut().pending.remove(&(s, id));
        return Err("formatting timed out; saved without it".into());
    }
    let _ = utf8;
    Ok(true)
}

/// Handles server messages until `done` holds or `end` passes.
fn pump(
    rt: &Runtime,
    lsp: &RefCell<Lsp>,
    host: &RefCell<Host>,
    end: Instant,
    done: impl Fn(&Lsp) -> bool,
) -> bool {
    while !done(&lsp.borrow()) {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        let msg = lsp.borrow_mut().recv_timeout(left);
        let Some(msg) = msg else { continue };
        let handled = lsp.borrow_mut().handle(msg, &mut rt.editor.borrow_mut());
        match handled {
            // formatting replies and diagnostics now; anything that could
            // switch buffers or open a picker waits for the main loop
            Some(h @ Handled::Reply(_, Pending::Format { .. }, _))
            | Some(h @ Handled::Notification(..)) => apply_handled(rt, lsp, host, h),
            Some(h) => lsp.borrow_mut().deferred.push(h),
            None => {}
        }
    }
    true
}

/// The configured formatter for `path`'s extension, if its program exists.
fn external_formatter(rt: &Runtime, path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?;
    let cmd = rt.eval_json(&format!(
        "orbit.formatters and orbit.formatters[{}]",
        lua_str(ext)
    ))?;
    let cmd = cmd.as_str()?.to_string();
    which(cmd.split_whitespace().next()?)?;
    Some(cmd)
}

fn lua_str(s: &str) -> String {
    format!("{s:?}")
}

/// Quotes a path for the shell.
pub fn sh_quote(p: &str) -> String {
    if cfg!(windows) {
        format!("\"{p}\"")
    } else {
        format!("'{}'", p.replace('\'', "'\\''"))
    }
}

/// Pipes the buffer through `cmd`; replaces only the lines that changed.
fn run_formatter(rt: &Runtime, buf: BufferId, cmd: &str, path: &Path) -> Result<(), String> {
    use std::io::Write;
    let (text, cwd) = {
        let ed = rt.editor.borrow();
        (
            ed.buffers[&buf].text.to_string(),
            crate::shell::buffer_cwd(&ed, buf),
        )
    };
    let cmd = cmd.replace("%f", &sh_quote(&path.display().to_string()));
    let mut command = crate::jobs::shell_command(&cmd);
    command
        .current_dir(cwd)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(unix)]
    {
        // its own group, so a timeout can kill whatever it started
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn().map_err(|e| format!("{cmd}: {e}"))?;
    let pid = child.id();
    let mut stdin = child.stdin.take().unwrap();
    std::thread::spawn(move || {
        let _ = stdin.write_all(text.as_bytes());
    });
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    let out = match rx.recv_timeout(SYNC_TIMEOUT) {
        Ok(r) => r.map_err(|e| e.to_string())?,
        Err(_) => {
            crate::jobs::kill_tree(pid);
            return Err(format!("`{cmd}` took too long; saved without formatting"));
        }
    };
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "`{cmd}` failed: {}",
            err.lines().next().unwrap_or("")
        ));
    }
    let new = String::from_utf8(out.stdout).map_err(|_| format!("`{cmd}` wrote invalid UTF-8"))?;
    rt.as_command(|| {
        let mut ed = rt.editor.borrow_mut();
        let doc = ed.buffers[&buf].text.clone();
        if let Some(change) = line_diff(&doc, &new) {
            ed.apply_to_buffer(buf, Transaction::change(&doc, [change]));
        }
    });
    Ok(())
}

/// The smallest whole-line replacement turning `old` into `new`.
pub fn line_diff(old: &Rope, new: &str) -> Option<(usize, usize, Option<String>)> {
    let old_s = old.to_string();
    if old_s == new {
        return None;
    }
    let a: Vec<&str> = old_s.split_inclusive('\n').collect();
    let b: Vec<&str> = new.split_inclusive('\n').collect();
    let pre = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suf = a[pre..]
        .iter()
        .rev()
        .zip(b[pre..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let from: usize = a[..pre].iter().map(|l| l.chars().count()).sum();
    let to: usize = from
        + a[pre..a.len() - suf]
            .iter()
            .map(|l| l.chars().count())
            .sum::<usize>();
    Some((from, to, Some(b[pre..b.len() - suf].concat())))
}

// ------------------------------------------------------------------- save

fn save(
    rt: &Runtime,
    lsp: &RefCell<Lsp>,
    host: &RefCell<Host>,
    shell: &RefCell<crate::shell::Shell>,
    name: &str,
    args: &orbit_core::Args,
) -> Result<(), String> {
    let (buf, on) = {
        let ed = rt.editor.borrow();
        (ed.buffer().id, ed.options.format_on_save && args.is_empty())
    };
    if on {
        if let Err(e) = format_buffer(rt, lsp, host, buf) {
            rt.editor.borrow_mut().error(e);
        }
    }
    {
        let mut ed = rt.editor.borrow_mut();
        if ed.buffer().id != buf && ed.buffers.contains_key(&buf) {
            ed.show_buffer(buf);
        }
        ed.run_builtin(name, args)?;
    }
    lint(rt, shell, buf);
    Ok(())
}

/// Runs the configured linter for `buf`'s file in the background.
fn lint(rt: &Runtime, shell: &RefCell<crate::shell::Shell>, buf: BufferId) {
    let Some(path) = rt
        .editor
        .borrow()
        .buffers
        .get(&buf)
        .and_then(|b| b.path.clone())
    else {
        return;
    };
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return;
    };
    let Some(cfg) = rt.eval_json(&format!(
        "orbit.linters and orbit.linters[{}]",
        lua_str(ext)
    )) else {
        return;
    };
    let Some(cmd) = cfg["cmd"].as_str() else {
        return;
    };
    if cmd.split_whitespace().next().and_then(which).is_none() {
        return;
    }
    let pattern = cfg["pattern"].as_str().map(String::from);
    let name = cmd.split_whitespace().next().unwrap_or("lint").to_string();
    let cmd = cmd.replace("%f", &sh_quote(&path.display().to_string()));
    let cwd = crate::shell::buffer_cwd(&rt.editor.borrow(), buf);
    crate::shell::start_lint(shell, buf, cmd, cwd, name, pattern);
}

/// Parses linter output into reports for `text` (1-based lines/columns).
pub fn parse_lint(out: &str, pattern: Option<&str>, text: &Rope) -> Vec<Report> {
    const GCC: &str = r"^(?P<file>[^:]+):(?P<line>\d+):(?:(?P<col>\d+):)?\s*(?:(?P<severity>[A-Za-z]+):)?\s*(?P<message>.*)$";
    let Ok(re) = regex::Regex::new(pattern.unwrap_or(GCC)) else {
        return Vec::new();
    };
    out.lines()
        .filter_map(|l| {
            let c = re.captures(l)?;
            let line = c
                .name("line")?
                .as_str()
                .parse::<usize>()
                .ok()?
                .checked_sub(1)?;
            if line >= text.len_lines() {
                return None;
            }
            let col = c
                .name("col")
                .and_then(|m| m.as_str().parse::<usize>().ok())
                .unwrap_or(1)
                .saturating_sub(1);
            let start = text.line_to_char(line);
            let end = orbit_core::movement::line_end(text.slice(..), line);
            let from = (start + col).min(end);
            Some(Report {
                from,
                to: end.max(from),
                severity: c
                    .name("severity")
                    .map_or(Severity::Warning, |m| Severity::from_word(m.as_str())),
                message: c
                    .name("message")
                    .map_or("", |m| m.as_str())
                    .trim()
                    .to_string(),
            })
        })
        .collect()
}

// ------------------------------------------------------------ diagnostics

fn jump_diagnostic(rt: &Runtime, forward: bool) -> Result<(), String> {
    let mut ed = rt.editor.borrow_mut();
    let cursor = ed.selection().primary().cursor(ed.text().slice(..));
    let starts: Vec<usize> = ed
        .buffer()
        .diagnostic_ranges()
        .iter()
        .map(|r| r.0)
        .collect();
    let target = if forward {
        starts.iter().find(|s| **s > cursor).or(starts.first())
    } else {
        starts.iter().rev().find(|s| **s < cursor).or(starts.last())
    }
    .copied()
    .ok_or("no diagnostics")?;
    ed.set_selection(orbit_core::selection::Selection::point(target));
    ed.finish_command();
    drop(ed);
    show_line_diagnostics(rt);
    Ok(())
}

fn show_line_diagnostics(rt: &Runtime) {
    let mut ed = rt.editor.borrow_mut();
    let t = ed.text().clone();
    let line = t.char_to_line(
        ed.selection()
            .primary()
            .cursor(t.slice(..))
            .min(t.len_chars()),
    );
    let lines: Vec<String> = ed
        .buffer()
        .diagnostic_ranges()
        .iter()
        .filter(|(a, _, _)| t.char_to_line((*a).min(t.len_chars())) == line)
        .flat_map(|(_, _, d)| {
            let mut v: Vec<String> = d.message.lines().map(String::from).collect();
            if let Some(first) = v.first_mut() {
                *first = format!("{} {first}  ({})", d.severity.sign(), d.provider);
            }
            v
        })
        .collect();
    if lines.is_empty() {
        ed.info("no diagnostics on this line");
    } else {
        ed.popup = Some(Popup {
            lines,
            kind: "hover".into(),
            ..Default::default()
        });
    }
}

fn diagnostics_picker(
    rt: &Runtime,
    lsp: &RefCell<Lsp>,
    host: &RefCell<Host>,
    workspace: bool,
) -> Result<(), String> {
    let mut labels = Vec::new();
    let mut targets: Vec<(PathBuf, Value, bool)> = Vec::new();
    let cwd = std::env::current_dir().unwrap_or_default();
    {
        let ed = rt.editor.borrow();
        let current = ed.buffer().id;
        for b in ed.buffers.values().filter(|b| workspace || b.id == current) {
            let Some(path) = b.path.clone() else { continue };
            let shown = path
                .strip_prefix(&cwd)
                .unwrap_or(&path)
                .display()
                .to_string();
            for (a, _, d) in b.diagnostic_ranges() {
                let line = b.text.char_to_line(a.min(b.text.len_chars()));
                labels.push(format!(
                    "{} {shown}:{}  {}",
                    d.severity.sign(),
                    line + 1,
                    d.message.lines().next().unwrap_or("")
                ));
                targets.push((path.clone(), char_to_pos(&b.text, a, false), false));
            }
        }
        if workspace {
            // reported for files that aren't open
            for (uri, list) in &lsp.borrow().raw_diags {
                let Some(path) = uri_to_path(uri) else {
                    continue;
                };
                if buffer_for_path(&ed, &path).is_some() {
                    continue;
                }
                let shown = path
                    .strip_prefix(&cwd)
                    .unwrap_or(&path)
                    .display()
                    .to_string();
                for d in list {
                    let sev = Severity::from_lsp(d["severity"].as_u64().unwrap_or(1));
                    let line = d["range"]["start"]["line"].as_u64().unwrap_or(0);
                    labels.push(format!(
                        "{} {shown}:{}  {}",
                        sev.sign(),
                        line + 1,
                        d["message"].as_str().unwrap_or("")
                    ));
                    targets.push((path.clone(), json!({ "line": line, "character": 0 }), false));
                }
            }
        }
    }
    if labels.is_empty() {
        return Err("no diagnostics".into());
    }
    host.borrow_mut().picker = Some(Picker::new(
        PickerKind::Locations(targets),
        "diagnostics",
        labels,
    ));
    Ok(())
}

// ----------------------------------------------------------------- health

/// rustup puts a stub for every tool in `~/.cargo/bin`, installed or not:
/// the component's name when the stub has nothing behind it.
fn rustup_stub_missing(path: &std::path::Path) -> Option<String> {
    let name = path.file_stem()?.to_str()?.to_string();
    if !path.parent()?.ends_with(".cargo/bin") || which("rustup").is_none() {
        return None;
    }
    let ok = std::process::Command::new("rustup")
        .args(["which", &name])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    (!ok).then_some(name)
}

/// What's installed, per language: servers, formatter, linter.
pub fn health(rt: &Runtime) -> String {
    let mut out = String::from("Orbit health: language servers, formatters, linters\n");
    out.push_str("Orbit never installs these; it uses what is on your PATH.\n\n");
    let fmt = rt.eval_json("orbit.formatters").unwrap_or_default();
    let lint = rt.eval_json("orbit.linters").unwrap_or_default();
    let mark = |found: bool| if found { "✓" } else { "✗" };
    for (lang, exts, servers) in configs(rt) {
        out.push_str(&format!("{lang} ({})\n", exts.join(", ")));
        for s in &servers {
            let found = s.cmd.first().and_then(|c| which(c));
            let stub = found.as_ref().and_then(|p| rustup_stub_missing(p));
            out.push_str(&format!(
                "  {} server {}",
                mark(found.is_some() && stub.is_none()),
                s.name
            ));
            match found {
                Some(_) if stub.is_some() => out.push_str(&format!(
                    "  only rustup's stub: rustup component add {}\n",
                    stub.unwrap_or_default()
                )),
                Some(p) => out.push_str(&format!("  {}\n", p.display())),
                None if !s.install.is_empty() => {
                    out.push_str(&format!("  install: {}\n", s.install))
                }
                None => out.push('\n'),
            }
        }
        let mut seen = std::collections::HashSet::new();
        for e in &exts {
            if let Some(cmd) = fmt[e.as_str()]
                .as_str()
                .filter(|c| seen.insert(c.to_string()))
            {
                let prog = cmd.split_whitespace().next().unwrap_or("");
                out.push_str(&format!(
                    "  {} formatter {prog}  (.{e})\n",
                    mark(which(prog).is_some())
                ));
            }
            if let Some(cmd) = lint[e.as_str()]["cmd"]
                .as_str()
                .filter(|c| seen.insert(c.to_string()))
            {
                let prog = cmd.split_whitespace().next().unwrap_or("");
                out.push_str(&format!(
                    "  {} linter {prog}  (.{e})\n",
                    mark(which(prog).is_some())
                ));
            }
        }
    }
    let known: std::collections::HashSet<String> =
        configs(rt).into_iter().flat_map(|(_, e, _)| e).collect();
    for (table, label) in [(&fmt, "formatter"), (&lint, "linter")] {
        for (e, v) in table.as_object().into_iter().flatten() {
            if known.contains(e) {
                continue;
            }
            let cmd = v.as_str().or(v["cmd"].as_str()).unwrap_or("");
            let prog = cmd.split_whitespace().next().unwrap_or("");
            out.push_str(&format!(
                "other (.{e})\n  {} {label} {prog}\n",
                mark(which(prog).is_some())
            ));
        }
    }
    out.push_str(&crate::agent::health(rt, |c| which(c).is_some()));
    out.push_str(&format!(
        "\nFolders\n  {} zoxide (:cd and :e look up names that aren't folders)\n",
        mark(which("zoxide").is_some())
    ));
    // AI (M5): requests go through curl; keys are never shown
    out.push_str(&format!(
        "\nAI\n  {} curl (every AI request uses it)\n",
        mark(which("curl").is_some())
    ));
    for task in ["edit", "ask", "ghost"] {
        match crate::ai::provider(rt, task) {
            Ok(p) => {
                let key = if p.key_cmd.is_some() {
                    "key from key_cmd".to_string()
                } else if p
                    .key_env
                    .as_deref()
                    .is_some_and(|v| std::env::var(v).is_ok_and(|k| !k.is_empty()))
                {
                    format!("key in ${}", p.key_env.as_deref().unwrap_or(""))
                } else if p.format == "anthropic" {
                    "no key set: uses `ant auth login` if signed in".to_string()
                } else {
                    "no key (fine for a local server)".to_string()
                };
                out.push_str(&format!("  {task}: {} {}  ({key})\n", p.name, p.model));
            }
            Err(e) => out.push_str(&format!("  {task}: {e}\n")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_diff_replaces_only_changed_lines() {
        let old = Rope::from_str("a\nb\nc\nd\n");
        assert_eq!(
            line_diff(&old, "a\nB\nc\nd\n"),
            Some((2, 4, Some("B\n".into())))
        );
        assert_eq!(line_diff(&old, "a\nb\nc\nd\n"), None);
        assert_eq!(line_diff(&old, "a\nd\n"), Some((2, 6, Some(String::new()))));
    }

    #[test]
    fn lint_output_parses_gcc_style() {
        let t = Rope::from_str("echo $x\nls\n");
        let r = parse_lint(
            "f.sh:1:6: warning: Double quote to prevent globbing [SC2086]\nnoise\n",
            None,
            &t,
        );
        assert_eq!(r.len(), 1);
        assert_eq!((r[0].from, r[0].to), (5, 7));
        assert_eq!(r[0].severity, Severity::Warning);
        assert!(r[0].message.starts_with("Double quote"));
    }

    #[test]
    fn completion_items_use_text_edits_and_sort_text() {
        let t = Rope::from_str("foo.ba");
        let res = json!({ "isIncomplete": true, "items": [
            { "label": "zzz", "sortText": "b" },
            { "label": "bar", "sortText": "a", "detail": "fn bar()",
              "textEdit": { "newText": "bar()", "range": { "start": {"line":0,"character":4}, "end": {"line":0,"character":6} } } }
        ]});
        let (items, incomplete) = completion_items(&res, &t, false);
        assert!(incomplete);
        assert_eq!(items[0].label, "bar");
        assert_eq!(items[0].range, Some((4, 6)));
        assert_eq!(items[0].insert, "bar()");
        assert_eq!(rank(&items, "ba"), vec![0]);
    }
}
