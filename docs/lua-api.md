# Orbit Lua API (v1)

Lua is LuaJIT, built into Orbit. Your config is `~/.config/orbit/init.lua`
(`$XDG_CONFIG_HOME/orbit`, `%APPDATA%\orbit` on Windows). Modules go in
`~/.config/orbit/lua/` and load with `require`. Orbit's own Lua lives in
`runtime/lua/` and can be read and overridden. `orbit --clean` skips your
config.

Everything Orbit does is a named **command**. Keys, `:`, the socket
(`orbit ctl`) and Lua all run commands by name. Defining a command with an
existing name replaces it, built-ins included.

Errors never crash Orbit. A failing command or hook shows a message, and
the full error goes to the `*messages*` buffer.

## orbit.api_version
`1`. Stable for every Orbit 1.x release.

## Commands
```lua
orbit.command.define("hello", function(args, count)
  orbit.message("hello " .. (args[1] or "world") .. " x" .. count)
end, { desc = "say hello" })

orbit.command.run("move.word.next_start")       -- any command, by name
orbit.command.run("file.open", "README.md")      -- extra values become args
orbit.command.list()                             -- { {name=, desc=}, ... }
```
Everything a command does is one undo step, including edits made by
commands it runs.

## Keys
```lua
orbit.keymap.set("normal", "<space>h", "hello")              -- command name
orbit.keymap.set("normal", "<space>x", function() ... end)   -- or a function
orbit.keymap.group("normal", "<space>g", "git")              -- which-key label
```
Notation: plain characters, `<space> <ret> <esc> <tab> <bs> <del> <lt> <gt>
<left> <right> <up> <down> <home> <end> <pgup> <pgdn> <F1>`, and modifiers
`<C-x> <A-x> <S-x>`. Modes: `"normal" "insert" "select"` or any name you
make up (switch with `orbit.mode.set(name)`).

## Events
```lua
orbit.on("buffer-changed", function(ev) end)  -- ev.buffer
orbit.on("mode-changed",   function(ev) end)  -- ev.mode
orbit.on("buffer-opened",  function(ev) end)
orbit.on("buffer-saved",   function(ev) end)
```

## Buffers and views (handles by id)
```lua
local buf = orbit.buffer.current()     -- or orbit.buffer.get(id)
buf.id, buf:path(), buf:language(), buf:modified(), buf:line_count()
buf:text()                             -- whole text
buf:line(n)                            -- 1-based line, without the newline
buf:edit(from, to, text)               -- 0-based char offsets, one undo step

local view = orbit.view.current()
view.id, view:buffer()                 -- a buffer handle
view:selections()                      -- { {anchor=, head=}, ... }, 0-based chars
view:primary()                         -- index (1-based) of the primary range
view:set_selections(list, primary)
```
A handle whose buffer or view was closed raises an error when used.

## Options
```lua
orbit.option.set("theme", "onedark")
orbit.option.get("which_key_delay_ms")   -- 400
```
`theme`, `theme_background` (`"terminal"` or a colour), `which_key`,
`which_key_delay_ms`, `line_numbers` (`"absolute" "relative" "off"`),
`soft_wrap`, `buffer_tabs`, `picker_backend` (`"nucleo" "fzf"` or a
registered name), `cursor_trail`, `cursor_trail_len`, `cursor_trail_ms`,
`mouse`, `tab_width`, `scrolloff`.

## Misc
```lua
orbit.message("text")            -- statusline + *messages*
orbit.mode.get()                 -- "normal"
orbit.mode.set("select")
orbit.picker.register_backend("mine", function(items, query) return ranked end)
orbit.statusline.left / .right   -- lists of functions returning text or {text=, style=}
```
