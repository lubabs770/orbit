# M4 spec: everything is a buffer

Status: **decided** (see the decision log). The sections below are the
original proposal, kept for the reasoning; where the log differs, the log
wins.

## Decision log

Sam answered by SMS on **2026-12-22**: go, **all fourteen as recommended**.

| # | Decision | Final |
| --- | --- | --- |
| 0 | Shape | Three PRs in order: **M4a** process buffers, **M4b** editable output + file manager, **M4c** runbooks. |
| 1 | Process buffers | A PTY; the buffer is plain editable text, colour and cursor codes stripped. *Built with `libc::openpty` (already a dependency) instead of `portable-pty` (9 more crates); Windows gets pipes for now.* |
| 2 | Input | Comint style: text after the last output is the input; `Enter` sends, `Alt-p`/`Alt-n` history, `Ctrl-c`/`Ctrl-d` go to the program. |
| 3 | Send to REPL | `orbit.repl` table per language; `<space>e` sends selections, starting the REPL if needed. |
| 4 | Closing | Closing kills the process; quitting with live ones asks once. |
| 5 | Editable output | Edit as text, `:w` applies through a Lua adapter (`list`/`apply`). |
| 6 | Line identity | Invisible tracked marks. |
| 7 | Confirm | Only when something is deleted. |
| 8 | File manager | Editable, on the adapter API. |
| 9 | Delete | System trash (`trash` crate), fall back to delete with a message. |
| 10 | Built-in adapters | Folders and git branches. |
| 11 | Runbooks | Output in an `output` block under the code block; folding as a general feature. |
| 12 | Trust | No prompt; nothing runs unless you press the key. |
| 13 | Sessions | Blocks run alone; `session` on the fence shares one process. |

## SMS version (as sent)

```text
M4 (1/5): Everything is a buffer. 13 choices, my pick first, reply go or change any number.
0) Ship as 3 PRs: process buffers, then editable output + file manager, then runbooks. Alt: one big PR.
1) Process buffers (REPLs, servers, tail -f) run in a real terminal (PTY) and show as plain editable text; colors stripped. Alt: pipes only (python needs -i, no prompts) / a full terminal emulator so htop works (much bigger).

M4 (2/5):
2) Typing: the end of the buffer is your input line, Enter sends it, Alt-p/Alt-n history, Ctrl-c interrupts. Alt: raw mode where every key goes to the program.
3) Send code: space e sends the selection to that language's REPL (python, node, lua inside Orbit...), starting it if needed. Alt: always ask which buffer.
4) Closing a process buffer kills it; quitting with live ones asks once, like unsaved files. Alt: never ask.

M4 (3/5):
5) Editable output: a Lua adapter lists things as lines; you edit them like text and :w applies the changes (rename, delete, add). Alt: apply each edit live.
6) Orbit tracks which line was which invisibly, so lines show only names. Alt: visible ids on each line.
7) Before :w applies, it confirms only if something gets deleted. Alt: always confirm / never.

M4 (4/5):
8) File manager: a folder opens as a list of names. Rename by editing, delete a line to delete, add a line to create (ending / = folder), Enter opens, - goes up, :w applies. Alt: a read-only list.
9) Deleted files go to the system trash. Alt: delete for good after a confirm.
10) Built-in adapters: folders and git branches; more as examples. Alt: folders only.

M4 (5/5):
11) Runbooks: run a code block in markdown with one key; output goes in an output block right under it, re-run replaces it, file stays plain markdown. Output can be folded (folding becomes a general feature). Alt: no folding yet.
12) No trust prompt: it only runs when you press the key on a block. Alt: ask once per file.
13) Each block runs on its own; a session tag on the fence shares one shell between blocks, like a notebook. Alt: always shared.
```

---

M4 scope (from the roadmap in the design spec): **Dired, editable command
output + adapter API, process buffers, runbooks.**

The design spec already fixes some of this:
- Process buffers hold REPLs, servers and `tail -f`. Selections can be sent
  to them, and closing the buffer kills the process.
