# Orbit — Design Spec

Date: 2026-12-21 · Status: draft for review · Scope: vision + roadmap + **Milestone 1 (core editor)** in detail

## 1. Vision

Orbit is a modal terminal text editor in the line of Vim, Emacs and Helix. You live inside it: the shell and the buffer merge, so commands, their output, files, processes and agents are all buffers you edit with one keymap and one scripting language.

Principles:

1. **Ridiculously hackable.** Emacs-style: a small Rust core, most behaviour written in Lua, every built-in readable and redefinable live. Long-term the API is strong enough to absorb anything: mail, chat, git UIs, eventually other programs' windows.
2. **Opinionated defaults, everything configurable.** It ships complete ("the things that should just be there" are there), and every default can be changed.
3. **No plugin chaos.** No plugin manager and no registry. Orbit never downloads anything. Extensions are files in the config folder. The Lua API is versioned and stable within a major version.
4. **Dead simple to reason about.** One runtime (Lua), one command registry, one protocol (JSON-RPC) shared by the socket, the CLI, MCP and the TUI.
5. **Agent-native.** Editor state can be read by machines, and every action is a named command, so AI agents use Orbit through the same command list a human does.
6. **For everybody from day one.** macOS, Linux, Windows. License: MIT OR Apache-2.0. Real docs.

## 2. Feature inventory (all milestones)

