# M2 spec: the shell merge

Status: **decided** (see the decision log). Sections 1 to 9 below are the
original proposal, kept for the reasoning; where the log differs, the log
wins. Built on branch `m2-prototype`; user docs in
[docs/user-guide.md](../../user-guide.md), section 10.

## Decision log

Sam decided all eight on **2026-12-21** (by SMS, relayed by the orchestrator).

| # | Decision | Final |
| --- | --- | --- |
| 1 | What `!` does | **Swapped from the recommendation.** `!` prompts for a command and inserts its output (Helix-style). Running the line or selection as a command is `<A-!>`. |
| 2 | Where output goes | Configurable: `orbit.option.set("shell_output", ...)` with `inline` (default; below the command, replaced on re-run), `buffer`, `buffer-background` or `replace`. `<space>!` always uses a new buffer. |
| 3 | `\|` pipe | As recommended: Helix pipe-and-replace; a failing command changes nothing. Only stdout replaces the selection; stderr is shown as a message. |
| 4 | Streaming | As recommended (stream line by line, one undo step per run, `<C-c>` cancels), plus `shell_stream = false` to collect the output and insert it once at the end. |
| 5 | Pipes or a PTY | Pipes now (`TERM=dumb`, `NO_COLOR=1`, `CLICOLOR=0`); PTY with M4 process buffers. |
| 6 | Shell and per-buffer sessions | One-shot `$SHELL -c` (`cmd /C` on Windows); each buffer keeps its own working folder (`:cd`, or a line `cd X` run with `<A-!>`). |
| 7 | Parallel jobs | One process per selection, capped at the CPU count (the rest queue), partial failures reported and left unchanged. |
| 8 | Runner | `<space>r` / `:run`: shebang, then `orbit.runner[ext]`; unsaved text runs from a temp file beside the file (system temp folder if that is read-only); `.lua` runs inside Orbit. |

Added while building (no decision needed): a `job.finished` event for Lua
hooks and socket subscribers; each job's process group is killed on
`<C-c>`, on re-run and on quit; output over 8 MiB per job is cut off.

Known limits: a run over several selections at once is one undo step only
if their output doesn't interleave; Windows runs the same code but its
shell tests are Unix-only.

M2 scope (from the roadmap): `!` (inline / new buffer / replace), `|` pipe,
parallel jobs (one per cursor), the runner with runtime detection, running a
selection of Lua. Process buffers, editable output and runbooks stay in M4.

What M1 already gives M2: every action is a named command, Host commands run
in the app with the terminal loop's wake channel, `ORBIT_SOCKET` is set for
children (so a script run from Orbit can call `orbit ctl` back), undo groups
make "one command = one undo step" easy, and the reparse budget keeps big
streamed outputs from stalling typing.

---

## 1. What `!` does with the selection

Sam's words: "`!` in buffer pipes the line to stdio (shell), streams back in".

| Option | Behaviour |
| --- | --- |
| **A. Line/selection is the command** | The selected text *is* the shell command. Output streams in below it. Like Emacs `shell-command-on-region` crossed with a notebook. |
| B. Prompt for a command (Helix) | `!` opens a prompt; the command's output is inserted at each cursor. The selection is not used. |
| C. Both, by key | `!` = run the selection as a command (A); `<A-!>` = prompt (B). |

**Recommend C.** A is the "we live in orbit" idea: type `ls -la` on a line,
`x!`, output appears under it, and it's all just text. B is still needed for
"insert the output of a command I haven't typed in the buffer". A cursor
with no selection (1 char) means "the current line".

## 2. Where output goes

| Option | Behaviour |
| --- | --- |
| **A. Inline below the command, as plain text** | Output lines are inserted right after the command line. Re-running replaces the previous output. |
| B. Always a new buffer | Like Emacs `*Shell Command Output*`. |
| C. Inline, with a configurable default | `orbit.option.set("shell_output", "inline" | "buffer" | "buffer-background" | "replace")`, and keys for each. |

**Recommend C with `inline` as the default.** "Re-running replaces the
previous output" needs to know where the old output ends: mark it with an
invisible extmark-style range in core (a new primitive: a range that moves
through edits like selections already do). No marker characters written
into the file, so the buffer stays plain text, same as the runbook promise.
Keys: `!` inline, `<space>!` to a new buffer, `|` replace (see 3).

## 3. `|` pipe

| Option | Behaviour |
| --- | --- |
| **A. Helix semantics** | Prompt for a command; each selection is sent to its stdin; the selection is replaced by stdout. Non-zero exit → nothing changes, stderr shown. |
| B. Pipe and insert after | Keep the selection, insert output after it. |

**Recommend A**, plus `<A-|>` for "pipe, keep selection, show output in a
message" (Helix's `<A-|>`). Familiar and safe: a failing command never
destroys text.

