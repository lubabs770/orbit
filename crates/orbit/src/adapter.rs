//! Editable output (M4b). Decisions: docs/superpowers/specs/M4-proposal.md
//! (Sam, 2026-12-22).
//!
//! A Lua adapter lists things as lines (`list`); you edit the buffer as
//! text; `:w` works out what was renamed, deleted and added
//! (`orbit_core::listing`) and hands that to the adapter's `apply`, asking
//! first only when something would be deleted. Then it lists again.
//!
//! ```lua
//! orbit.adapter.define("name", {
//!   list = function(ctx) return { "a", { id = "b", text = "B" } } end,
//!   apply = function(ctx, changes) end, -- {renamed={{id=,text=}}, deleted={id}, added={text}}
//!   keys = { ["<ret>"] = function(ctx) end }, -- ctx.item = {id=, text=} under the cursor
//! })
//! ```
//!
//! Also here: `orbit.fs` (what the folder adapter needs, which LuaJIT
//! lacks) and `orbit.exec` (run a program, wait, get its output).

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use mlua::{Function, Table, Value};
use orbit_core::editor::{BufferId, PromptKind};
use orbit_core::history::History;
use orbit_core::listing::{changes, mark_lines, Changes, Line};
use orbit_core::{Key, Mode, Rope, Selection, Transaction};
use orbit_lua::{lua_error_text, Runtime};

pub const COMMANDS: &[(&str, &str)] = &[
    (
        "adapter.open",
        "open an editable listing: adapter.open <adapter> [arg]",
    ),
    (
        "adapter.apply",
        "apply this listing's edits (what :w does here)",
    ),
    (
        "adapter.confirm",
        "answer the apply question: adapter.confirm y|n",
    ),
    ("adapter.refresh", "list again, dropping your edits"),
    ("file.open", "open a file (a folder opens as a listing)"),
];

struct Listing {
    adapter: String,
    arg: String,
    lines: Vec<Line>,
    /// Changes waiting for a yes, the buffer version they were read from,
    /// and whether to quit afterwards (`:wq`).
    pending: Option<(Changes, u64, bool)>,
}

#[derive(Default)]
pub struct Adapters {
    listings: HashMap<BufferId, Listing>,
}

impl Adapters {
    pub fn is_listing(&self, buf: BufferId) -> bool {
        self.listings.contains_key(&buf)
    }
}

fn spec(rt: &Runtime, name: &str) -> Result<Table, String> {
    let orbit: Table = rt.lua.globals().get("orbit").map_err(|e| e.to_string())?;
    let all: Table = orbit.get("adapters").map_err(|e| e.to_string())?;
    all.get::<Option<Table>>(name)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("no adapter named {name}"))
}

fn ctx(rt: &Runtime, adapter: &str, arg: &str, buf: Option<BufferId>) -> Result<Table, String> {
    let make = || -> mlua::Result<Table> {
        let t = rt.lua.create_table()?;
        t.set("adapter", adapter)?;
        t.set("arg", arg)?;
        t.set("buffer", buf)?;
        Ok(t)
    };
    make().map_err(|e| e.to_string())
}

/// `list` results: strings, or `{ id =, text = }` tables.
/// (id, text, details): `details` are read-only columns shown before the
/// line (`{ text = "a.txt", details = { "-rw-r--r--", "4.2K" } }`).
type Item = (String, String, Vec<String>);

fn items(v: Table) -> Result<Vec<Item>, String> {
    let mut out = Vec::new();
    for item in v.sequence_values::<Value>() {
        let (id, text, details) = match item.map_err(|e| e.to_string())? {
            Value::String(s) => {
                let s = s.to_string_lossy();
                (s.clone(), s, Vec::new())
            }
            Value::Table(t) => {
                let text: String = t.get("text").map_err(|e| e.to_string())?;
                let id: Option<String> = t.get("id").map_err(|e| e.to_string())?;
                let details: Option<Vec<String>> =
                    t.get("details").map_err(|e| format!("details: {e}"))?;
                (
                    id.unwrap_or_else(|| text.clone()),
                    text,
                    details.unwrap_or_default(),
                )
            }
            other => return Err(format!("list: unexpected {}", other.type_name())),
        };
        // one item, one line
        let text = text.lines().next().unwrap_or("").to_string();
        out.push((id, text, details));
    }
    Ok(out)
}

