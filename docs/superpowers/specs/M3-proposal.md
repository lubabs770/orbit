# M3 spec: smart editing

Status: **decided** (see the decision log). Sections 0 to 10 are the original
proposal, kept for the reasoning; where the log differs, the log wins.

## Decision log

Sam decided all eleven in person on **2026-12-21**.

| # | Decision | Final |
| --- | --- | --- |
| 0 | Shape | Three PRs in order: **M3a** LSP, diagnostics, completion, formatting, `--health`; **M3b** auto-pairs, surround, git; **M3c** MCP. |
| 1 | LSP client | Rust client, configured from Lua. |
| 2 | Features | The day-one tier: diagnostics, hover, goto definition/type/implementation, references, completion, signature help, rename, code actions, format, document symbols. |
| 3 | Servers | Built-in table in `runtime/lua/lsp.lua`, overridable; found on `PATH`, never installed; `--health` lists install commands. |
| 4 | Linters, formatters | LSP plus external formatters and linters from Lua tables. **Format on save is on** when a formatter is found. |
| 5 | Completion | Pops up as you type. |
| 6 | Diagnostics | Default: sign + underline + message at line end for errors. **All modes configurable**: `sign` (sign only), `default`, `inline` (every message inline). |
| 7 | Auto-pairs | On, simple rules. |
| 8 | Surround | Built in, Helix keys on `m`. |
| 9 | Git | Through the `git` command. |
| 10 | MCP | **Changed from the recommendation: everything allowed by default, shell included.** No `--allow-shell` flag; an optional flag may restrict it instead. |

M3 scope (from the roadmap): LSP and linters (auto-configured, `--health`),
auto-pairs, surround, git gutter markers and blame, and the **MCP server**.

The design spec already fixes some of this:
- Orbit never installs language servers. It finds them on `PATH`, and
  `orbit --health` prints the install commands.
- Git data is exposed to Lua, so a magit-style plugin can be built later.
- The MCP server wraps the existing JSON-RPC state API.

What M1/M2 already give M3:
- The jobs engine (pipes, process groups, a non-blocking poll), reused for
  servers, linters and `git`.
- Tracked marks, which keep diagnostics and git hunks anchored while you
  type.
- The commands registry, the which-key panel, and pickers (for the
  diagnostics and references lists).
- The socket that MCP wraps.
- `examples/surround.lua`, already a working surround.

## For Sam, in two texts

> **M3 (1/2):** Language servers built into Orbit in Rust, configured from a
> Lua table: rust-analyzer, pyright, lua-ls and friends, found on PATH and
> never installed. You get errors in the gutter and underlined, hover, go to
> definition and references, completion that pops up as you type, rename,
> code actions, and format on save when a formatter is found. `orbit --health`
> says what's missing.

> **M3 (2/2):** Auto-pairs on (skip over a closer, backspace deletes the
> pair), Helix-style surround on `m` (`ms` add, `md` delete, `mr` replace),
> git change markers in the gutter via the git command, blame on demand, and
> `orbit mcp` so agents can read and edit your buffers (no shell unless you
> allow it). Build it in 3 parts: LSP, then editing + git, then MCP. Reply
> "go" or change any of it.

---

## 0. One milestone or three

M3 is the biggest milestone so far. LSP alone is bigger than all of M2.

| Option | Shape |
| --- | --- |
| A. One branch, one PR | Simple to track, but it would be a huge PR to review. |
| **B. Three PRs in order** | **M3a** LSP, diagnostics, completion, formatting and `--health`. **M3b** auto-pairs, surround and git. **M3c** MCP. Each one is mergeable and useful on its own. |

**Recommend B.** M3b and M3c don't depend on LSP, so if LSP turns out hard,
the other two parts still ship.

## 1. The LSP client: Rust or Lua

| Option | Notes |
| --- | --- |
| **A. Rust client, Lua config** | Rust handles the protocol, sync, threads and position conversion (UTF-16 vs chars, which is easy to get wrong). Lua picks the servers, settings and keys. Each feature is a named command, so it can be replaced. |
| B. Client written in Lua | Most hackable, like Neovim. But slow on big documents, and the Lua API would have to grow a lot first. |

**Recommend A.** Dependencies: `lsp-types` (serde only) plus what's already
there. No async runtime: one reader thread per server, like the jobs engine.

