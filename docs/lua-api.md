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
`1`. Stable for every Orbit 1.x release, except sections marked
**experimental**.

## Numbers
- Lines, columns and list positions are **1-based**.
- Text offsets are **0-based byte offsets** (gaps between bytes), matching
  `string.find`/`string.sub` on `buf:text()` minus one. An offset inside a
  multi-byte character is an error.

## Commands
```lua
orbit.command.define("hello", function(ctx)
  -- ctx.args (list of strings), ctx.count (>= 1), ctx.count_given (bool);
  -- more fields may be added later
  orbit.message("hello " .. (ctx.args[1] or "world") .. " x" .. ctx.count)
end, { desc = "say hello" })

orbit.command.run("move.word.next_start")              -- any command, by name
orbit.command.run("file.open", { "README.md" })        -- args
orbit.command.run("move.down", nil, { count = 3 })     -- count
orbit.command.list()                                   -- { {name=, desc=}, ... }
orbit.command.await_char("surround.add")  -- the next typed character runs it, as ctx.args[1]
```
Everything a command does is one undo step, including edits made by
commands it runs and by hooks it triggers. A failing `command.run` raises a
Lua error, so `pcall` works.

## Keys
```lua
orbit.keymap.set("normal", "<space>h", "hello")                 -- command name
orbit.keymap.set("normal", "<space>x", function(ctx) end, { desc = "do x" })
orbit.keymap.group("normal", "<space>g", "git")                 -- which-key label
orbit.keymap.del("normal", "<space>h")
```
Notation: plain characters, `<space> <ret> <esc> <tab> <bs> <del> <lt> <gt>
<left> <right> <up> <down> <home> <end> <pgup> <pgdn> <F1>`, and modifiers
`<C-x> <A-x> <S-x>`. Modes: `"normal" "insert" "select"`, or your own
after `orbit.mode.define(name)`. Once your config has loaded, a key bound to
a command or mode that doesn't exist is reported as an error (and by
`orbit --health`); defining it later in the same config is fine.

## Events
```lua
local id = orbit.on("buffer.changed", function(ev) end)  -- ev.buffer (handle)
orbit.on("mode.changed",  function(ev) end)              -- ev.mode
orbit.on("buffer.opened", function(ev) end)              -- ev.buffer
orbit.on("buffer.saved",  function(ev) end)              -- ev.buffer
orbit.on("job.finished",  function(ev) end)              -- ev.buffer, ev.command, ev.code (-1 = killed)
orbit.off(id)
orbit.defer(function() end)   -- run after the current command finishes
```
Hooks run after the command that caused the event, never in the middle of
it. Repeated events from one command are merged. Payload fields may be
added later.

## Buffers and views (handles by id)
```lua
local buf = orbit.buffer.current()     -- or orbit.buffer.get(id)
orbit.buffer.list()
buf.id, buf:path(), buf:name(), buf:language(), buf:modified()
buf:kind()   -- nil for a file; "terminal", "process", "agent"...
buf:line_count(), buf:len()            -- len in bytes
buf:text()                             -- whole text
buf:line(n)                            -- line n, without the newline
buf:edit(from, to, text)               -- byte offsets
buf:edit({ {from, to, text}, ... })    -- many at once, original offsets
buf:offset_to_pos(o)                   -- line, col (col in bytes, 1-based)
buf:pos_to_offset(line, col)

local view = orbit.view.current()      -- or orbit.view.get(id)
view.id, view:buffer()                 -- a buffer handle
view:selections()                      -- { {anchor=, head=}, ... } byte offsets
view:primary()                         -- index of the primary range
view:cursor()                          -- byte offset of the primary cursor
view:set_selections(list, primary)
```
Edits join the current command's undo step. Handles compare with `==`. A
handle whose buffer or view was closed raises an error when used.

