# Orbit

A modal terminal text editor where the shell and the buffer merge. Helix-style
selection → action with multiple cursors, Emacs-style hackability in Lua, and
agent-native state over a local socket.

**Docs: <https://lubabs770.github.io/orbit/>** · Downloads:
[releases](https://github.com/lubabs770/orbit/releases) · Design:
[docs/superpowers/specs/2026-12-21-orbit-design.md](docs/superpowers/specs/2026-12-21-orbit-design.md).

Status: v0.4.0 (milestones 1–4: core editor, shell, language servers and
git, process buffers and runbooks). AI (milestone 5) is in review.

## Install from source

```sh
git clone https://github.com/lubabs770/orbit && cd orbit
cargo build --release
./target/release/orbit README.md
```

Rust 1.90+ and a C compiler (LuaJIT and the tree-sitter grammars are built in).
Orbit finds its `runtime/` folder next to the binary, in `../share/orbit/runtime`,
or through `ORBIT_RUNTIME`.

```
orbit [--clean] [FILES..]   edit files (--clean skips your config)
orbit ctl <...>             talk to a running orbit
orbit mcp [--no-shell]      an MCP server so agents can drive it
```

## Keys

Helix's keymap: select first, then act. Every key runs a named command, and
`:` accepts any command name.

| Keys | What |
| --- | --- |
| `h j k l`, `w b e`, `W B E` | move / select by word |
| `gg ge gh gl gs`, `G` | file start/end, line start/end/first char, go to line |
| `f t F T` + char | find on the line |
| `x`, `%`, `s`, `<A-s>` | select line, all, by regex, split into lines |
| `C`, `<A-C>`, `,`, `;` | add a cursor below/above, keep primary, collapse |
| `/ n N` | search |
| `d c y p P r ~` | delete, change, yank, paste, replace char, toggle case |
| `i a I A o O` | insert modes |
| `u U` | undo, redo (`:earlier 10m`, `:later 3` walk the undo tree) |
| `<space>y p P` | system clipboard: copy, paste after, paste before |
| `v` | select mode (extend) |
| `<space>f b t` | pick a file, buffer, theme |
| `<space>w…`, `<C-w>…` | windows: `v` split, `s` split, `w` next, `q` close, `o` only |
| `<space>F`, `<space>q` | open a floating scratch, close it |
| `<A-!>` | run the line (or each selection) as a shell command; output streams in below |
| `! \|` | insert a command's output; pipe selections through a command |
| `<space>r`, `<C-c>` | run the file or selection; stop this buffer's jobs |
| `-`, `orbit .`, `:branches` | a folder (or git branches) as text: edit names, delete and add lines, `:w` applies |
| `<space>r` in markdown, `:runbook-all` | run a code block; its output goes in a block below, folded when long |
| `zf za zo zc zR zM` | folds |
| `Alt-\`, `Tab` (insert) | AI ghost text: ask for a suggestion, take it (`orbit.ai.ghost = true` for automatic) |
| `<space>c`, `:agent NAME` | a coding agent (Claude, Gemini, any ACP agent) in a buffer |
| `<space>i`, `<space>I`, `:ai-log` | AI: rewrite each selection by an instruction; ask about the code; what was sent and what it cost |
| `:term [cmd]`, `<space>e` | a program (REPL, server, shell) in a buffer; send the line or selection to the file's REPL |
| `K gd gr <space>a <space>R` | language servers: docs, definition, references, code actions, rename (`orbit --health`) |
| `ms( md( mr([ mi( mm` | surround: add, delete, replace, select inside, match |
| `]g [g <space>gb <space>gr` | git: next/previous change, blame, reset |
| `:w :q :q! :wq :e :vs :sp :theme :lua :source :messages` | the usual |

Counts work (`3w`, `2f,`). A which-key panel shows the next keys after a prefix.

## Configure

Config lives in `~/.config/orbit/init.lua` (`$XDG_CONFIG_HOME`, `%APPDATA%\orbit`
on Windows). Modules go in `~/.config/orbit/lua/`, themes in
`~/.config/orbit/themes/`. Orbit's own Lua is in `runtime/lua/`: read it, copy
it, override it.

```lua
orbit.option.set("theme", "onedark")
orbit.option.set("line_numbers", "relative")
orbit.keymap.set("normal", "<space>h", function(ctx)
  orbit.message("hello x" .. ctx.count)
end, { desc = "say hello" })
orbit.on("buffer.saved", function(ev) orbit.message("saved " .. ev.buffer:name()) end)
```

Start with the [user guide](docs/user-guide.md); example plugins are in [examples/](examples). The full API: [docs/lua-api.md](docs/lua-api.md). Themes use Helix's format; the
built-in `terminal` theme follows your terminal's own colours.

**The default theme, `pick-a-theme`, is ugly on purpose.** Press `<space>t` to
preview the others and pick one, then make it stick with
`orbit.option.set("theme", "<name>")` in `init.lua`.

## Talk to it: `orbit ctl`

Each Orbit listens on a private local socket and sets `ORBIT_SOCKET` for the
programs it starts. JSON-RPC 2.0, one object per line.

```sh
orbit ctl state                     # mode, buffers, views, selections
orbit ctl commands                  # every command name
orbit ctl run move.down             # run any command
orbit ctl read 1                    # a buffer's text
orbit ctl sel get                   # the focused view's selections
orbit ctl raw buffer.edit '{"id":1,"from":0,"to":0,"text":"hi"}'
```

Coding agents can drive it too: `orbit mcp` is an MCP server (`claude mcp
add orbit -- orbit mcp`). It can read, edit (each edit is one undo step),
open files and run commands, shell included. `--no-shell` restricts it.

## Crashes

If Orbit panics, it restores the terminal and saves unsaved buffers. Next time,
`:recover` opens them and `:recover-clear` discards them. Saves are atomic.

## License

Licensed under either of [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT) at your option.
Themes in `runtime/themes/` are ported from Helix and remain under MPL-2.0.