/// Lists `adapter` for `arg` into its buffer (reused if open), shown in
/// the focused window, the cursor on `focus` (an item id) or line 1.
pub fn open(
    rt: &Runtime,
    adapters: &RefCell<Adapters>,
    adapter: &str,
    arg: &str,
    focus: Option<&str>,
) -> Result<BufferId, String> {
    let spec = spec(rt, adapter)?;
    {
        let ed = rt.editor.borrow();
        adapters
            .borrow_mut()
            .listings
            .retain(|b, _| ed.buffers.contains_key(b));
    }
    let existing = adapters
        .borrow()
        .listings
        .iter()
        .find(|(_, l)| l.adapter == adapter && l.arg == arg)
        .map(|(b, _)| *b);
    // Coming back to a listing with edits not yet applied: show it as you
    // left it instead of listing over them.
    {
        let mut ed = rt.editor.borrow_mut();
        if let Some(b) = existing.filter(|b| ed.buffers.get(b).is_some_and(|b| b.modified)) {
            ed.show_buffer(b);
            return Ok(b);
        }
    }
    let c = ctx(rt, adapter, arg, existing)?;
    if adapter == "dir" && rt.editor.borrow().options.zoxide {
        let d = Path::new(arg);
        if d.is_absolute() && d.is_dir() {
            crate::zoxide::add(d);
        }
    }
    let list: Function = spec
        .get("list")
        .map_err(|_| format!("adapter {adapter} has no list function"))?;
    let listed: Table = list.call(c.clone()).map_err(|e| lua_error_text(&e))?;
    let items = items(listed)?;
    let title: Option<String> = c.get("title").unwrap_or(None);
    let cwd: Option<String> = c.get("cwd").unwrap_or(None);

    let mut ed = rt.editor.borrow_mut();
    let buf = match existing.filter(|b| ed.buffers.contains_key(b)) {
        Some(b) => b,
        None => ed.new_buffer(Rope::new(), None),
    };
    ed.show_buffer(buf);
    let mut text: String = items.iter().map(|(_, t, _)| format!("{t}\n")).collect();
    if text.is_empty() {
        text.push('\n');
    }
    let b = &ed.buffers[&buf];
    let txn = Transaction::change(&b.text, [(0, b.text.len_chars(), Some(text))]);
    ed.apply_to_buffer(buf, txn);
    let b = ed.buffers.get_mut(&buf).expect("exists");
    if let Some(old) = adapters.borrow_mut().listings.remove(&buf) {
        for l in old.lines {
            b.marks.remove(l.mark);
        }
    }
    // a fresh listing: nothing to undo, nothing unsaved
    b.history = History::default();
    b.modified = false;
    b.kind = Some("adapter".into());
    b.title = Some(title.unwrap_or_else(|| format!("*{adapter}* {arg}")));
    b.cwd = cwd.map(PathBuf::from).or(b.cwd.take());
    let line = focus
        .and_then(|f| items.iter().position(|(id, _, _)| id == f))
        .unwrap_or(0);
    let details: Vec<Vec<String>> = items.iter().map(|(_, _, d)| d.clone()).collect();
    let lines = mark_lines(b, items.into_iter().map(|(id, t, _)| (id, t)).collect());
    b.line_details = lines
        .iter()
        .zip(details)
        .filter(|(_, d)| !d.is_empty())
        .map(|(l, d)| (l.mark, d))
        .collect();
    let pos = b.text.line_to_char(line.min(b.text.len_lines() - 1));
    ed.set_selection(Selection::point(pos));
    ed.set_mode(Mode::Normal);
    adapters.borrow_mut().listings.insert(
        buf,
        Listing {
            adapter: adapter.to_string(),
            arg: arg.to_string(),
            lines,
            pending: None,
        },
    );
    Ok(buf)
}