## 2. Which LSP features are in M3

| Tier | Features |
| --- | --- |
| **In M3a** | Diagnostics, hover (`K`), go to definition / type / implementation (`gd gy gi`), references (`gr`, in a picker), completion, signature help, rename (`<space>R`), code actions (`<space>a`), format document / selection, document symbols (`<space>s`, picker) |
| Later (M3a+ or M6) | Inlay hints, semantic tokens, call hierarchy, workspace symbols, code lens, folding |

**Recommend the first tier.** It is what people miss on day one. The
second tier is polish that waits until real use asks for it.

## 3. Finding and configuring servers

| Option | Notes |
| --- | --- |
| **A. Built-in table in `runtime/lua/lsp.lua`, overridable** | Language → server command, root markers (`Cargo.toml`, `pyproject.toml`, `.git`...) and settings. Ships with rust-analyzer, basedpyright/pyright, lua-language-server, taplo, vscode-json-language-server, marksman, gopls, typescript-language-server, clangd. The first server found on `PATH` wins. |
| B. Users configure everything | No surprises, but no "it just works" either. |

**Recommend A.** Starting a server is automatic (the first file of that
language in that project root) and silent when the server is missing.
`orbit --health` and `:health` list each language with ✓/✗ and the exact
install command (`rustup component add rust-analyzer`, `npm i -g ...`).

## 4. Linters and formatters

Many linters and formatters (ruff, shellcheck, prettier, gofmt) are plain
programs, not servers.

| Option | Notes |
| --- | --- |
| A. LSP only | Simple, but loses ruff, shellcheck, prettier and others unless the user wraps them in a server. |
| **B. LSP plus external commands** | **Formatters:** an `orbit.formatters` table (`rust = "rustfmt"`, `python = "ruff format -"`, ...). The buffer is piped through the formatter with the M2 pipe code, as one undo step, and nothing changes if it fails. **Linters:** an `orbit.linters` table with a command plus a pattern like `%f:%l:%c: %m`. They run on save through the jobs engine, and their results show as diagnostics. |

**Recommend B.** It reuses M2 code (the pipe and the jobs engine).

**Sub-decision: format on save.**
- **Recommended:** on by default when a formatter for that language is
  found. Turn it off with `orbit.option.set("format_on_save", false)` or
  per language.
- Alternative: off by default.

## 5. Completion

| Option | Notes |
| --- | --- |
| **A. Pops up as you type** | Appears after 1 typed character, or right away after a trigger character like `.` or `::`, with about 100 ms of debounce. Sources are LSP plus words in open buffers, with fuzzy ranking by the existing nucleo matcher. |
| B. Manual only | `<C-x>` opens it. Calmer, but most people expect automatic. |

**Recommend A**, with `completion_auto = false` for B.

Keys:
- `<C-n>`/`<C-p>` or arrows move through the list.
- `<Tab>` or `<C-y>` accepts. `<Enter>` accepts only after you have moved in
  the list, so a plain Enter is always a newline.
- `<Esc>` closes the list and stays in insert mode.
- Snippets from servers are expanded as plain text in M3 (no placeholder
  jumping yet).

## 6. Showing diagnostics

| Option | Notes |
| --- | --- |
| A. Gutter sign only | Quiet; the message shows in the statusline when the cursor is on the line. |
| **B. Gutter sign + underline + message at line end for errors** | Warnings and hints get a sign and an underline only. The full message goes in a float on `<space>k` and in the statusline. |
| C. Everything inline | Noisy in files with many warnings. |

**Recommend B.** `]d`/`[d` jump to the next or previous diagnostic.
`<space>d` opens a picker for the file, `<space>D` for the workspace. The
statusline shows the error and warning counts.

## 7. Auto-pairs

