# Orbit

A modal terminal text editor where the shell and the buffer merge.

- **Helix-style editing:** select, then act, with multiple cursors.
- **Emacs-style hackability:** almost everything is a Lua command you can
  read, copy into your config and change.
- **The shell in the buffer:** run a line and its output streams in below,
  pipe selections through commands, and run programs and REPLs in buffers.
  Folders and git branches are editable text.
- **Agent-native:** a local socket (`orbit ctl`) and an MCP server
  (`orbit mcp`) let other programs drive the editor.

## Install

Download a build for Linux, macOS or Windows from the
[releases page](https://github.com/lubabs770/orbit/releases), unpack it, and
run `orbit` from the folder (it finds its `runtime/` next to the binary).

Or build from source (Rust 1.90+ and a C compiler):

```sh
git clone https://github.com/lubabs770/orbit && cd orbit
cargo build --release
./target/release/orbit README.md
```

```
orbit [--clean] [FILES..]   edit files (--clean skips your config)
orbit ctl <...>             talk to a running orbit
orbit mcp [--no-shell]      an MCP server so agents can drive it
orbit --health              language servers, formatters and linters found
```

## Where to go next

- [User guide](user-guide.md): everything, from the first run on.
- [Lua API](lua-api.md): the reference for your `init.lua`.
