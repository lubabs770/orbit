//! Orbit's Lua runtime: LuaJIT, the `orbit` API, and command dispatch.
//!
//! Borrow rule: no `RefCell` borrow of the editor is held while Lua code
//! runs. Lua callbacks borrow briefly with `try_borrow_mut`, and a failed
//! borrow becomes a Lua error, never a panic.

mod api;

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use mlua::{Function, Lua, Table, Value};
use orbit_core::editor::Handler;
use orbit_core::{Args, Dispatch, Editor, EditorEvent, Key, ViewId};

/// Runs `Handler::Host` commands; supplied by the orbit crate.
pub type HostFn = Rc<dyn Fn(&Runtime, &str, &Args) -> Result<(), String>>;

pub struct Runtime {
    pub lua: Lua,
    pub editor: Rc<RefCell<Editor>>,
    depth: Cell<usize>,
    host: RefCell<Option<HostFn>>,
    /// Events already shown to Lua hooks, kept for socket subscribers.
    event_log: RefCell<Vec<EditorEvent>>,
    me: RefCell<std::rc::Weak<Runtime>>,
    /// Lua running past this instant is stopped with an error.
    deadline: Rc<Cell<Option<std::time::Instant>>>,
}

/// How long one command (with its hooks) may run Lua before it is stopped.
pub const COMMAND_LIMIT: std::time::Duration = std::time::Duration::from_secs(2);
/// The same for one statusline render.
pub const STATUSLINE_LIMIT: std::time::Duration = std::time::Duration::from_millis(200);

const REG: &str = "__orbit";

impl Runtime {
    pub fn new(editor: Rc<RefCell<Editor>>) -> mlua::Result<Rc<Runtime>> {
        let lua = Lua::new();
        let rt = Rc::new(Runtime {
            lua,
            editor,
            depth: Cell::new(0),
            host: RefCell::new(None),
            event_log: RefCell::new(Vec::new()),
            me: RefCell::new(std::rc::Weak::new()),
            deadline: Rc::new(Cell::new(None)),
        });
        *rt.me.borrow_mut() = Rc::downgrade(&rt);
        // ponytail: JIT off so the instruction hook below can stop runaway
        // loops (LuaJIT skips hooks in compiled traces). The interpreter is
        // plenty for config and glue; revisit if a plugin needs the JIT.
        rt.lua.load("if jit then jit.off() end").exec()?;
        {
            // Stop runaway Lua (`while true do end`) instead of freezing.
            // Global, so coroutines get it too (a per-thread hook would
            // leave `coroutine.wrap(function() while true do end end)` free).
            let deadline = rt.deadline.clone();
            rt.lua.set_global_hook(
                mlua::HookTriggers::new().every_nth_instruction(10_000),
                move |_, _| match deadline.get() {
                    Some(d) if std::time::Instant::now() > d => Err(mlua::Error::runtime(
                        "stopped: Lua ran too long (infinite loop?)",
                    )),
                    _ => Ok(mlua::VmState::Continue),
                },
            )?;
        }
        let reg = rt.lua.create_table()?;
        reg.set("cmds", rt.lua.create_table()?)?;
        reg.set("hooks", rt.lua.create_table()?)?;
        reg.set("next_id", 1i64)?;
        reg.set("deferred", rt.lua.create_table()?)?;
        reg.set("next_hook", 1i64)?;
        rt.lua.set_named_registry_value(REG, reg)?;
        api::install(&rt)?;
        // stdout is the screen: print goes to the message line instead
        rt.lua
            .load(
                r##"print = function(...)
                    local t = {}
                    for i = 1, select("#", ...) do t[i] = tostring((select(i, ...))) end
                    orbit.message(table.concat(t, "\t"))
                end"##,
            )
            .exec()?;
        Ok(rt)
    }

    pub fn set_host(&self, f: HostFn) {
        *self.host.borrow_mut() = Some(f);
    }

    fn reg(&self) -> mlua::Result<Table> {
        self.lua.named_registry_value(REG)
    }

    /// Stores a Lua function as a command handler and returns its id.
    pub(crate) fn store_fn(&self, f: Function) -> mlua::Result<i64> {
        let reg = self.reg()?;
        let id: i64 = reg.get("next_id")?;
        reg.set("next_id", id + 1)?;
        reg.get::<Table>("cmds")?.set(id, f)?;
        Ok(id)
    }

