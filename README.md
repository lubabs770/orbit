<img src="assets/icon.png" width="128" alt="Orbit's icon: a glass Klein bottle">

# Orbit

A modal terminal text editor where the shell and the buffer merge. Helix-style
selection → action with multiple cursors, Emacs-style hackability in Lua, and
agent-native state over a local socket.



### installation
```sh
# macOS (Apple Silicon) and Linux (x86_64)
curl -fsSL https://orbit-editor.pages.dev/install.sh | sh
```
```
# Windows (PowerShell)
irm https://orbit-editor.pages.dev/install.ps1 | iex
```

 

### Install from source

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


### **Docs: <https://lubabs770.github.io/orbit/>**



<br>
<br>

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

Start with the [user guide](https://orbit-editor.pages.dev/guide); example plugins are in [examples](https://orbit-editor.pages.dev/examples). The full API: [docs/lua-api.md](docs/lua-api.md). Themes use Helix's format; the
built-in `terminal` theme follows your terminal's own colours.

<br>
<br>


## orbit ctl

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

<br>
<br>


## AI
Coding agents can drive it too: `orbit mcp` is an MCP server (`claude mcp
add orbit -- orbit mcp`). It can read, edit (each edit is one undo step),
open files and run commands, shell included. `--no-shell` restricts it.

<br>
<br>

## Crashes

If Orbit panics, it restores the terminal and saves unsaved buffers. Next time,
`:recover` opens them and `:recover-clear` discards them. Saves are atomic.

<br>
<br>

## License

Licensed under either of [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT) at your option.
Themes in `runtime/themes/` are ported from Helix and remain under MPL-2.0.