**Editing.** Helix selection → action model and Helix-based keymap. Multiple cursors as a core primitive. Modes: Normal, Insert, Select (Helix's), `:` prompt. `<space>` leader. Built-in which-key: a full-width panel above the statusline, on by default with a ~400 ms delay.

**Shell ↔ buffer merge.**
- `!` runs a line or selection through the shell and streams output inline, or into a new buffer (focused or not), or replaces the selection.
- Command output is editable, and edits are applied back through small Lua adapters (e.g. `git branch`: rename a line → rename the branch, delete a line → delete it). Dired is the built-in example.
- Multiple cursors become parallel jobs: one process per selection, each result returned in place.
- Process buffers: REPLs, servers and `tail -f` live as buffers. Selections can be sent to them, and closing the buffer kills the process.
- Runner: "run" picks the runtime from the shebang first, then from a configurable table keyed by file type (`.py`→`python3`, `.js`→`node`, `.sh`→`sh`, `.rs`→`cargo run`/`rust-script`, `.go`→`go run`, `.lua`→runs **inside Orbit**). It runs the whole file with no selection, or each selection (in parallel) when there is one.
- Runbooks: code blocks in markdown are runnable using their fence language. Output folds in under the block, re-running replaces it, and the file stays plain markdown.

**Built in.** Tree-sitter. LSP + linters + formatters auto-configured per language from a built-in table. Orbit detects servers on PATH and never installs them; `orbit --health` lists what's missing with install commands. Auto-pairs, surround. Git: gutter markers + inline blame, with git data exposed to Lua so a magit-style UI can be a plugin. A large theme set (Helix theme format, Helix themes ported) plus the `terminal` theme (live palette from the terminal).

**AI.** (1) Orbit as an MCP server so agents can drive it. (2) Agents inside Orbit as buffers (process buffers + Agent Client Protocol). (3) Inline ghost-text completion with your choice of provider (Anthropic / OpenAI / Ollama). (4) Machine-readable state over a socket + CLI. (5) AI as a selection → action, parallel across cursors.

## 3. Roadmap

Each milestone gets its own spec → plan → implementation cycle.

| # | Milestone | Contents |
|---|---|---|
| 1 | **Core editor** | Buffers, selections, transactions/undo, modes, Helix keymap, tree-sitter, themes + `terminal` theme, splits + floats, pickers, statusline, which-key, cursor trail, Lua config, **state socket + `orbit ctl`** |
| 2 | Shell merge | `!` (inline / new buffer / replace), `\|` pipe, parallel jobs, runner + runtime detection, running a selection of Lua |
| 3 | Smart editing | LSP + linters (auto-config, `--health`), auto-pairs, surround, git gutter markers + blame, **MCP server** |
| 4 | Everything is a buffer | Dired, editable command output + adapter API, process buffers, runbooks |
| 5 | AI | Agent buffers (ACP), ghost-text completion, AI selection → action, provider config |
| 6 | Ridiculous | Custom buffer types and full Lua API, proven by plugins (mail, magit-style git) |

## 4. Milestone 1 — Core editor (detailed design)

### 4.1 Architecture

Cargo workspace, four crates:

| Crate | Responsibility | Depends on |
|---|---|---|
| `orbit-core` | text, selections, transactions, undo, modes, keymap, command registry, events, tree-sitter, layout tree | `ropey`, `tree-sitter` |
| `orbit-lua` | LuaJIT runtime, Lua API bindings, loading built-in + user Lua | `orbit-core`, `mlua` (LuaJIT, vendored) |
| `orbit-tui` | terminal drawing, input, terminal palette query, animations | `orbit-core`, `crossterm`, `ratatui` |
| `orbit` | binary: wiring, socket server, `orbit ctl` CLI, crash recovery | all of the above |

`orbit-core` has no knowledge of terminals or Lua.

**Keypress flow:** key → keymap → command name → registry → Rust fn or Lua fn → transaction → buffer + undo history → event (`buffer-changed`, …) → Lua hooks, socket subscribers → TUI redraw.

**The TUI is just another client.** It reads state, runs commands and subscribes to events through the same API the socket, the CLI and (later) MCP use. Nothing the editor can do is hidden from Lua, scripts or agents.

**Commands are the universal unit.** Every action is a named command (`move.word`, `select.line`, `save`, `picker.files`) with a description. Commands can be written in Rust or Lua, and defining a command with an existing name replaces it. Keymaps, which-key, the socket and MCP all refer to commands by name.

### 4.2 Data model

- **Buffer:** a `ropey` rope, an optional path (none = scratch), language, tree-sitter tree, undo history.
- **View:** a window onto a buffer, with scroll position and its own selection. Two views on the same buffer have independent cursors.
- **Selection:** a non-empty list of `Range { anchor, head }` plus a primary index. A cursor is a 1-character range. There is no separate multi-cursor mode, and every command acts on every range.
- **Transaction:** a change set plus the resulting selection. Selections in all views are moved through each change. One command produces one transaction, which is one undo step, regardless of cursor count. M1 has linear undo/redo; an undo tree is a later addition.
- **Modes:** Normal, Insert, Select (Helix semantics), and the `:` prompt. A mode is a named keymap, so Lua can define new ones.
- **Positions:** character indices into the rope. Conversion to UTF-16 for LSP comes in M3.
- **Tree-sitter:** incremental reparse after each transaction, used for highlighting in M1. Grammars are compiled per platform by GitHub Actions and included in release archives under `runtime/grammars/`. Orbit never fetches or compiles grammars on the user's machine.

### 4.3 Lua layer

- **Runtime:** LuaJIT via `mlua`, vendored into the binary. It runs on the main thread. Long-running work uses coroutines so it never blocks input. Heavy operations (search, regex, tree-sitter queries, diffing) are Rust functions exposed to Lua.
- **Load order:** `runtime/lua/` (Orbit's built-ins: keymap, statusline, which-key, Lua-written commands) → `~/.config/orbit/init.lua` → user modules via `require` from `~/.config/orbit/lua/`.
- **Config location:** `$XDG_CONFIG_HOME/orbit` or `~/.config/orbit` on macOS and Linux (not `~/Library`). `%APPDATA%\orbit` on Windows.
- **API surface (M1):**
  ```lua
  orbit.command.define(name, fn, { desc = "..." })
  orbit.command.run(name, args)
  orbit.keymap.set(mode, keys, command_name_or_fn)
  orbit.on(event, fn)              -- buffer-changed, mode-changed, buffer-opened, ...
  orbit.buffer.current()           -- text, path, language, edit()
  orbit.view.current():selections()
  orbit.option.set(name, value)    -- theme, picker backend, which-key delay, trail, wrap, ...
  orbit.api_version
  ```
  Motions are implemented in Rust and registered as named commands, so they can be wrapped or replaced.
- **Live evaluation:** `:lua <code>` and `:source <file>`. Running a selection of Lua arrives in M2.
- **Errors:** a Lua error never crashes Orbit. A short message goes to the statusline and full detail to a `*messages*` buffer. A broken `init.lua` still opens the editor with defaults and the error shown. `orbit --clean` skips user config.
- **Stability:** the API is stable within a major version.

### 4.4 UI

- **Layout:** a tiled layout tree (splits side by side or stacked, nested arbitrarily) plus a stack of floating windows. Each float has its own layout tree, and floats can open over floats to any depth. Pickers and which-key can render as floats.
- **Pickers:** files and buffers. Backend set by an option:
  - `nucleo` (built in, default)
  - `fzf`: the host `fzf` binary in filter mode (`fzf --filter <query>`), results shown in Orbit's own picker UI
  - more backends can be registered from Lua
- **Gutter:** line numbers (absolute or relative), with space reserved for git and diagnostic markers later.
- **Statusline:** built from Lua segments (mode, file, modified, git branch, position, …).
- **Which-key:** a full-width panel above the statusline after a configurable delay (default ~400 ms), listing next keys with command descriptions. It can be turned off.
- **Mouse:** click to place the cursor, scroll, drag to select.
- **Soft wrap:** an option, off by default. Buffer tabs are opt-in, off by default.
- **Drawing:** `ratatui`, redrawing only on input, events or resize. Grapheme-aware widths for emoji and CJK.
- **Cursor trail animation:** a smooth trail drawn with block characters when the cursor jumps. Drawing runs at ~60 fps only while an animation is active. Length, speed and on/off are configurable.
- **Themes:** Helix TOML theme format, Helix themes ported (they keep their MPL-2.0 headers). `:theme` switches live with a preview. Each theme sets `background = "terminal" | <color>`.
- **`terminal` theme:** at startup, query the terminal's 16 palette colours plus foreground and background through escape-sequence queries. Leave the background to the terminal by default (it can be overridden). Recolour live on terminal colour-change notifications where supported; otherwise re-query when the window regains focus.
- **Default shipped theme:** chosen by Sam before release.

### 4.5 State API

- Each instance listens on a private local endpoint: a Unix socket (mode 0600) under the runtime directory on macOS and Linux, a named pipe on Windows.
- **Protocol:** JSON-RPC 2.0, the same message format as LSP and MCP.
- **Methods (M1):** `state.get` (buffers, views, selections, mode, cwd), `command.list`, `command.run`, `buffer.read`, `buffer.edit`, `events.subscribe`.
- **CLI:** `orbit [files…]` opens the editor. `orbit ctl <method> …` talks to a running instance (`orbit ctl state`, `orbit ctl run save`, `orbit ctl sel get`).
- **Discovery:** Orbit sets `ORBIT_SOCKET` in the environment of every process it starts. Otherwise `orbit ctl` uses the most recent instance, or `--socket`.
- The M3 MCP server is a thin adapter over this API.

### 4.6 Safety

- **Atomic saves:** write a temp file in the same directory, fsync, rename over the original. File permissions are preserved.
- **Crash handling:** a panic hook restores the terminal and writes unsaved buffers to `$XDG_STATE_HOME/orbit/recovery/` (the platform equivalent elsewhere). The next launch offers to restore them.
- Lua errors are contained (4.3).

### 4.7 Testing

1. Unit tests in `orbit-core`: transactions, mapping selections through changes, undo/redo, keymap resolution.
2. Keystroke tests: a headless core fed key sequences, asserting the resulting text and selections (e.g. `"foo bar"` + `w d` → `"foo "`). This is the main way behaviour is tested.
3. Lua API tests written in Lua, run headless.
4. TUI snapshot tests using ratatui's test backend.

### 4.8 CI and release

GitHub Actions: tests + clippy + fmt on macOS, Linux and Windows on every push. A tag builds release archives (binary + `runtime/` with Lua and compiled grammars) for each platform. Packaging for Homebrew, the AUR and winget comes after M1.

## 5. Out of scope for M1

The shell merge (`!`, `|`, runner), LSP, auto-pairs, surround, git, MCP, dired, process buffers, runbooks, AI features, undo tree, GUI frontend. Each is assigned to a later milestone (section 3).

## 6. Open decisions (owner: Sam)

- Default shipped theme (before release).
- Exact `!` / `|` / `:shell` key behaviour. Working assumption for M2: `!` = inline stream, `|` = pipe and replace the selection, `:shell` = live shell buffer.
- Per-buffer shell sessions (each buffer with its own cwd/env) — decide in the M2 spec.