fn counts(ch: &Changes) -> String {
    format!(
        "rename {}, delete {}, create {}",
        ch.renamed.len(),
        ch.deleted.len(),
        ch.added.len()
    )
}

/// `:w` (`:wq` with `quit`) in a listing.
fn apply(
    rt: &Runtime,
    adapters: &RefCell<Adapters>,
    buf: BufferId,
    quit: bool,
) -> Result<(), String> {
    let ch = {
        let a = adapters.borrow();
        let l = a.listings.get(&buf).ok_or("not a listing")?;
        changes(&rt.editor.borrow().buffers[&buf], &l.lines)
    };
    if ch.is_empty() {
        rt.editor.borrow_mut().info("no changes");
        return Ok(());
    }
    if !ch.deleted.is_empty() {
        let label = format!("{}: apply? (y/n)", counts(&ch));
        let version = rt.editor.borrow().buffers[&buf].version;
        if let Some(l) = adapters.borrow_mut().listings.get_mut(&buf) {
            l.pending = Some((ch, version, quit));
        }
        rt.editor.borrow_mut().open_prompt(
            PromptKind::Input {
                command: "adapter.confirm".into(),
            },
            &label,
        );
        return Ok(());
    }
    run_apply(rt, adapters, buf, ch)?;
    if quit {
        rt.editor.borrow_mut().run_builtin("file.quit", &vec![])?;
    }
    Ok(())
}

/// Hands the changes to the adapter, then lists again.
fn run_apply(
    rt: &Runtime,
    adapters: &RefCell<Adapters>,
    buf: BufferId,
    ch: Changes,
) -> Result<(), String> {
    let (adapter, arg) = {
        let a = adapters.borrow();
        let l = a.listings.get(&buf).ok_or("not a listing")?;
        (l.adapter.clone(), l.arg.clone())
    };
    let spec = spec(rt, &adapter)?;
    let f: Function = spec
        .get("apply")
        .map_err(|_| format!("adapter {adapter} can't apply edits (no apply function)"))?;
    let table = (|| -> mlua::Result<Table> {
        let lua = &rt.lua;
        let t = lua.create_table()?;
        let renamed = lua.create_table()?;
        for (id, text) in &ch.renamed {
            let r = lua.create_table()?;
            r.set("id", id.as_str())?;
            r.set("text", text.as_str())?;
            renamed.push(r)?;
        }
        t.set("renamed", renamed)?;
        t.set("deleted", ch.deleted.clone())?;
        t.set("added", ch.added.clone())?;
        Ok(t)
    })()
    .map_err(|e| e.to_string())?;
    let c = ctx(rt, &adapter, &arg, Some(buf))?;
    let result = match f.call::<Value>((c, table)) {
        Ok(Value::String(s)) => Err(s.to_string_lossy()),
        Ok(_) => Ok(()),
        Err(e) => Err(lua_error_text(&e)),
    };
    // A refusal keeps your edits to fix and :w again; the error says what
    // happened (the adapter decides whether anything was applied first).
    if let Err(e) = result {
        return Err(format!(
            "{e} (your edits are kept: fix them and :w, or u to undo)"
        ));
    }
    // the buffer shows what is really there now
    let focus = {
        let ed = rt.editor.borrow();
        let t = ed.text().slice(..);
        let line = t.char_to_line(ed.selection().primary().cursor(t));
        t.line(line).to_string().trim_end().to_string()
    };
    // listed again on purpose, over the now-applied edits
    if let Some(b) = rt.editor.borrow_mut().buffers.get_mut(&buf) {
        b.modified = false;
    }
    open(rt, adapters, &adapter, &arg, Some(&focus))?;
    rt.editor
        .borrow_mut()
        .info(format!("applied: {}", counts(&ch)));
    Ok(())
}