- Command output is editable, and edits go back through small Lua adapters
  (the spec's example: `git branch`, rename a line to rename the branch).
  Dired is the built-in example.
- Runbooks run markdown code blocks by fence language; output folds in
  under the block, re-running replaces it, and the file stays plain
  markdown.

What M1 to M3 already give M4:
- The jobs engine (process groups, kill by pid, bounded non-blocking
  output), and the M2 note "PTY with M4 process buffers".
- Tracked marks: M2 output ranges, M3 diagnostics and git hunks. Editable
  output and runbook output reuse them for line identity and "replace on
  re-run".
- Inline output placement and re-run replacement from M2 (`!`).
- The runner table (`orbit.runner`, by file extension), which can map fence
  languages too.
- Lua running inside Orbit, the socket and MCP. Agents get process
  buffers through the same API.

---

## 0. Shape

| Option | Shape |
| --- | --- |
| A. One branch, one PR | Simple, but large, and the parts don't depend on each other much. |
| **B. Three PRs in order** | **M4a** process buffers (PTY, REPLs, send-to-REPL). **M4b** editable output: the adapter API, the file manager, git branches. **M4c** runbooks (and folding). |

**Recommend B**, the shape that worked for M3. M4c reuses M4a's sessions,
so it goes last.

## 1. Process buffers: what runs the program

| Option | Notes |
| --- | --- |
| A. Pipes, as M2 does | No new dependency. But REPLs act as if piped: `python3` needs `-i`, there are no prompts, and many programs buffer their output. |
| **B. A PTY; the buffer shows plain text** | Programs behave as in a terminal: prompts, line editing off, unbuffered output. Orbit strips colour and cursor codes and keeps the text, so the buffer is ordinary, searchable, editable text. Needs a PTY crate (`portable-pty`, which also works on Windows through ConPTY). |
| C. A full terminal emulator in a buffer | `htop`, `vim` and `fzf` would work, using a VT parser (`vt100` or `alacritty_terminal`). Much bigger, and the screen is no longer text you edit. |

**Recommend B.** C can come later as a separate "terminal" buffer type.
B covers REPLs, servers, `tail -f` and agents. Colours could later turn
into highlights.

## 2. Typing into a process buffer

| Option | Notes |
| --- | --- |
| **A. Comint style** | Like Emacs shell mode. Everything after the last output is your input line. In insert mode `Enter` sends it, `Alt-p`/`Alt-n` walk the history, and `Ctrl-c`/`Ctrl-d` go to the program. Normal mode moves, selects and yanks over the whole transcript as usual. |
| B. Raw mode | Every key goes straight to the program, as in a terminal. Needed for full-screen programs, which option 1 leaves out. |

**Recommend A**, with a raw toggle as an extension point if C ever ships.

## 3. Sending code to a REPL

| Option | Notes |
| --- | --- |
| **A. A REPL table per language, plus `<space>e`** | `orbit.repl.py = "python3"`, `node`, `ghci`... and Lua runs inside Orbit. `<space>e` sends each selection (or the line) to the REPL for the buffer's language, starting it in a split if needed. The table is in `runtime/lua/repl.lua`. |
| B. Always ask which process buffer | More general, but a picker on every send. |

**Recommend A**, with `:repl-attach` to point a buffer at any running
process buffer instead.

## 4. Closing and quitting

| Option | Notes |
| --- | --- |
| **A. Closing kills; quitting with live processes asks once** | Matches the spec (closing kills the process group). Quitting with running servers or REPLs gets the same one-time prompt as unsaved buffers. |
| B. Kill without asking | Simpler, but quitting would lose a running server or REPL state without warning. |

**Recommend A.**

## 5. Editable output: the adapter API

| Option | Notes |
| --- | --- |
| **A. Edit as text, `:w` applies** | Like Emacs wdired and Neovim's oil. A Lua adapter `list()`s items as lines. You edit freely: rename by changing a line, delete a line, add a line. On `:w`, Orbit works out what changed (renamed, deleted, added) and calls the adapter's `apply(changes)`. Then the buffer is listed again. Undo works on the text until `:w`. |
| B. Apply each edit live | No save step, but a half-typed name would rename for real. |

**Recommend A.** The adapter API (experimental within 1.x at first):

```lua
orbit.adapter.define("git-branch", {
  list = function(ctx) return { { id = "main", text = "main" }, ... } end,
  apply = function(ctx, changes)  -- {renamed={{id=,text=}}, deleted={id..}, added={text..}}
  end,
})
```

## 6. How Orbit knows which line was which

| Option | Notes |
| --- | --- |
| **A. Invisible tracked marks, one per line** | The text shows only names. M3's marks already follow edits; a renamed line keeps its mark. Lines pasted from elsewhere count as added. |
| B. Visible ids (`/012 name`) | oil.nvim does this. Robust when lines are moved or copied, but noisy. |

**Recommend A.** A line that was yanked and pasted somewhere else counts
as a new one, the same as typing it.

## 7. Confirming before `:w` applies

| Option | Notes |
| --- | --- |
| **A. Confirm only when something is deleted** | Show "rename 2, delete 1, create 1: apply? y/n". Renames and creates apply straight away. |
| B. Always confirm | Safest, but tedious for renames. |
| C. Never confirm | Fastest, and undo can't bring a deleted file back. |

**Recommend A.**

## 8. The file manager (Dired)

| Option | Notes |
| --- | --- |
| **A. Editable, on the adapter API** | Opening a folder (`orbit .`, `:e src/`, `-` from a file) shows its entries, folders ending in `/`. Edit a name to rename or move (`a/b.txt`), delete a line to delete, add a line to create (`/` at the end makes a folder). `Enter` opens and `-` goes up. `:w` applies, through option 7. It is the reference adapter, written in Lua. |
| B. A read-only listing | Simpler, but it misses the point of M4. |

**Recommend A.**

## 9. What delete does

| Option | Notes |
| --- | --- |
| **A. The system trash** | Recoverable. The `trash` crate covers macOS, Windows and freedesktop (Linux), so it's one dependency. |
| B. Delete for good, after the option 7 confirm | No dependency, and no way back. |

**Recommend A.** If the trash fails (a network drive), fall back to B and
say so.

## 10. Built-in adapters

| Option | Notes |
| --- | --- |
| **A. Folders and git branches built in; more as examples** | Branches are the spec's own example: rename, delete (`-d`, or `-D` after a confirm) and create. Examples: `env` (environment variables) and one more. |
| B. Folders only | Smaller, but the API would have only one user. |

**Recommend A.** Two different adapters prove the API is general.

## 11. Runbooks: where the output goes

| Option | Notes |
| --- | --- |
| **A. An `output` block under the code block, foldable** | `<space>r` on a code block runs it by its fence language, through the runner table. The output goes into a fenced block tagged `output` right below, and a re-run replaces it. The file stays plain markdown that renders anywhere. Output is folded once longer than a few lines. Folding becomes a general core feature (zc/zo, Lua API) that M6 plugins can use too. |
| B. The same, but no folding yet | Smaller. Long output is shown in full until folding arrives. |
| C. Output not stored in the file (virtual text) | The file stays untouched, but output is lost on close. |

**Recommend A.** Folding is the only new core primitive M4 needs.

## 12. Trust: running code from a file someone sent you

| Option | Notes |
| --- | --- |
| **A. No prompt** | Nothing runs on open or save. A block runs only when you press the key on it, with the code in front of you. This matches the MCP decision (everything allowed, no prompts). |
| B. Ask once per file | M2's note suggested this. It's protection against running a block you didn't read, but it's a prompt you learn to click through. |

**Recommend A.** M2 noted a trust prompt might be needed. Under A,
"nothing runs unless you press the key" is the guarantee, the same as M2's
`!`.

## 13. Sessions: do blocks share state?

| Option | Notes |
| --- | --- |
| **A. Each block alone; `session` on the fence shares one** | A plain block runs in a fresh process, which is reproducible. A fence like ```` ```sh session ```` (or `session=db`) runs in a named process buffer from M4a, so `cd`, variables and imports carry over between blocks, like a notebook. |
| B. Always shared per language | Notebook-like by default, but the result depends on the order you ran things in. |

**Recommend A.** `:runbook-all` runs every block from the top.

---

## Summary of recommendations

0. Three PRs: process buffers (M4a), editable output + file manager (M4b),
   runbooks (M4c).
1. A PTY, shown as plain editable text (colours stripped).
2. Comint-style input: the last line is yours, `Enter` sends it, `Alt-p`/`Alt-n` history.
3. A REPL table per language; `<space>e` sends selections.
4. Closing kills; quitting with live processes asks once.
5. Edit output as text, `:w` applies through a Lua adapter (list/apply).
6. Invisible marks track line identity.
7. Confirm only when something is deleted.
8. An editable file manager on the adapter API.
9. Deletes go to the system trash.
10. Built-in adapters: folders and git branches.
11. Runbook output in an `output` block below the code; folding as a
    general feature.
12. No trust prompt; nothing runs unless you press the key.
13. Blocks run alone; `session` on the fence shares one process.

New dependencies: `portable-pty` (1), `trash` (9). New core primitive:
folding (11).