## Options
```lua
orbit.option.set("theme", "onedark")
orbit.option.get("which_key_delay_ms")   -- 400
```
`theme`, `theme_background` (`"terminal"` or a colour), `which_key`,
`which_key_delay_ms`, `panel_max_height` (rows for the which-key and
completion panel, 12), `output_split` (`"below" "right"`: where command
output and `:term` open), `show_keys` (the keys overlay, off), `terminal_escape` (`"<C-\\>"`: the key that leaves a terminal for normal mode), `zoxide` (look up folder names with zoxide, on), `line_numbers` (`"absolute" "relative" "off"`),
`soft_wrap`, `buffer_tabs`, `picker_backend` (`"nucleo" "fzf"`), `cursor_trail`, `cursor_trail_len`, `cursor_trail_ms`,
`mouse`, `tab_width`, `scrolloff`, `shell_output` (`"inline" "buffer"
"buffer-background" "replace"`), `shell_stream`, `diagnostics` (`"sign" "default" "inline"`),
`format_on_save`, `completion_auto`, `auto_pairs`, `git_blame_inline`.

## Misc
```lua
orbit.message("text")            -- statusline + *messages*
orbit.message("bad", "error")
orbit.mode.get()                 -- "normal"
orbit.mode.set("select")
```

## Statusline (experimental)
```lua
-- functions get the view being drawn and return text or {text=, style=}
table.insert(orbit.statusline.left, function(view) return view:buffer():name() end)
orbit.statusline.right
```

## Language servers, formatters, linters
```lua
orbit.lsp.languages.<lang> = {
  extensions = { "ext" }, roots = { "marker-file" },
  servers = { { name = "x", cmd = { "x", "--stdio" }, install = "how to install",
                settings = {}, init_options = {} } },   -- first one found on PATH wins
}
orbit.formatters.<ext> = "cmd args %f"      -- stdin in, stdout out; %f = file path
orbit.linters.<ext> = { cmd = "cmd %f", pattern = "(?P<line>\\d+):(?P<message>.*)" }
```
Commands: `lsp.hover`, `lsp.definition`, `lsp.type_definition`,
`lsp.implementation`, `lsp.references`, `lsp.symbols`, `lsp.rename`,
`lsp.code_actions`, `lsp.format`, `lsp.complete`, `lsp.signature`,
`lsp.restart`, `diagnostics.next`, `diagnostics.prev`, `diagnostics.picker`,
`diagnostics.workspace`, `diagnostics.show`, `health`.

## Pairs, surround, git
```lua
orbit.pairs("py", "()[]{}\"\"''")   -- auto-pairs for .py files ("" ext = every other file)
orbit.git.hunks()                   -- { {kind="added"|"changed"|"removed", first=, last=, old=}, ... }
orbit.git.blame(line)               -- {commit=, author=, date=, summary=, committed=} (runs git now)
```
Commands: `surround.add`, `surround.delete`, `surround.replace`,
`surround.select_inside`, `surround.select_around`, `surround.match`,
`git.next_hunk`, `git.prev_hunk`, `git.reset_hunk`, `git.blame_line`,
`git.blame`, `git.refresh`.

## Terminals

Command: `terminal.open [command]` (default: your shell). While its program
runs, `buf:text()` is what the terminal held when you last went to normal
mode there; `orbit ctl read` always gets the current text.

## Process buffers
```lua
local b = orbit.process.open("python3", { focus = false, cwd = "/tmp" })  -- buffer id; nil command = your shell
orbit.process.send(b, "print(6*7)")   -- goes in as an input line (each line sent with Enter)
orbit.process.list()                  -- { {buffer=, command=, running=}, ... }
orbit.repl.py = "python3"             -- the REPL <space>e starts for .py files
```
Commands: `process.open`, `process.send_input`, `process.history_prev`,
`process.history_next`, `process.interrupt`, `process.eof`, `process.kill`,
`repl.send`, `repl.attach`.

## Editable listings (adapters)
```lua
orbit.adapter.define("words", {
  list = function(ctx)                -- ctx.arg; set ctx.title, ctx.cwd if you like
    -- an item may add details = { "col", ... }: dimmed columns before it
    return { "one", { id = "2", text = "two" } }   -- one line each
  end,
  apply = function(ctx, ch)           -- on :w; error() or return a string to fail
    -- ch.renamed = { {id=, text=} }, ch.deleted = { id }, ch.added = { text }
  end,
  keys = { ["<ret>"] = function(ctx) orbit.message(ctx.item.id) end },  -- normal mode
})
orbit.adapter.open("words", "arg", "2")   -- adapter, arg, item id to put the cursor on
orbit.adapter.current()                    -- {adapter=, arg=, buffer=, items={ {id=, text=} }} or nil
                                           --   items: every selected line's, the primary's first
orbit.adapters                             -- every defined adapter, by name
```
`:w` lists again after `apply`, so the buffer shows what is really there.
It asks first when something would be deleted.

