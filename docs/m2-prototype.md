# M2 prototype (branch `m2-prototype`, not for main)

A working sketch of the shell merge built from the **recommendations** in
[superpowers/specs/M2-proposal.md](superpowers/specs/M2-proposal.md), so Sam
can try them before deciding. Nothing here is decided. If the decisions go
another way, the branch is thrown away; `main` never depended on it.

## Try it

```sh
git checkout m2-prototype && cargo build --release
./target/release/orbit scratch.sh
```

Type `ls -la` on a line, then `!`.

| Keys | What |
| --- | --- |
| `!` | run the line (or each selection) as a shell command; output streams in below; `!` again replaces it; one undo step |
| `<A-!>` | prompt for a command, insert its output at every cursor |
| `\|` | prompt for a command, pipe each selection through it, replace (a failure changes nothing) |
| `<space>!` | run the line, output into a new buffer in a split |
| `<space>r`, `:run` | run the file (shebang, then `orbit.runner[ext]`), or each selection; unsaved text runs from a temp file beside the file; `.lua` runs inside Orbit; output in `*run*` |
| `<C-c>` | cancel this buffer's jobs |
| `:jobs`, `:cd [dir]`, `:pipe cmd` | list jobs; the buffer's working folder; pipe without the key |

A line that is just `cd somewhere` run with `!` changes the buffer's
folder instead of starting a shell. Each buffer remembers its own folder.

## How it maps to the proposal

| # | Recommendation | Prototype |
| --- | --- | --- |
| 1 | `!` runs the selection/line; `<A-!>` prompts | yes |
| 2 | inline output, replaced on re-run, tracked range, no markers in the text | yes (marks in core) |
| 3 | `\|` = Helix pipe-and-replace, safe on failure | yes, all selections in one undo step |
| 4 | stream line by line, one undo step per run, `<C-c>` cancels | yes; cancel is per buffer, not per output |
| 5 | pipes, no PTY; `TERM=dumb`, `NO_COLOR=1` | yes |
| 6 | one-shot shells, per-buffer cwd | yes (`:cd`, `cd X` lines) |
| 7 | one process per selection, capped, partial failures reported | yes, capped at CPU count |
| 8 | runner: unsaved text via temp file, table in Lua | yes, `runtime/lua/runner.lua` |

## Known gaps (fine for a prototype, needed before merging)

- Undo of a **re-run** is two steps (the new output, then the old output
  coming back): the deletion happens before streaming starts.
- A streamed run is one undo step only if nothing else edited that buffer
  while it streamed; otherwise each chunk is its own step.
- `!` on several selections gives one undo step per selection, not one
  for all.
- No `job.finished` Lua event and no cwd in the statusline yet (both
  need small Lua API additions).
- The runner's temp file is written from Lua; a crash mid-run can leave a
  `.orbit-run-*` file beside the source.
- Windows: `cmd /C` works for simple commands; untested beyond CI.