| Option | Notes |
| --- | --- |
| **A. On, simple rules** | Typing an opener inserts its pair. Typing a closer that's already there skips over it. Backspace between an empty pair deletes both. Quotes pair only when the next character is a space, end of line, or a closer. Every rule works at every cursor. Pairs are set per language (Rust doesn't pair `'`, Lisp doesn't pair `'`). |
| B. On, tree-sitter aware | Also no pairing inside strings and comments. Better, but more code. It can come later using the same table. |
| C. Off by default | Some people hate auto-pairs. |

**Recommend A** with `auto_pairs = false` to turn it off. B is a later
improvement.

## 8. Surround

| Option | Notes |
| --- | --- |
| **A. Helix keys on `m`** | `ms(` adds a pair around every selection, `md(` deletes the nearest pair, `mr([` replaces one pair with another, `mi(`/`ma(` select inside or around, and `mm` jumps to the matching bracket. These are built in, written in Lua in `runtime/lua/surround.lua`. |
| B. Keep it as an example plugin | It's already in `examples/surround.lua`, but people expect it built in. |

**Recommend A.** The example plugin becomes the built-in, and `examples/`
keeps a smaller plugin.

## 9. Git: how Orbit gets the data, and what it shows

| Option | Notes |
| --- | --- |
| **A. Run the `git` command** | `git diff` against the index for gutter markers, and `git blame --porcelain` for blame. It runs through the jobs engine (never blocking) on open, save and focus. No new dependencies, and it matches the user's git exactly (hooks, config, worktrees). |
| B. libgit2 (`git2` crate) | Fast, but a big C dependency that could disagree with the user's git. |
| C. gitoxide (`gix`) | Pure Rust, but a large dependency tree. |

**Recommend A.** Without `git` on `PATH`, the gutter stays empty.

What Orbit shows:
- Gutter markers for added, changed and removed lines.
- `]g`/`[g` jump to the next or previous hunk.
- `<space>gb` shows blame for the current line in a float. `:blame` opens
  a blame view of the file.
- `<space>gr` resets a hunk.
- Blame as text after each line is off by default (`git_blame_inline = true`
  turns it on).
- Lua gets `orbit.git.hunks(buf)` and `orbit.git.blame(buf, line)`, for a
  future magit-style plugin.
- Staging and commits are left out of M3. They belong in a git plugin
  (M6).

## 10. The MCP server

| Option | Notes |
| --- | --- |
| **A. `orbit mcp` over stdio, a bridge to the running editor's socket** | An agent (Claude Code or any other MCP client) is configured with the command `orbit mcp`. It connects to `$ORBIT_SOCKET` or the latest instance, so it drives the editor you are looking at. No new network listener. |
| B. Built-in HTTP server | Works with remote agents, but adds a port to secure. Could come later. |

**Recommend A.** Dependencies: none new (JSON-RPC over stdio is the same
code as the socket).

The tools it offers:
- `state`: open buffers, the focused buffer, mode and selections.
- `read_buffer`, with an optional line range.
- `edit_buffer`: replacements by range. Each edit is one undo step, so you
  can `u` an agent's change.
- `open_file`, `list_commands`, `run_command`, `diagnostics`, `select`.

**Sub-decision: what an agent may do.**

| Option | Notes |
| --- | --- |
| **A. Read and edit by default; shell needs `--allow-shell`** | `run_command` refuses `shell.*` and the runner unless the flag is given. |
| B. Everything by default | It's your own agent on your own socket, but an agent could run commands through Orbit without you seeing a prompt. |
| C. Read-only by default | Safest, but agents can't make edits. |

**Recommend A.**

## Summary of recommendations

0. Three PRs: LSP (M3a), editing + git (M3b), MCP (M3c).
1. Rust LSP client, servers configured in Lua.
2. Day-one feature set: diagnostics, hover, goto, references, completion,
   signature help, rename, code actions, format, symbols.
3. Built-in server table with root markers, auto-started, `--health` lists
   install commands.
4. LSP plus external formatters/linters from Lua tables; format on save on
   when a formatter is found.
5. Completion pops up as you type (option to make it manual); Enter is safe.
6. Diagnostics: gutter + underline, error text at line end, `]d [d`, pickers.
7. Auto-pairs on with simple rules, per language, multi-cursor.
8. Helix surround on `m`, built in.
9. Git through the `git` command: gutter, hunk jumps, blame float, Lua API.
10. `orbit mcp` stdio bridge; read + edit by default, shell only with
    `--allow-shell`.

New core primitives M3 needs either way:
- **Decorations**: gutter signs, underlines and text at the end of a line,
  attached to tracked marks.
- **A popup layer** for completion, hover and signature help, built on the
  existing floats.