/// The item under the cursor: (id, text), or (line, line) for a new line.
fn item_at_cursor(rt: &Runtime, l: &Listing) -> (String, String) {
    let ed = rt.editor.borrow();
    let b = ed.buffer();
    let t = b.text.slice(..);
    item_at_line(b, l, t.char_to_line(ed.selection().primary().cursor(t)))
}

/// The items on every line the selections cover, the primary's first.
fn items_selected(ed: &orbit_core::Editor, l: &Listing) -> Vec<(String, String)> {
    let b = ed.buffer();
    let t = b.text.slice(..);
    let sel = ed.selection();
    let p = sel.primary_index();
    let mut ranges = sel.ranges().to_vec();
    ranges.swap(0, p);
    let mut lines: Vec<usize> = Vec::new();
    for r in ranges {
        let first = t.char_to_line(r.from());
        let last = t.char_to_line(r.to().saturating_sub(1).max(r.from()));
        for line in first..=last {
            let empty = t.line(line).len_chars() <= 1;
            if !lines.contains(&line) && !empty {
                lines.push(line);
            }
        }
    }
    lines.into_iter().map(|n| item_at_line(b, l, n)).collect()
}

fn item_at_line(b: &orbit_core::editor::Buffer, l: &Listing, line: usize) -> (String, String) {
    let t = b.text.slice(..);
    let start = t.line_to_char(line);
    let text = t
        .line(line)
        .to_string()
        .trim_end_matches(['\n', '\r'])
        .to_string();
    l.lines
        .iter()
        .rev()
        .find(|x| b.marks.get(x.mark).is_some_and(|(s, _)| s == start))
        .map(|x| (x.id.clone(), text.clone()))
        .unwrap_or((text.clone(), text))
}

/// A key the listing's adapter handles (`keys` in its spec), in normal
/// mode; `true` if it ran.
pub fn key(rt: &Runtime, adapters: &RefCell<Adapters>, key: &Key) -> bool {
    let (adapter, arg, buf, item) = {
        let ed = rt.editor.borrow();
        if ed.mode != Mode::Normal || !ed.pending_keys.is_empty() || ed.prompt.is_some() {
            return false;
        }
        let buf = ed.buffer().id;
        drop(ed);
        let a = adapters.borrow();
        let Some(l) = a.listings.get(&buf) else {
            return false;
        };
        (l.adapter.clone(), l.arg.clone(), buf, item_at_cursor(rt, l))
    };
    let Ok(spec) = spec(rt, &adapter) else {
        return false;
    };
    let f: Option<Function> = spec
        .get::<Option<Table>>("keys")
        .ok()
        .flatten()
        .and_then(|k| k.get(key.to_string()).ok());
    let Some(f) = f else { return false };
    let r = ctx(rt, &adapter, &arg, Some(buf)).and_then(|c| {
        let it = rt.lua.create_table().map_err(|e| e.to_string())?;
        it.set("id", item.0).map_err(|e| e.to_string())?;
        it.set("text", item.1).map_err(|e| e.to_string())?;
        c.set("item", it).map_err(|e| e.to_string())?;
        rt.as_command(|| f.call::<()>(c))
            .map_err(|e| lua_error_text(&e))
    });
    if let Err(e) = r {
        rt.editor.borrow_mut().error(e);
    }
    true
}

pub fn absolute(p: &str) -> PathBuf {
    let p = Path::new(p);
    let p = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(p)
    };
    orbit_core::save::canonical(&p).unwrap_or(p)
}