    pub(crate) fn drop_fn(&self, id: i64) {
        if let Ok(reg) = self.reg() {
            if let Ok(cmds) = reg.get::<Table>("cmds") {
                let _ = cmds.set(id, Value::Nil);
            }
        }
    }

    /// Registers a hook; returns an id for [`Runtime::remove_hook`].
    pub(crate) fn add_hook(&self, event: &str, f: Function) -> mlua::Result<i64> {
        let reg = self.reg()?;
        let id: i64 = reg.get("next_hook")?;
        reg.set("next_hook", id + 1)?;
        let entry = self.lua.create_table()?;
        entry.set("event", event)?;
        entry.set("fn", f)?;
        reg.get::<Table>("hooks")?.set(id, entry)?;
        Ok(id)
    }

    pub(crate) fn remove_hook(&self, id: i64) -> mlua::Result<bool> {
        let hooks: Table = self.reg()?.get("hooks")?;
        let existed = !hooks.get::<Value>(id)?.is_nil();
        hooks.set(id, Value::Nil)?;
        Ok(existed)
    }

    pub(crate) fn defer(&self, f: Function) -> mlua::Result<()> {
        self.reg()?.get::<Table>("deferred")?.push(f)
    }

    fn run_deferred(&self) {
        for _ in 0..8 {
            let Ok(reg) = self.reg() else { return };
            let Ok(list) = reg.get::<Table>("deferred") else {
                return;
            };
            if list.raw_len() == 0 {
                return;
            }
            let _ = reg.set("deferred", self.lua.create_table().expect("lua alloc"));
            for f in list.sequence_values::<Function>().flatten() {
                if let Err(e) = f.call::<()>(()) {
                    self.report(&format!("deferred: {}", lua_error_text(&e)));
                }
            }
            self.fire_events_once();
        }
    }

    fn report(&self, err: &str) {
        if let Ok(mut ed) = self.editor.try_borrow_mut() {
            ed.error(err.to_string());
        }
    }

    /// Runs a command by name (any handler kind) as one undo step.
    pub fn dispatch(&self, name: &str, args: &Args, count: Option<usize>) -> Result<(), String> {
        let handler = {
            let ed = self
                .editor
                .try_borrow()
                .map_err(|_| "editor busy".to_string())?;
            match ed.commands.get(name) {
                Some(e) => e.handler.clone(),
                None => return Err(format!("unknown command: {name}")),
            }
        };
        self.enter();
        let result = match handler {
            Handler::Native(f) => match self.editor.try_borrow_mut() {
                Ok(mut ed) => {
                    ed.count = count;
                    let r = f(&mut ed, args);
                    ed.finish_command();
                    r
                }
                Err(_) => Err("editor busy".to_string()),
            },
            Handler::Script(id) => self.call_script(id, args, count),
            Handler::Host(h) => {
                let host = self.host.borrow().clone();
                match host {
                    Some(f) => f(self, &h, args),
                    None => Err(format!("{name}: not available here")),
                }
            }
        };
        if let Err(e) = &result {
            if self.depth.get() == 1 {
                self.report(e);
            }
        }
        self.leave();
        result
    }

    fn call_script(&self, id: i64, args: &Args, count: Option<usize>) -> Result<(), String> {
        let f: Option<Function> = self
            .reg()
            .and_then(|r| r.get::<Table>("cmds"))
            .and_then(|c| c.get(id))
            .map_err(|e| e.to_string())?;
        let f = f.ok_or("command was removed")?;
        let ctx = (|| -> mlua::Result<Table> {
            let ctx = self.lua.create_table()?;
            ctx.set("args", args.clone())?;
            ctx.set("count", count.unwrap_or(1).max(1))?;
            ctx.set("count_given", count.is_some())?;
            Ok(ctx)
        })()
        .map_err(|e| e.to_string())?;
        let r = f.call::<()>(ctx);
        if let Ok(mut ed) = self.editor.try_borrow_mut() {
            ed.finish_command();
        }
        r.map_err(|e| lua_error_text(&e))
    }

    /// Runs `f` as one command: one undo step, hooks fired afterwards.
    pub fn as_command<T>(&self, f: impl FnOnce() -> T) -> T {
        self.enter();
        let r = f();
        if let Ok(mut ed) = self.editor.try_borrow_mut() {
            ed.finish_command();
        }
        self.leave();
        r
    }

    fn enter(&self) {
        let d = self.depth.get();
        self.depth.set(d + 1);
        if d == 0 {
            self.deadline
                .set(Some(std::time::Instant::now() + COMMAND_LIMIT));
            if let Ok(mut ed) = self.editor.try_borrow_mut() {
                ed.begin_group();
            }
        }
    }