Helpers adapters use:
```lua
orbit.fs.list(dir)          -- { {name=, dir=true|false, size=, modified=, created=,
                            --    link=, mode="-rw-r--r--", owner=}, ... }, folders first;
                            --    times are Unix seconds; created, mode, owner may be nil
orbit.fs.rename(from, to)   -- makes to's folder; refuses an existing to
orbit.fs.trash(path)        -- system trash; an error (nothing deleted) if it can't
orbit.fs.mkdir(path)  orbit.fs.touch(path)  orbit.fs.is_dir(path)  orbit.fs.exists(path)
orbit.exec({ "git", "status" }, { cwd = dir })  -- waits: {code=, stdout=, stderr=}
orbit.exec({ "qlmanage", "-p", f }, { detach = true })  -- starts it, returns {code=0, pid=} at once
orbit.which("rg")           -- the program's path on PATH, or nil
```
Commands: `adapter.open`, `adapter.apply`, `adapter.refresh`,
`adapter.confirm`, `files.parent`, `files.preview`, `preview.show <path>`,
`preview.close`, `git.branches`.

## AI
```lua
orbit.ai.providers.NAME = {
  format = "anthropic" | "openai", url = "...", model = "...",
  effort = "low",           -- Anthropic: output_config.effort
  max_tokens = 16000,
  key_env = "ANTHROPIC_API_KEY", key_cmd = "...",   -- else the `ant` sign-in (Anthropic)
  fallbacks = "default",    -- Anthropic server-side refusal fallback
  thinking = "disabled",    -- Anthropic thinking.type (where the model allows it)
}
-- format = "ollama": ghost text uses /api/generate with `suffix` (native
-- fill-in-the-middle); other features its OpenAI-compatible /v1 API
orbit.ai.ghost = false                          -- suggestions while typing
orbit.ai.ghost_delay_ms = 300
orbit.ai.use = { edit = "claude", ask = "claude", ghost = "haiku" }
orbit.ai.file_lines = 3000                      -- a cursor-only action's context
orbit.ai.prices["model"] = { input, output, cache_read }  -- $ per million tokens
orbit.ai_pending()                              -- requests still out
```
Commands: `ai.edit` (`<space>i`, `:ai <instruction>`), `ai.ask` (`<space>I`,
`:ai-ask`), `ai.log` (`:ai-log`), `ai.ghost` (`Alt-\` in insert mode). Theme
scope for ghost text: `ui.virtual.ghost` (falls back to `comment`).

## Agents
```lua
orbit.agents = {
  default = "claude",   -- what <space>c starts
  mcp = true,           -- give agents `orbit mcp`
  claude = { cmd = { "claude-agent-acp" }, install = "npm install -g @zed-industries/claude-agent-acp" },
  gemini = { cmd = { "gemini", "--experimental-acp" }, install = "..." },
}
```
Commands: `agent.open` (`<space>c`), `agent.start NAME` (`:agent NAME`),
`agent.send` (Enter in the buffer), `agent.cancel` (Ctrl-C),
`agent.answer` (`:agent-answer`).

## Runbooks and folds
```lua
orbit.runbook.fold_over = 10               -- fold output longer than this
orbit.runbook.aliases.python = "py"        -- fence language -> runner key
orbit.runbook.sessions.py = {              -- how `session` blocks run
  cmd = "...",                             -- the program (one per session)
  send = function(file, done) ... end,     -- text that runs the block's file, then prints done
}
orbit.process.capture(buf, sentinel, line, fold_over, file)
  -- the process's next output, up to a line ending in sentinel, goes in
  -- the current buffer before line (1-based); file is deleted after.
  -- When it goes in, job.finished fires with command = sentinel.
orbit.process.cancel_captures(first, last)  -- forget captures aimed at those lines
buf:fold(first, last, closed)  buf:folds()  -- 1-based lines
```
Commands: `runbook.run`, `runbook.run_all` (`:runbook-all`),
`shell.stream_into`, `shell.stop_into FIRST LAST`, `fold.create` (`zf`), `fold.toggle` (`za`),
`fold.open`/`fold.close` (`zo`/`zc`), `fold.open_all`/`fold.close_all`
(`zR`/`zM`).