/// Opens `path`: a folder as a listing, anything else as a file.
pub fn open_path(rt: &Runtime, adapters: &RefCell<Adapters>, path: &str) -> Result<(), String> {
    let mut abs = absolute(path);
    // a bare name that isn't there (no `.`, `/` or `~`: `:e ./notes` makes
    // a new file) may be a folder zoxide knows
    let bare = !path.contains(['.', '/', '\\', '~']);
    if bare && !abs.exists() && rt.editor.borrow().options.zoxide {
        if let Some(d) = crate::zoxide::query(path) {
            abs = d;
        }
    }
    if abs.is_dir() {
        return open(rt, adapters, "dir", &abs.display().to_string(), None).map(|_| ());
    }
    if let Some(text) = abs
        .is_file()
        .then(|| crate::picture::describe(&abs))
        .flatten()
    {
        open_binary(rt, &abs, &text);
        return Ok(());
    }
    let r = rt
        .editor
        .borrow_mut()
        .run_builtin("file.open", &vec![path.to_string()]);
    // not UTF-8 somewhere past the part `describe` looked at
    if r.as_ref().is_err_and(|e| e.contains("UTF-8")) {
        if let Some(text) = crate::picture::describe_anyway(&abs) {
            open_binary(rt, &abs, &text);
            return Ok(());
        }
    }
    r
}

/// A file that isn't text: its description in a buffer with no path (so
/// `:w` can never write over it), the cursor on the line that opens it.
fn open_binary(rt: &Runtime, path: &Path, text: &str) {
    let title = path.display().to_string();
    let mut ed = rt.editor.borrow_mut();
    let existing = ed
        .buffers
        .values()
        .find(|b| b.kind.as_deref() == Some("binary") && b.title.as_deref() == Some(&title))
        .map(|b| b.id);
    let id = existing.unwrap_or_else(|| {
        let id = ed.new_buffer(Rope::from(text), None);
        let b = ed.buffers.get_mut(&id).expect("just made");
        b.kind = Some("binary".into());
        b.title = Some(title);
        b.cwd = path.parent().map(Path::to_path_buf);
        id
    });
    ed.show_buffer(id);
    let last = ed.text().len_lines().saturating_sub(2);
    let pos = ed.text().line_to_char(last);
    ed.set_selection(Selection::point(pos));
}

/// Runs a host command from this module; `None` if `name` isn't ours.
pub fn run(
    rt: &Runtime,
    adapters: &RefCell<Adapters>,
    name: &str,
    args: &orbit_core::Args,
) -> Option<Result<(), String>> {
    let buf = rt.editor.borrow().buffer().id;
    let listing = adapters.borrow().is_listing(buf);
    Some(match name {
        "adapter.open" => match args.first() {
            None => Err("usage: adapter.open <adapter> [arg]".into()),
            Some(a) => {
                let arg = args.get(1).map(String::as_str).unwrap_or("");
                open(rt, adapters, a, arg, args.get(2).map(String::as_str)).map(|_| ())
            }
        },
        "adapter.apply" | "file.save" if listing => apply(rt, adapters, buf, false),
        "file.write_quit" if listing => apply(rt, adapters, buf, true),
        "adapter.refresh" if listing => {
            let (adapter, arg) = {
                let a = adapters.borrow();
                let l = &a.listings[&buf];
                (l.adapter.clone(), l.arg.clone())
            };
            open(rt, adapters, &adapter, &arg, None).map(|_| ())
        }
        "adapter.apply" | "adapter.refresh" => Err("not a listing".into()),
        "file.open" if args.is_empty() => rt.editor.borrow_mut().run_builtin(name, args),
        "file.open" => open_path(rt, adapters, &args.join(" ")),
        "adapter.confirm" => {
            let pending = adapters
                .borrow_mut()
                .listings
                .get_mut(&buf)
                .and_then(|l| l.pending.take());
            let version = rt.editor.borrow().buffers[&buf].version;
            match pending {
                None => Err("nothing waiting to apply".into()),
                Some((_, v, _)) if v != version => {
                    Err("the listing changed since: :w again".into())
                }
                Some((ch, _, quit))
                    if args
                        .first()
                        .is_some_and(|a| a.trim().starts_with(['y', 'Y'])) =>
                {
                    run_apply(rt, adapters, buf, ch).and_then(|_| match quit {
                        true => rt.editor.borrow_mut().run_builtin("file.quit", &vec![]),
                        false => Ok(()),
                    })
                }
                Some(_) => {
                    rt.editor
                        .borrow_mut()
                        .info("not applied; your edits are still there (:w to try again)");
                    Ok(())
                }
            }
        }
        _ => return None,
    })
}