    fn leave(&self) {
        let d = self.depth.get();
        if d == 1 {
            // Hooks and deferred functions run inside the command's undo
            // group, so their edits undo together with it.
            self.fire_events();
            self.run_deferred();
            if let Ok(mut ed) = self.editor.try_borrow_mut() {
                ed.end_group();
            }
            self.deadline.set(None);
        }
        self.depth.set(d.saturating_sub(1));
    }

    /// Sends queued editor events to Lua hooks (bounded, in case hooks
    /// keep producing events).
    pub fn fire_events(&self) {
        for round in 0..10 {
            if !self.fire_events_once() {
                return;
            }
            if round == 9 {
                self.report("hooks kept producing events; stopped after 10 rounds");
            }
        }
    }

    /// One round of hook calls; returns whether there were events.
    fn fire_events_once(&self) -> bool {
        let events = match self.editor.try_borrow_mut() {
            Ok(mut ed) => ed.drain_events(),
            Err(_) => return false,
        };
        if events.is_empty() {
            return false;
        }
        for ev in &events {
            if let Err(e) = self.run_hooks(ev) {
                self.report(&e);
            }
        }
        self.event_log.borrow_mut().extend(events);
        true
    }

    fn run_hooks(&self, ev: &EditorEvent) -> Result<(), String> {
        let hooks: Table = self
            .reg()
            .and_then(|r| r.get("hooks"))
            .map_err(|e| e.to_string())?;
        let mut fns = Vec::new();
        for pair in hooks.pairs::<i64, Table>() {
            let (id, entry) = pair.map_err(|e| e.to_string())?;
            let event: String = entry.get("event").map_err(|e| e.to_string())?;
            if event == ev.name() {
                fns.push((id, entry.get::<Function>("fn").map_err(|e| e.to_string())?));
            }
        }
        fns.sort_by_key(|(id, _)| *id);
        let payload =
            api::event_table(&self.lua, &self.me.borrow(), ev).map_err(|e| e.to_string())?;
        for (_, f) in fns {
            if let Err(e) = f.call::<()>(payload.clone()) {
                self.report(&format!("{} hook: {}", ev.name(), lua_error_text(&e)));
            }
        }
        Ok(())
    }

    /// Events seen since the last call (for socket subscribers).
    pub fn take_event_log(&self) -> Vec<EditorEvent> {
        std::mem::take(&mut self.event_log.borrow_mut())
    }

    /// Handles one key: keymap lookup, then dispatch.
    pub fn handle_key(&self, key: Key) -> Result<(), String> {
        let d = match self.editor.try_borrow_mut() {
            Ok(mut ed) => ed.handle_key(key),
            Err(_) => return Err("editor busy".into()),
        };
        match d {
            Dispatch::Run { name, args, count } => self.dispatch(&name, &args, count),
            _ => {
                if self.depth.get() == 0 {
                    self.deadline
                        .set(Some(std::time::Instant::now() + COMMAND_LIMIT));
                    self.fire_events();
                    self.run_deferred();
                    self.deadline.set(None);
                }
                Ok(())
            }
        }
    }

    /// Runs a chunk of Lua; errors are reported and returned.
    /// Evaluates a Lua expression (`orbit.lsp.languages`) as JSON; `None`
    /// if it fails or is nil. Functions are left out.
    pub fn eval_json(&self, expr: &str) -> Option<serde_json::Value> {
        let v: mlua::Value = self.lua.load(format!("return {expr}")).eval().ok()?;
        let j = lua_to_json(&v, 0);
        (!j.is_null()).then_some(j)
    }

    pub fn exec(&self, code: &str, chunk_name: &str) -> Result<(), String> {
        self.enter();
        let r = self
            .lua
            .load(code)
            .set_name(chunk_name)
            .exec()
            .map_err(|e| lua_error_text(&e));
        if let Ok(mut ed) = self.editor.try_borrow_mut() {
            ed.finish_command();
        }
        if let Err(e) = &r {
            self.report(e);
        }
        self.leave();
        r
    }

    pub fn exec_file(&self, path: &Path) -> Result<(), String> {
        let code = std::fs::read_to_string(path).map_err(|e| {
            let msg = format!("{}: {e}", path.display());
            self.report(&msg);
            msg
        })?;
        self.exec(&code, &format!("@{}", path.display()))
    }

