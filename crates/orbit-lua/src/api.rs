//! The `orbit` global table. See docs/lua-api.md.

use std::cell::RefMut;
use std::rc::{Rc, Weak};

use mlua::{Function, Lua, MultiValue, Table, UserData, UserDataFields, UserDataMethods, Value};
use orbit_core::editor::{Handler, LineNumbers, PickerBackend};
use orbit_core::{BufferId, Editor, EditorEvent, Key, Mode, Range, Selection, Transaction, ViewId};

use crate::Runtime;

pub const API_VERSION: i64 = 1;

type W = Weak<Runtime>;

fn rt(w: &W) -> mlua::Result<Rc<Runtime>> {
    w.upgrade()
        .ok_or_else(|| mlua::Error::runtime("orbit runtime gone"))
}

fn ed(rt: &Runtime) -> mlua::Result<RefMut<'_, Editor>> {
    rt.editor
        .try_borrow_mut()
        .map_err(|_| mlua::Error::runtime("editor is busy (re-entrant call from a native command)"))
}

fn err(s: impl Into<String>) -> mlua::Error {
    mlua::Error::runtime(s.into())
}

pub(crate) fn event_table(lua: &Lua, w: &W, ev: &EditorEvent) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set("event", ev.name())?;
    match ev {
        EditorEvent::BufferChanged { buffer }
        | EditorEvent::BufferOpened { buffer }
        | EditorEvent::BufferSaved { buffer } => t.set(
            "buffer",
            BufferHandle {
                id: *buffer,
                w: w.clone(),
            },
        )?,
        EditorEvent::ModeChanged { mode } => t.set("mode", mode.as_str())?,
        EditorEvent::JobFinished {
            buffer,
            command,
            code,
        } => {
            t.set(
                "buffer",
                BufferHandle {
                    id: *buffer,
                    w: w.clone(),
                },
            )?;
            t.set("command", command.as_str())?;
            t.set("code", *code)?;
        }
    }
    Ok(t)
}

fn args_from(values: MultiValue) -> mlua::Result<Vec<String>> {
    values
        .into_iter()
        .map(|v| match v {
            Value::String(s) => Ok(s.to_str()?.to_string()),
            Value::Integer(i) => Ok(i.to_string()),
            Value::Number(n) => Ok(n.to_string()),
            Value::Boolean(b) => Ok(b.to_string()),
            other => Err(err(format!(
                "command arguments must be strings or numbers, got {}",
                other.type_name()
            ))),
        })
        .collect()
}

fn parse_keys(keys: &str) -> mlua::Result<Vec<Key>> {
    Key::parse_seq(keys).map_err(err)
}