## 4. Streaming

| Option | Behaviour |
| --- | --- |
| **A. Stream line by line into the buffer** | A reader thread per process sends chunks over the wake channel; each chunk is one transaction appended at the output range. |
| B. Collect, insert at the end | Simpler; no partial state. |

**Recommend A**, with output chunks grouped into **one undo step per run**
(the run's undo group stays open until the process exits or is cancelled).
Typing elsewhere while a job streams must keep working: jobs edit through
the same `apply_to` path that already maps every view's selections.
Cancel: `<C-c>` in normal mode while the cursor is in a running job's output
(or `:jobs` → pick → kill). Exit status goes in the statusline and as an
event `job.finished` for Lua.

## 5. Pipes or a PTY

| Option | Trade-off |
| --- | --- |
| **A. Pipes (stdin/stdout/stderr)** | No new dependency, works on Windows, output is clean text. Programs that want a TTY (`top`, `fzf`, colours by default) degrade: they act as if piped. |
| B. PTY | Real terminal behaviour, but needs a pty crate (portable-pty) and ANSI parsing; an M4 "process buffer" concern. |

**Recommend A for M2.** Set `TERM=dumb`, `NO_COLOR=1`, `CLICOLOR=0` for
children. Interactive programs belong to M4 process buffers, which can bring
the PTY.

## 6. Which shell, and per-buffer sessions (open decision in the spec)

| Option | Behaviour |
| --- | --- |
| A. One-shot, `$SHELL -c` per run | Each run is a fresh process. `cd` in one run doesn't affect the next. |
| B. One persistent shell per buffer | `cd`/`export` persist per buffer; needs a long-lived shell, output delimiting (sentinel echo), and a PTY to be robust. |
| **C. One-shot, but Orbit tracks cwd/env per buffer** | Each buffer has `cwd` (default: the file's folder) and an env overlay. `:cd`, `:setenv` change them; runs use them. A run whose command is just `cd X` updates the buffer's cwd instead of spawning. |

**Recommend C.** It gets the useful part of B (each buffer "lives" in a
directory) with A's simplicity and no PTY. Shell: `$SHELL -c` on Unix
(fallback `/bin/sh`), `cmd /C` on Windows unless `orbit.option.set("shell",
{...})`. Per-buffer `cwd` also shows in the statusline.

## 7. Parallel jobs (one per cursor)

**Recommend:** with N selections, `!` / `|` start N processes, each fed its
own selection, each result placed at its own range (inline or replace). A
concurrency cap (`jobs_max`, default = CPU count) queues the rest. All N
form one undo step. If some fail, the successful ones are applied and the
failures are listed in `*messages*` (for `|`, failed ranges stay unchanged).

## 8. The runner (`<space>r` / `:run`)

Already decided in the spec: shebang first, then a table keyed by file type;
whole file without a selection, each selection in parallel with one.

Open details, with recommendations:
- **Unsaved buffers:** run the buffer's *current text* via a temp file next
  to the original (same folder, so relative imports work), not the file on
  disk. Recommend this over "save first".
- **Table location:** `orbit.runner.set("py", "python3 {file}")` in Lua; the
  shipped defaults live in `runtime/lua/runner.lua` so they're readable and
  overridable like the keymap.
- **Output:** a `*run*` buffer per source buffer, reused on each run (the
  inline default from 2 is for `!`, not for running a whole file).
- **`.lua`:** runs inside Orbit through `orbit_lua` with the same 2 s
  runaway limit; the selection/whole file is the chunk.

## 9. Security

Running text as a command is the point, but two guards are cheap:
- Never run anything on open, on save, or from a socket/MCP call unless a
  command was explicitly invoked (`command.run "shell.run"` over the socket
  is allowed because the caller already has the user's socket).
- Runbooks (M4) will need a "trust this file" prompt before first run;
  M2 doesn't run anything automatically, so it needs none.

---

## Summary of the original recommendations (superseded by the log)

1. `!` runs the selection/line as a command; `<A-!>` prompts. *(Sam swapped these.)*
2. Output inline under the command by default, replaced on re-run (tracked
   range, no markers in the text); option for new buffer / background / replace.
3. `|` = Helix pipe-and-replace, safe on failure.
4. Stream line by line; one undo step per run; `<C-c>` cancels.
5. Pipes now, PTY with M4 process buffers.
6. One-shot shells with per-buffer cwd/env tracked by Orbit.
7. One process per selection, capped, one undo step, partial failure reported.
8. Runner runs current (unsaved) text via a temp file beside the original;
   table in `runtime/lua/runner.lua`.

New core primitive M2 needs either way: **tracked ranges** (marks that move
through edits like selections), which M4's editable output and runbooks
reuse.