    /// Prepends directories to `package.path`.
    pub fn add_lua_path(&self, dir: &Path) -> mlua::Result<()> {
        let package: Table = self.lua.globals().get("package")?;
        let old: String = package.get("path")?;
        let d = dir.display();
        package.set("path", format!("{d}/?.lua;{d}/?/init.lua;{old}"))
    }
}

/// One piece of statusline text with an optional theme scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub style: Option<String>,
}

impl Runtime {
    /// Loads Orbit's built-in Lua from `dir` (`runtime/lua`).
    pub fn load_runtime(&self, dir: &Path) -> Result<(), String> {
        self.add_lua_path(dir).map_err(|e| e.to_string())?;
        self.exec_file(&dir.join("init.lua"))
    }

    /// Renders `orbit.statusline.left/right` for a view. A failing segment
    /// shows as `!` and does not stop the others.
    pub fn statusline(&self, view: ViewId) -> (Vec<Span>, Vec<Span>) {
        let outer = self
            .deadline
            .replace(Some(std::time::Instant::now() + STATUSLINE_LIMIT));
        let r = self.statusline_inner(view);
        self.deadline.set(outer);
        r
    }

    fn statusline_inner(&self, view: ViewId) -> (Vec<Span>, Vec<Span>) {
        let side = |name: &str| -> Vec<Span> {
            let Ok(list) = self
                .lua
                .globals()
                .get::<Table>("orbit")
                .and_then(|o| o.get::<Table>("statusline"))
                .and_then(|s| s.get::<Table>(name))
            else {
                return Vec::new();
            };
            let handle = api::ViewHandle {
                id: view,
                w: self.me.borrow().clone(),
            };
            list.sequence_values::<Function>()
                .map(|f| {
                    let r = f.and_then(|f| f.call::<Value>(handle.clone()));
                    match r {
                        Ok(Value::String(s)) => Span {
                            text: s.to_string_lossy(),
                            style: None,
                        },
                        Ok(Value::Table(t)) => Span {
                            text: t.get::<String>("text").unwrap_or_default(),
                            style: t.get::<Option<String>>("style").ok().flatten(),
                        },
                        Ok(Value::Nil) => Span {
                            text: String::new(),
                            style: None,
                        },
                        Ok(_) | Err(_) => Span {
                            text: "!".into(),
                            style: Some("error".into()),
                        },
                    }
                })
                .collect()
        };
        (side("left"), side("right"))
    }
}

/// First line of a Lua error plus its location, without the Rust noise.
pub fn lua_error_text(e: &mlua::Error) -> String {
    match e {
        mlua::Error::CallbackError { cause, traceback } => {
            let c = lua_error_text(cause);
            if traceback.is_empty() {
                c
            } else {
                format!("{c}\n{traceback}")
            }
        }
        mlua::Error::RuntimeError(s) | mlua::Error::SyntaxError { message: s, .. } => s.clone(),
        mlua::Error::ExternalError(e) => e.to_string(),
        other => other.to_string(),
    }
}

fn lua_to_json(v: &mlua::Value, depth: usize) -> serde_json::Value {
    use serde_json::Value as J;
    if depth > 32 {
        return J::Null;
    }
    match v {
        mlua::Value::Boolean(b) => J::Bool(*b),
        mlua::Value::Integer(i) => J::from(*i),
        mlua::Value::Number(n) => serde_json::Number::from_f64(*n).map_or(J::Null, J::Number),
        mlua::Value::String(s) => J::String(s.to_string_lossy().to_string()),
        mlua::Value::Table(t) => {
            let n = t.raw_len();
            let pairs: Vec<(mlua::Value, mlua::Value)> = t.pairs().flatten().collect();
            if n > 0 && pairs.len() == n {
                J::Array(
                    (1..=n)
                        .map(|i| lua_to_json(&t.raw_get(i).unwrap_or(mlua::Value::Nil), depth + 1))
                        .collect(),
                )
            } else if pairs.is_empty() {
                J::Object(Default::default())
            } else {
                J::Object(
                    pairs
                        .iter()
                        .filter_map(|(k, v)| {
                            let key = match k {
                                mlua::Value::String(s) => s.to_string_lossy().to_string(),
                                mlua::Value::Integer(i) => i.to_string(),
                                _ => return None,
                            };
                            let j = lua_to_json(v, depth + 1);
                            (!matches!(v, mlua::Value::Function(_))).then_some((key, j))
                        })
                        .collect(),
                )
            }
        }
        _ => J::Null,
    }
}