pub(crate) fn install(runtime: &Rc<Runtime>) -> mlua::Result<()> {
    let lua = &runtime.lua;
    let w: W = Rc::downgrade(runtime);
    let orbit = lua.create_table()?;
    orbit.set("api_version", API_VERSION)?;

    // ---- commands
    let command = lua.create_table()?;
    {
        let w = w.clone();
        command.set(
            "define",
            lua.create_function(
                move |_, (name, f, opts): (String, Function, Option<Table>)| {
                    let rt = rt(&w)?;
                    let desc: String = opts.and_then(|o| o.get("desc").ok()).unwrap_or_default();
                    let id = rt.store_fn(f)?;
                    let old = ed(&rt)?.commands.define(&name, &desc, Handler::Script(id));
                    if let Some(Handler::Script(old_id)) = old {
                        rt.drop_fn(old_id);
                    }
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let w = w.clone();
        command.set(
            "run",
            lua.create_function(
                move |_, (name, args, opts): (String, Option<Table>, Option<Table>)| {
                    let rt = rt(&w)?;
                    let args = match args {
                        Some(t) => args_from(
                            t.sequence_values::<Value>()
                                .collect::<mlua::Result<MultiValue>>()?,
                        )?,
                        None => Vec::new(),
                    };
                    let count: Option<usize> = opts.map(|o| o.get("count")).transpose()?.flatten();
                    rt.dispatch(&name, &args, count).map_err(err)
                },
            )?,
        )?;
    }
    {
        let w = w.clone();
        command.set(
            "list",
            lua.create_function(move |lua, ()| {
                let rt = rt(&w)?;
                let list = ed(&rt)?.commands.list();
                let t = lua.create_table()?;
                for (name, desc) in list {
                    let e = lua.create_table()?;
                    e.set("name", name)?;
                    e.set("desc", desc)?;
                    t.push(e)?;
                }
                Ok(t)
            })?,
        )?;
    }
    {
        // the next typed character runs `name` with it as the only argument
        let w = w.clone();
        command.set(
            "await_char",
            lua.create_function(move |_, name: String| {
                let rt = rt(&w)?;
                ed(&rt)?.await_char = Some(name);
                Ok(())
            })?,
        )?;
    }
    orbit.set("command", command)?;

    // ---- keymap
    let keymap = lua.create_table()?;
    {
        let w = w.clone();
        keymap.set(
            "set",
            lua.create_function(
                move |_, (mode, keys, target, opts): (String, String, Value, Option<Table>)| {
                    let rt = rt(&w)?;
                    let keys_v = parse_keys(&keys)?;
                    let name = match target {
                        Value::String(s) => s.to_str()?.to_string(),
                        Value::Function(f) => {
                            let id = rt.store_fn(f)?;
                            let desc: String =
                                opts.and_then(|o| o.get("desc").ok()).unwrap_or_default();
                            let name = format!("lua.key.{mode}.{keys}");
                            let old = ed(&rt)?.commands.define(&name, &desc, Handler::Script(id));
                            if let Some(Handler::Script(old_id)) = old {
                                rt.drop_fn(old_id);
                            }
                            name
                        }
                        other => {
                            return Err(err(format!(
                                "keymap target must be a command name or function, got {}",
                                other.type_name()
                            )))
                        }
                    };
                    ed(&rt)?.keymaps.set(&mode, &keys_v, &name);
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let w = w.clone();
        keymap.set(
            "group",
            lua.create_function(move |_, (mode, prefix, label): (String, String, String)| {
                let rt = rt(&w)?;
                let keys = parse_keys(&prefix)?;
                ed(&rt)?.keymaps.group(&mode, &keys, &label);
                Ok(())
            })?,
        )?;
    }
    {
        let w = w.clone();
        keymap.set(
            "del",
            lua.create_function(move |_, (mode, keys): (String, String)| {
                let rt = rt(&w)?;
                let keys = parse_keys(&keys)?;
                let removed = ed(&rt)?.keymaps.remove(&mode, &keys);
                Ok(removed)
            })?,
        )?;
    }
    orbit.set("keymap", keymap)?;

    // ---- events
    {
        let w = w.clone();
        orbit.set(
            "on",
            lua.create_function(move |_, (event, f): (String, Function)| {
                const KNOWN: [&str; 5] = [
                    "buffer.changed",
                    "mode.changed",
                    "buffer.opened",
                    "buffer.saved",
                    "job.finished",
                ];
                if !KNOWN.contains(&event.as_str()) {
                    return Err(err(format!(
                        "unknown event {event:?} (known: {})",
                        KNOWN.join(", ")
                    )));
                }
                rt(&w)?.add_hook(&event, f)
            })?,
        )?;
    }
    {
        let w = w.clone();
        orbit.set(
            "off",
            lua.create_function(move |_, id: i64| rt(&w)?.remove_hook(id))?,
        )?;
    }
    {
        let w = w.clone();
        orbit.set(
            "defer",
            lua.create_function(move |_, f: Function| rt(&w)?.defer(f))?,
        )?;
    }

    // ---- buffers & views
    let buffer = lua.create_table()?;
    {
        let w = w.clone();
        buffer.set(
            "current",
            lua.create_function(move |_, ()| {
                let rt = rt(&w)?;
                let id = ed(&rt)?.view().buffer;
                Ok(BufferHandle { id, w: w.clone() })
            })?,
        )?;
    }
    {
        let w = w.clone();
        buffer.set(
            "get",
            lua.create_function(move |_, id: BufferId| {
                let rt = rt(&w)?;
                if !ed(&rt)?.buffers.contains_key(&id) {
                    return Err(err(format!("no buffer {id}")));
                }
                Ok(BufferHandle { id, w: w.clone() })
            })?,
        )?;
    }
    {
        let w = w.clone();
        buffer.set(
            "list",
            lua.create_function(move |_, ()| {
                let rt = rt(&w)?;
                let ids: Vec<BufferId> = ed(&rt)?.buffers.keys().copied().collect();
                Ok(ids
                    .into_iter()
                    .map(|id| BufferHandle { id, w: w.clone() })
                    .collect::<Vec<_>>())
            })?,
        )?;
    }
    orbit.set("buffer", buffer)?;

    let view = lua.create_table()?;
    {
        let w = w.clone();
        view.set(
            "current",
            lua.create_function(move |_, ()| {
                let rt = rt(&w)?;
                let id = ed(&rt)?.focus;
                Ok(ViewHandle { id, w: w.clone() })
            })?,
        )?;
    }
    {
        let w = w.clone();
        view.set(
            "get",
            lua.create_function(move |_, id: ViewId| {
                let rt = rt(&w)?;
                if !ed(&rt)?.views.contains_key(&id) {
                    return Err(err(format!("no view {id}")));
                }
                Ok(ViewHandle { id, w: w.clone() })
            })?,
        )?;
    }
    orbit.set("view", view)?;

    // ---- options
    let option = lua.create_table()?;
    {
        let w = w.clone();
        option.set(
            "set",
            lua.create_function(move |_, (name, value): (String, Value)| {
                let rt = rt(&w)?;
                let mut e = ed(&rt)?;
                set_option(&mut e, &name, value)
            })?,
        )?;
    }
    {
        let w = w.clone();
        option.set(
            "get",
            lua.create_function(move |lua, name: String| {
                let rt = rt(&w)?;
                let e = ed(&rt)?;
                get_option(lua, &e, &name)
            })?,
        )?;
    }
    orbit.set("option", option)?;
    {
        // orbit.pairs(ext, "()[]{}") sets the auto-pairs for files ending in
        // .ext ("" for every other file); "" as pairs turns them off there
        let w = w.clone();
        orbit.set(
            "pairs",
            lua.create_function(move |_, (ext, pairs): (String, String)| {
                if pairs.chars().count() % 2 != 0 {
                    return Err(err(
                        "pairs: give an even number of characters, opener then closer",
                    ));
                }
                let rt = rt(&w)?;
                ed(&rt)?.pairs.insert(ext, pairs);
                Ok(())
            })?,
        )?;
    }

    // ---- misc
    {
        let w = w.clone();
        orbit.set(
            "message",
            lua.create_function(move |_, (text, level): (String, Option<String>)| {
                let rt = rt(&w)?;
                match level.as_deref() {
                    None | Some("info") => ed(&rt)?.info(text),
                    Some("error") => ed(&rt)?.error(text),
                    Some(other) => {
                        return Err(err(format!(
                            "message level must be \"info\" or \"error\", got {other:?}"
                        )))
                    }
                }
                Ok(())
            })?,
        )?;
    }
    let mode = lua.create_table()?;
    {
        let w = w.clone();
        mode.set(
            "get",
            lua.create_function(move |_, ()| {
                let rt = rt(&w)?;
                let m = ed(&rt)?.mode.name().to_string();
                Ok(m)
            })?,
        )?;
    }
    {
        let w = w.clone();
        mode.set(
            "set",
            lua.create_function(move |_, name: String| {
                let rt = rt(&w)?;
                let mut e = ed(&rt)?;
                if !e.mode_exists(&name) {
                    return Err(err(format!(
                        "unknown mode {name:?} (define it with orbit.mode.define)"
                    )));
                }
                e.set_mode(Mode::from_name(&name));
                Ok(())
            })?,
        )?;
    }
    {
        let w = w.clone();
        mode.set(
            "define",
            lua.create_function(move |_, name: String| {
                let rt = rt(&w)?;
                ed(&rt)?.custom_modes.insert(name);
                Ok(())
            })?,
        )?;
    }
    orbit.set("mode", mode)?;

    let statusline = lua.create_table()?;
    statusline.set("left", lua.create_table()?)?;
    statusline.set("right", lua.create_table()?)?;
    orbit.set("statusline", statusline)?;

    lua.globals().set("orbit", orbit)?;
    Ok(())
}

fn set_option(e: &mut Editor, name: &str, v: Value) -> mlua::Result<()> {
    let o = &mut e.options;
    let as_bool = |v: &Value| {
        v.as_boolean()
            .ok_or_else(|| err(format!("{name}: expected a boolean")))
    };
    let as_int = |v: &Value| {
        v.as_i64()
            .ok_or_else(|| err(format!("{name}: expected an integer")))
    };
    let as_str = |v: &Value| -> mlua::Result<String> {
        match v {
            Value::String(s) => Ok(s.to_str()?.to_string()),
            _ => Err(err(format!("{name}: expected a string"))),
        }
    };
    match name {
        "theme" => o.theme = as_str(&v)?,
        "theme_background" => {
            o.theme_background = if v.is_nil() {
                None
            } else {
                let s = as_str(&v)?;
                if orbit_core::theme::parse_background(&s).is_none() {
                    return Err(mlua::Error::runtime(format!(
                        "theme_background: \"terminal\", #rrggbb or a colour name, not {s:?}"
                    )));
                }
                Some(s)
            }
        }
        "which_key" => o.which_key = as_bool(&v)?,
        "which_key_delay_ms" => o.which_key_delay_ms = as_int(&v)?.max(0) as u64,
        "panel_max_height" => o.panel_max_height = as_int(&v)?.clamp(2, 1000) as u16,
        "terminal_escape" => {
            let s = as_str(&v)?;
            if orbit_core::Key::parse_seq(&s).map_or(true, |k| k.len() != 1) {
                return Err(err("terminal_escape: one key, like \"<C-\\\\>\""));
            }
            o.terminal_escape = s;
        }
        "show_keys" => o.show_keys = as_bool(&v)?,
        "zoxide" => o.zoxide = as_bool(&v)?,
        "output_split" => {
            let s = as_str(&v)?;
            if s != "below" && s != "right" {
                return Err(err("output_split: \"below\" or \"right\""));
            }
            o.output_split = s;
        }
        "line_numbers" => {
            o.line_numbers = match as_str(&v)?.as_str() {
                "absolute" => LineNumbers::Absolute,
                "relative" => LineNumbers::Relative,
                "off" => LineNumbers::Off,
                other => return Err(err(format!("line_numbers: unknown value {other:?}"))),
            }
        }
        "soft_wrap" => o.soft_wrap = as_bool(&v)?,
        "buffer_tabs" => o.buffer_tabs = as_bool(&v)?,
        "picker_backend" => {
            o.picker_backend = match as_str(&v)?.as_str() {
                "nucleo" => PickerBackend::Nucleo,
                "fzf" => PickerBackend::Fzf,
                other => {
                    return Err(err(format!(
                        "picker_backend: unknown value {other:?} (nucleo or fzf)"
                    )))
                }
            }
        }
        "cursor_trail" => o.cursor_trail = as_bool(&v)?,
        "cursor_trail_len" => o.cursor_trail_len = as_int(&v)?.clamp(1, 64) as u8,
        "cursor_trail_ms" => o.cursor_trail_ms = as_int(&v)?.clamp(10, 2000) as u64,
        "mouse" => o.mouse = as_bool(&v)?,
        "tab_width" => o.tab_width = as_int(&v)?.clamp(1, 16) as u8,
        "scrolloff" => o.scrolloff = as_int(&v)?.clamp(0, 100) as u16,
        "shell_output" => {
            let x = as_str(&v)?;
            if !orbit_core::editor::SHELL_OUTPUTS.contains(&x.as_str()) {
                return Err(err(format!(
                    "shell_output: unknown value {x:?} ({})",
                    orbit_core::editor::SHELL_OUTPUTS.join(", ")
                )));
            }
            o.shell_output = x;
        }
        "shell_stream" => o.shell_stream = as_bool(&v)?,
        "diagnostics" => {
            let x = as_str(&v)?;
            if !orbit_core::editor::DIAGNOSTICS_MODES.contains(&x.as_str()) {
                return Err(err(format!(
                    "diagnostics: unknown value {x:?} ({})",
                    orbit_core::editor::DIAGNOSTICS_MODES.join(", ")
                )));
            }
            o.diagnostics = x;
        }
        "format_on_save" => o.format_on_save = as_bool(&v)?,
        "completion_auto" => o.completion_auto = as_bool(&v)?,
        "auto_pairs" => o.auto_pairs = as_bool(&v)?,
        "git_blame_inline" => o.git_blame_inline = as_bool(&v)?,
        other => return Err(err(format!("unknown option {other:?}"))),
    }
    Ok(())
}

fn get_option(lua: &Lua, e: &Editor, name: &str) -> mlua::Result<Value> {
    let o = &e.options;
    let s = |x: &str| lua.create_string(x).map(Value::String);
    Ok(match name {
        "theme" => s(&o.theme)?,
        "theme_background" => match &o.theme_background {
            Some(b) => s(b)?,
            None => Value::Nil,
        },
        "which_key" => Value::Boolean(o.which_key),
        "which_key_delay_ms" => Value::Integer(o.which_key_delay_ms as i64),
        "panel_max_height" => Value::Integer(o.panel_max_height as i64),
        "output_split" => s(&o.output_split)?,
        "terminal_escape" => s(&o.terminal_escape)?,
        "show_keys" => Value::Boolean(o.show_keys),
        "zoxide" => Value::Boolean(o.zoxide),
        "line_numbers" => s(match o.line_numbers {
            LineNumbers::Absolute => "absolute",
            LineNumbers::Relative => "relative",
            LineNumbers::Off => "off",
        })?,
        "soft_wrap" => Value::Boolean(o.soft_wrap),
        "buffer_tabs" => Value::Boolean(o.buffer_tabs),
        "picker_backend" => s(match &o.picker_backend {
            PickerBackend::Nucleo => "nucleo",
            PickerBackend::Fzf => "fzf",
        })?,
        "cursor_trail" => Value::Boolean(o.cursor_trail),
        "cursor_trail_len" => Value::Integer(o.cursor_trail_len as i64),
        "cursor_trail_ms" => Value::Integer(o.cursor_trail_ms as i64),
        "mouse" => Value::Boolean(o.mouse),
        "tab_width" => Value::Integer(o.tab_width as i64),
        "scrolloff" => Value::Integer(o.scrolloff as i64),
        "shell_output" => s(&o.shell_output)?,
        "shell_stream" => Value::Boolean(o.shell_stream),
        "diagnostics" => s(&o.diagnostics)?,
        "format_on_save" => Value::Boolean(o.format_on_save),
        "completion_auto" => Value::Boolean(o.completion_auto),
        "auto_pairs" => Value::Boolean(o.auto_pairs),
        "git_blame_inline" => Value::Boolean(o.git_blame_inline),
        other => return Err(err(format!("unknown option {other:?}"))),
    })
}

/// Converts a 0-based byte offset to a char index, rejecting offsets that
/// fall inside a character.
fn byte_to_char(text: &orbit_core::Rope, b: usize) -> mlua::Result<usize> {
    orbit_core::byte_to_char_checked(text, b).map_err(err)
}

#[derive(Clone)]
pub(crate) struct BufferHandle {
    pub(crate) id: BufferId,
    pub(crate) w: W,
}

impl BufferHandle {
    fn with<T>(&self, f: impl FnOnce(&mut Editor) -> mlua::Result<T>) -> mlua::Result<T> {
        let rt = rt(&self.w)?;
        let mut e = ed(&rt)?;
        if !e.buffers.contains_key(&self.id) {
            return Err(err(format!("buffer {} was closed", self.id)));
        }
        f(&mut e)
    }
}

impl UserData for BufferHandle {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("id", |_, this| Ok(this.id));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(mlua::MetaMethod::Eq, |_, this, other: mlua::AnyUserData| {
            Ok(other
                .borrow::<BufferHandle>()
                .map(|o| o.id == this.id)
                .unwrap_or(false))
        });
        methods.add_meta_method(mlua::MetaMethod::ToString, |_, this, ()| {
            Ok(format!("orbit.buffer({})", this.id))
        });
        methods.add_method("path", |_, this, ()| {
            this.with(|e| {
                Ok(e.buffers[&this.id]
                    .path
                    .as_ref()
                    .map(|p| p.display().to_string()))
            })
        });
        methods.add_method("name", |_, this, ()| {
            this.with(|e| Ok(e.buffers[&this.id].name()))
        });
        methods.add_method("language", |_, this, ()| {
            this.with(|e| Ok(e.buffers[&this.id].syntax.as_ref().map(|s| s.lang.name())))
        });
        // folds: lines are 1-based
        methods.add_method(
            "fold",
            |_, this, (first, last, closed): (usize, usize, Option<bool>)| {
                this.with(|e| {
                    let b = e.buffers.get_mut(&this.id).expect("buffer exists");
                    let ok = first >= 1
                        && b.add_fold(first - 1, last.saturating_sub(1), closed.unwrap_or(true))
                            .is_some();
                    Ok(ok)
                })
            },
        );
        methods.add_method("folds", |lua, this, ()| {
            this.with(|e| {
                let out = lua.create_table()?;
                for (a, b, closed) in e.buffers[&this.id].fold_lines() {
                    let t = lua.create_table()?;
                    t.set("first", a + 1)?;
                    t.set("last", b + 1)?;
                    t.set("closed", closed)?;
                    out.push(t)?;
                }
                Ok(out)
            })
        });
        // nil for a file; "terminal", "process", "agent"...
        methods.add_method("kind", |_, this, ()| {
            this.with(|e| Ok(e.buffers[&this.id].kind.clone()))
        });
        methods.add_method("modified", |_, this, ()| {
            this.with(|e| Ok(e.buffers[&this.id].modified))
        });
        methods.add_method("line_count", |_, this, ()| {
            this.with(|e| {
                Ok(orbit_core::movement::line_count(
                    e.buffers[&this.id].text.slice(..),
                ))
            })
        });
        methods.add_method("len", |_, this, ()| {
            this.with(|e| Ok(e.buffers[&this.id].text.len_bytes()))
        });
        methods.add_method("text", |_, this, ()| {
            this.with(|e| Ok(e.buffers[&this.id].text.to_string()))
        });
        methods.add_method("line", |_, this, n: usize| {
            this.with(|e| {
                let t = &e.buffers[&this.id].text;
                if n == 0 || n > t.len_lines() {
                    return Ok(None);
                }
                let s = t.line(n - 1).to_string();
                Ok(Some(s.trim_end_matches(['\n', '\r']).to_string()))
            })
        });
        // 1-based line and column (column in bytes, 1-based) <-> 0-based byte offset
        methods.add_method("offset_to_pos", |_, this, off: usize| {
            this.with(|e| {
                let t = &e.buffers[&this.id].text;
                byte_to_char(t, off)?;
                let line = t.byte_to_line(off);
                Ok((line + 1, off - t.line_to_byte(line) + 1))
            })
        });
        methods.add_method("pos_to_offset", |_, this, (line, col): (usize, usize)| {
            this.with(|e| {
                let t = &e.buffers[&this.id].text;
                if line == 0 || line > t.len_lines() || col == 0 {
                    return Err(err(format!("position {line}:{col} out of bounds")));
                }
                let off = t.line_to_byte(line - 1) + col - 1;
                byte_to_char(t, off)?;
                Ok(off)
            })
        });
        // edit(from, to, text) or edit({ {from, to, text}, ... }); byte offsets
        // in the original text, all applied as one change.
        methods.add_method(
            "edit",
            |_, this, (a, b, c): (Value, Option<usize>, Option<String>)| {
                let mut edits: Vec<(usize, usize, String)> = Vec::new();
                match a {
                    Value::Integer(from) => {
                        let to = b.ok_or_else(|| err("edit(from, to, text): missing `to`"))?;
                        edits.push((from.max(0) as usize, to, c.unwrap_or_default()));
                    }
                    Value::Table(list) => {
                        for item in list.sequence_values::<Table>() {
                            let item = item?;
                            edits.push((
                                item.get(1)?,
                                item.get(2)?,
                                item.get::<Option<String>>(3)?.unwrap_or_default(),
                            ));
                        }
                    }
                    other => {
                        return Err(err(format!(
                            "edit: expected offsets or a list, got {}",
                            other.type_name()
                        )))
                    }
                }
                this.with(|e| {
                    let text = e.buffers[&this.id].text.clone();
                    let mut changes = Vec::new();
                    for (from, to, s) in edits {
                        let (f, t) = (byte_to_char(&text, from)?, byte_to_char(&text, to)?);
                        if f > t {
                            return Err(err(format!("edit range {from}..{to} is reversed")));
                        }
                        changes.push((f, t, Some(s)));
                    }
                    changes.sort_by_key(|c| (c.0, c.1));
                    if changes.windows(2).any(|w| w[1].0 < w[0].1) {
                        return Err(err("edit ranges overlap"));
                    }
                    let view = e
                        .view_for_buffer(this.id)
                        .ok_or_else(|| err("buffer has no view"))?;
                    e.apply_to(view, Transaction::change(&text, changes));
                    e.finish_command();
                    Ok(())
                })
            },
        );
    }
}

#[derive(Clone)]
pub(crate) struct ViewHandle {
    pub(crate) id: ViewId,
    pub(crate) w: W,
}

impl ViewHandle {
    fn with<T>(&self, f: impl FnOnce(&mut Editor) -> mlua::Result<T>) -> mlua::Result<T> {
        let rt = rt(&self.w)?;
        let mut e = ed(&rt)?;
        if !e.views.contains_key(&self.id) {
            return Err(err(format!("view {} was closed", self.id)));
        }
        f(&mut e)
    }
}

impl UserData for ViewHandle {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("id", |_, this| Ok(this.id));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(mlua::MetaMethod::Eq, |_, this, other: mlua::AnyUserData| {
            Ok(other
                .borrow::<ViewHandle>()
                .map(|o| o.id == this.id)
                .unwrap_or(false))
        });
        methods.add_meta_method(mlua::MetaMethod::ToString, |_, this, ()| {
            Ok(format!("orbit.view({})", this.id))
        });
        methods.add_method("buffer", |_, this, ()| {
            this.with(|e| {
                Ok(BufferHandle {
                    id: e.views[&this.id].buffer,
                    w: this.w.clone(),
                })
            })
        });
        methods.add_method("selections", |lua, this, ()| {
            let ranges: Vec<(usize, usize)> = this.with(|e| {
                let text = &e.buffers[&e.views[&this.id].buffer].text;
                Ok(e.views[&this.id]
                    .selection
                    .iter()
                    .map(|r| (text.char_to_byte(r.anchor), text.char_to_byte(r.head)))
                    .collect())
            })?;
            let t = lua.create_table()?;
            for (a, h) in ranges {
                let r = lua.create_table()?;
                r.set("anchor", a)?;
                r.set("head", h)?;
                t.push(r)?;
            }
            Ok(t)
        });
        methods.add_method("cursor", |_, this, ()| {
            this.with(|e| {
                let text = &e.buffers[&e.views[&this.id].buffer].text;
                let c = e.views[&this.id].selection.primary().cursor(text.slice(..));
                Ok(text.char_to_byte(c))
            })
        });
        methods.add_method("primary", |_, this, ()| {
            this.with(|e| Ok(e.views[&this.id].selection.primary_index() + 1))
        });
        methods.add_method(
            "set_selections",
            |_, this, (list, primary): (Vec<Table>, Option<usize>)| {
                // Read Lua values before borrowing the editor.
                let mut raw = Vec::new();
                for t in list {
                    raw.push((t.get::<usize>("anchor")?, t.get::<usize>("head")?));
                }
                this.with(|e| {
                    let text = e.buffers[&e.views[&this.id].buffer].text.clone();
                    let mut ranges = Vec::new();
                    for (a, h) in raw {
                        ranges.push(Range::new(byte_to_char(&text, a)?, byte_to_char(&text, h)?));
                    }
                    let sel = Selection::new(ranges, primary.unwrap_or(1).saturating_sub(1));
                    e.views.get_mut(&this.id).unwrap().selection = sel;
                    e.finish_command();
                    Ok(())
                })
            },
        );
    }
}