fn lua_err(e: impl std::fmt::Display) -> mlua::Error {
    mlua::Error::runtime(e.to_string())
}

/// Moves `path` to the system trash. Never deletes for good: if the
/// trash refuses (no trash on that drive, no permission), it's an error
/// and the file stays.
fn trash(path: &Path) -> Result<(), String> {
    #[allow(unused_mut)]
    let mut ctx = trash::TrashContext::new();
    // Finder via osascript needs a GUI session and Automation permission
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        ctx.set_delete_method(DeleteMethod::NsFileManager);
    }
    ctx.delete(path).map_err(|e| {
        format!(
            "{}: can't move to the trash ({e}); nothing deleted",
            path.display()
        )
    })
}

/// `orbit.adapter`, `orbit.adapters`, `orbit.fs`, `orbit.exec`.
pub fn lua_api(rt: &Runtime, adapters: &Rc<RefCell<Adapters>>) -> mlua::Result<()> {
    let lua = &rt.lua;
    let orbit: Table = lua.globals().get("orbit")?;
    orbit.set("adapters", lua.create_table()?)?;

    let a = lua.create_table()?;
    a.set(
        "define",
        lua.create_function(|lua, (name, spec): (String, Table)| {
            let all: Table = lua.globals().get::<Table>("orbit")?.get("adapters")?;
            all.set(name, spec)
        })?,
    )?;
    let (ed, ad) = (Rc::downgrade(&rt.editor), adapters.clone());
    a.set(
        "current",
        lua.create_function(move |lua, ()| {
            let ed = ed.upgrade().ok_or_else(|| lua_err("editor gone"))?;
            let buf = ed.borrow().buffer().id;
            let a = ad.borrow();
            let Some(l) = a.listings.get(&buf) else {
                return Ok(None);
            };
            let t = lua.create_table()?;
            t.set("adapter", l.adapter.as_str())?;
            t.set("arg", l.arg.as_str())?;
            t.set("buffer", buf)?;
            let items = lua.create_table()?;
            for (id, text) in items_selected(&ed.borrow(), l) {
                let it = lua.create_table()?;
                it.set("id", id)?;
                it.set("text", text)?;
                items.push(it)?;
            }
            t.set("items", items)?;
            Ok(Some(t))
        })?,
    )?;
    orbit.set("adapter", a)?;
    rt.exec(
        "orbit.adapter.open = function(name, arg, focus)\n\
           orbit.command.run('adapter.open', { name, arg or '', focus })\n\
         end",
        "=adapter",
    )
    .map_err(lua_err)?;

    let fs = lua.create_table()?;
    fs.set(
        "list",
        lua.create_function(|lua, dir: String| {
            let mut entries: Vec<(bool, String, Option<std::fs::Metadata>)> =
                std::fs::read_dir(&dir)
                    .map_err(|e| lua_err(format!("{dir}: {e}")))?
                    .filter_map(Result::ok)
                    .map(|e| {
                        let is_dir = e.path().is_dir();
                        // the link itself, so a broken link still lists
                        let meta = std::fs::symlink_metadata(e.path()).ok();
                        (!is_dir, e.file_name().to_string_lossy().into_owned(), meta)
                    })
                    .collect();
            // folders first, then by name
            entries.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
            let secs = |t: std::io::Result<std::time::SystemTime>| {
                t.ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
            };
            let mut owners: HashMap<u32, String> = HashMap::new();
            let out = lua.create_table()?;
            for (file, name, meta) in entries {
                let t = lua.create_table()?;
                t.set("name", name)?;
                t.set("dir", !file)?;
                if let Some(m) = meta {
                    t.set("size", m.len())?;
                    t.set("modified", secs(m.modified()))?;
                    // not every filesystem records it: nil then
                    t.set("created", secs(m.created()))?;
                    t.set("link", m.file_type().is_symlink())?;
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::MetadataExt;
                        t.set(
                            "mode",
                            crate::fsinfo::mode_string(m.mode(), m.file_type().is_symlink()),
                        )?;
                        let uid = m.uid();
                        let owner = owners
                            .entry(uid)
                            .or_insert_with(|| crate::fsinfo::user_name(uid));
                        t.set("owner", owner.clone())?;
                    }
                    #[cfg(not(unix))]
                    let _ = &mut owners;
                }
                out.push(t)?;
            }
            Ok(out)
        })?,
    )?;
    fs.set(
        "rename",
        lua.create_function(|_, (from, to): (String, String)| {
            let to_p = Path::new(&to);
            // the same file under another case (a.txt -> A.txt on macOS),
            // or `dir/` -> `dir`, is a rename, not a clash
            let same = |a: &str, b: &Path| {
                Path::new(a)
                    .canonicalize()
                    .ok()
                    .zip(b.canonicalize().ok())
                    .is_some_and(|(x, y)| x == y)
            };
            if from == to {
                return Ok(());
            }
            if to_p.exists() && !same(&from, to_p) {
                return Err(lua_err(format!("{to}: already exists")));
            }
            if let Some(parent) = to_p.parent() {
                std::fs::create_dir_all(parent).map_err(lua_err)?;
            }
            std::fs::rename(&from, &to).map_err(|e| lua_err(format!("{from} -> {to}: {e}")))
        })?,
    )?;
    fs.set(
        "trash",
        lua.create_function(|_, path: String| trash(Path::new(&path)).map_err(lua_err))?,
    )?;
    fs.set(
        "mkdir",
        lua.create_function(|_, path: String| {
            std::fs::create_dir_all(&path).map_err(|e| lua_err(format!("{path}: {e}")))
        })?,
    )?;
    fs.set(
        "touch",
        lua.create_function(|_, path: String| {
            let p = Path::new(&path);
            if let Some(parent) = p.parent() {
                std::fs::create_dir_all(parent).map_err(lua_err)?;
            }
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(p)
                .map(|_| ())
                .map_err(|e| lua_err(format!("{path}: {e}")))
        })?,
    )?;
    fs.set(
        "is_dir",
        lua.create_function(|_, path: String| Ok(Path::new(&path).is_dir()))?,
    )?;
    fs.set(
        "exists",
        lua.create_function(|_, path: String| Ok(Path::new(&path).exists()))?,
    )?;
    orbit.set("fs", fs)?;

    orbit.set(
        "which",
        lua.create_function(|_, prog: String| {
            Ok(crate::lsp::which(&prog).map(|p| p.display().to_string()))
        })?,
    )?;
    orbit.set(
        "exec",
        lua.create_function(|lua, (argv, opts): (Vec<String>, Option<Table>)| {
            let (prog, rest) = argv
                .split_first()
                .ok_or_else(|| lua_err("exec: empty command"))?;
            let mut cmd = std::process::Command::new(prog);
            cmd.args(rest).stdin(std::process::Stdio::null());
            let get = |k: &str| opts.as_ref().and_then(|o| o.get::<Value>(k).ok());
            if let Some(Value::String(cwd)) = get("cwd") {
                cmd.current_dir(cwd.to_str()?.to_string());
            }
            // `detach = true`: start it and return now (a previewer window)
            if matches!(get("detach"), Some(Value::Boolean(true))) {
                let mut child = cmd
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .map_err(|e| lua_err(format!("{prog}: {e}")))?;
                let pid = child.id();
                // reaped when it exits
                std::thread::spawn(move || child.wait());
                let t = lua.create_table()?;
                t.set("code", 0)?;
                t.set("pid", pid)?;
                return Ok(t);
            }
            let out = cmd.output().map_err(|e| lua_err(format!("{prog}: {e}")))?;
            let t = lua.create_table()?;
            t.set("code", out.status.code().unwrap_or(-1))?;
            t.set("stdout", String::from_utf8_lossy(&out.stdout).into_owned())?;
            t.set("stderr", String::from_utf8_lossy(&out.stderr).into_owned())?;
            Ok(t)
        })?,
    )?;
    Ok(())
}
