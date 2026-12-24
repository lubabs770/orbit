# Orbit progress

## Morning briefing for Sam

**What M1 is.** A working modal editor: Helix keys and selection model,
multiple cursors, tree-sitter colours (Rust, Lua, Python, TOML, JSON,
Markdown incl. code blocks), 38 themes including `terminal` and the default `pick-a-theme` (uses your
terminal's own colours), splits and nested floats, fuzzy file/buffer/theme
pickers, which-key panel, cursor trail, mouse, system clipboard, an undo
tree (`:earlier 10m`), Lua config and plugins, and a JSON-RPC socket with
`orbit ctl` so scripts and agents can drive it. Crashes save unsaved work
(`:recover`). Two opus reviews (bugs, security) and one cleanup review are
applied; CI is green on Linux, macOS and Windows.

**Try it (about 3 minutes to build):**

```sh
git clone https://github.com/lubabs770/orbit && cd orbit
cargo build --release
./target/release/orbit README.md      # then: <space> and wait, <space>t, :q
```

Guide: docs/user-guide.md. Example plugins: examples/.

**Waiting on you:**

1. ~~Default theme~~ **resolved:** your call was a light, deliberately ugly
   default so everyone picks their own. It's `pick-a-theme` (pale yellow,
   hot pink, lime on purple), with a statusline hint `<space>t: pick a theme`
   that disappears once another theme is chosen.
2. ~~M2 decisions~~ **resolved 2026-12-21:** your SMS answers are in the
   decision log at the top of docs/superpowers/specs/M2-proposal.md.
   `!` prompts (Helix-style); `<A-!>` runs the line as a command; output
   placement (`shell_output`) and live streaming (`shell_stream`) are
   options; the rest as recommended. **M2 is built and waiting for you to
   merge** the pull request from `m2-prototype` into main (I won't merge it).
3. ~~M3 decisions~~ **resolved 2026-12-21** (in person): decision log at
   the top of docs/superpowers/specs/M3-proposal.md. All as recommended,
   except: diagnostics display modes are all configurable, and MCP allows
   everything (shell included) by default. One PR each, none merged by me:
   - **M3a: PR #2** (language servers, diagnostics, completion, format on
     save, `orbit --health`), stacked on #1: merge #1 first, then retarget
     #2 to main. 11 tests against a fake server, smoke-tested on real
     clangd, opus review applied (9 fixes).
   - **M3b: PR #3** (auto-pairs, surround on `m`, git markers/blame),
     stacked on #2. Tests on a real temp repo; opus review applied.
   - **M3c: PR #4** (`orbit mcp`, everything allowed by default,
     `--no-shell` optional and documented as not a sandbox), stacked on
     #3. Opus review applied.
   - All four PRs were merged into main by the orchestrator, on Sam's
     word (CI was down; I verified main locally: 204 tests pass, clippy
     clean, macOS only).
4. ~~M4~~ **merged 2026-12-22** by Sam's word (#5, #6, #7 in order; a local trial merge passed 272 tests, clippy and fmt first, and main's tree matches it). Everything is a buffer:
   Decided 2026-12-22 by your SMS ("GO, all as recommended"); decision
   log in docs/superpowers/specs/M4-proposal.md. Merge in order, each
   one retargeted to main after the one before:
   - **#5 M4a, process buffers + REPLs:** https://github.com/lubabs770/orbit/pull/5.
     `:term python3`, `<space>e` sends the line or selection to the file's REPL.
   - **#6 M4b, editable listings:** https://github.com/lubabs770/orbit/pull/6.
     `-` or `orbit .` gives a folder as text (rename, delete to the trash,
     create; `:w` applies), plus `:branches`.
   - **#7 M4c, runbooks + folding:** https://github.com/lubabs770/orbit/pull/7. `<space>r`
     in a markdown block puts the output in a block below, folded when
     long. `session` blocks share a shell.

   An opus review per part, every finding fixed. CI is down (billing), so
   this was verified locally on macOS only: full `cargo test --workspace`
   plus clippy. Linux and Windows were not run.
5. **Release.** Tag `v0.1.0` when happy; the workflow makes a *draft*
   release with Linux, macOS and Windows archives. Packaging steps
   (Homebrew tap, AUR, winget) are drafted in packaging/README.md; the tap
   repo needs creating on your personal account.

**M2: the shell merge (PR #1: https://github.com/lubabs770/orbit/pull/1).** Type `ls -la` on a line, press
`<A-!>`: the output streams in below, `<A-!>` again replaces it, one `u`
undoes it. `!` inserts a command's output, `|` pipes selections, `<space>r`
runs the file or selection (Lua runs inside Orbit), `<C-c>` stops jobs.
Try it before merging: `git checkout m2-prototype && cargo build --release`.
Docs: docs/user-guide.md section 10 on that branch. Two opus reviews,
every finding applied; tests and CI pass on Linux, macOS and Windows.

Nothing was tagged, released or published. main has no M2 code until you merge the PR.

---

Plan: docs/superpowers/plans/2026-12-21-orbit-m1-core-editor.md (M1, 13 tasks)

## Done
- Design spec approved; repo initialised (personal, noreply identity verified on GitHub)
- Task 1: workspace scaffold + CI (green on macOS/Linux/Windows)
- Task 2: selection primitives
- Task 3: changesets, transactions, undo history with undo groups
- Opus plan review applied (plan has a "Changes from the opus plan review" section)
- Task 4: editor state, Helix motions + ~80 commands, keymap trie, splits + nested floats, keystroke test harness (47 tests)
- Task 5: tree-sitter (rust, lua, python, toml, json), incremental reparse, highlight spans
- Task 6: themes — Helix format, 4 ported Helix themes (onedark, gruvbox, catppuccin_mocha, solarized_light) + live `terminal` theme
- Opus core review: 8 bugs found + fixed with regression tests (nested-group history, `2f` count, exponential `NC`, insert-mode prefix keys, multi-cursor `J`, huge counts hanging, neighbour-absorbing multi-cursor insert, `C` from a newline cursor), plus CRLF `o` and cursor-after-`A`/`o`
- Task 7: Lua runtime (LuaJIT): commands, keymaps, hooks, defer, buffer/view handles, options, modes; API reviewed by opus, docs/lua-api.md updated (byte offsets, ctx tables, dotted event names)
- Task 8: built-in Lua in runtime/lua (Helix keymap matching the Rust defaults, statusline with mode/file/branch/line:col, which-key defaults)
- Task 9: JSON-RPC state socket (state.get, command.list/run, buffer.read/edit, selection.set, events.subscribe) + `orbit ctl`; offsets in bytes like Lua
- Task 10: TUI renderer (gutter, syntax colours, selections/cursors, splits, bordered floats, which-key panel, picker, statusline/prompt, soft wrap, wide chars), terminal palette query (OSC 4/10/11 + DA1), cursor trail, key/mouse translation
- Task 11: App + terminal main loop (input thread, socket wakeups, which-key timing, trail ticks), pickers (files/buffers/themes; nucleo or host fzf with fallback; live theme preview), mouse (click/drag/scroll), bracketed paste, host commands (:lua, :source, :theme, :messages)
- Task 12: CLI (`orbit [--clean] [FILES]`, `orbit ctl`), panic hook restores the terminal + saves unsaved buffers, `:recover` / `:recover-clear`
- Smoke run (2026-12-21, own Rex tab, `orbit --clean demo.rs`): renders file + gutter + statusline; `wd` deletes `fn `; `u` restores; `<space>` which-key after delay; `<space>t` theme picker filters + previews gruvbox; `:vs` split with separator; `:q` refuses unsaved; `:q!` exits and restores the terminal; socket file cleaned up
- `[+]` clears when undo returns to the saved revision; `:w <path>` turns on syntax for scratch buffers
- Task 13: release workflow (draft release on `v*` tags; no tag pushed), README
- Final opus whole-branch review: 9 findings, all fixed — crash save now works when a command panics mid-borrow (catch_unwind), runaway Lua stopped after 2 s (instruction hook; JIT off so it fires), paste goes to the prompt/picker, palette query waits for DA1 (no stray keys over SSH), saves write through symlinks with a 0600 temp file, terminal restored on every startup error path, horizontal scroll by display columns, tiny-terminal panics, file picker walk time-capped
- Perf on a 50k-line Rust file (debug build): open 55 ms, frame ~2 ms, edits 3-9 ms; a syntax error at the top used to cost 1.4 s per key, now capped at 50 ms (reparse budget, old tree kept) + tree-sitter/LuaJIT optimised in dev builds
- Dogfooding: seeded random editing on Orbit's own sources (7,200 steps over Rust/Lua/TOML/Markdown: selections valid, undo-all restores the file exactly, redo-all returns) and through the full app (600 steps incl. prompts, pickers, splits, floats, rendered at 3x3..200x60). No new bugs beyond the review's.
- System clipboard: `<space>y` copy, `<space>p`/`<space>P` paste; pbcopy/wl-copy/xclip/xsel/clip.exe, OSC 52 fallback for SSH; no new crates; verified live on macOS
- Themes: 36 shipped (32 more ported from Helix: tokyonight, nord, dracula, catppuccin x4, rose_pine x3, kanagawa, everforest, ayu x3, github, monokai, solarized, modus, …) + `inherits` support
- Markdown: block-level highlighting (headings, lists, fences, quotes, tables) with Helix capture names. Inline markup (emphasis, bold, code spans, links) via the inline grammar, parsed per visible paragraph at highlight time.
- M2 proposal written for Sam: docs/superpowers/specs/M2-proposal.md (8 decisions, options + recommendation each).
- M2 decided by Sam 2026-12-21 (decision log in the spec) and built on m2-prototype: jobs engine (process groups, CPU-count cap), `<A-!>` / `!` / `|` / `<space>!` / `<C-c>` / `:cd` / `:jobs`, shell_output + shell_stream options, runner (`<space>r`), job.finished event, marks + undo squash in core. Two opus reviews applied. PR into main open, Sam merges.
- Undo tree (Helix-style): undo-then-edit keeps the old branch; `:earlier`/`:later` with a count or a time (`10m`, `2h`); redo follows the branch last walked; dogfood test round-trips root ↔ newest
- Security review (opus) of socket / ctl / recovery: 9 findings, all fixed — control characters in files or names no longer reach the terminal (escape-sequence injection), socket + recovery folders must be real 0700 dirs owned by us (no symlink tricks in /tmp), `ctl` trusts `latest` only from such a folder, ORBIT_SOCKET set only once the server listens, unguessable endpoint names, owner-only Windows pipe ACL, recovery files 0600 + sidecar naming bug fixed, socket line cap 16 MiB + slow clients dropped instead of queued forever, temp-file chmod on the handle, palette overflow. No `unsafe` besides one getuid call.
- docs/user-guide.md (modes, multi-cursor, undo tree, windows, themes, config, plugins, ctl, recovery, troubleshooting) + 3 example plugins in examples/ (surround, trim-whitespace, word-count), each tested (crates/orbit-lua/tests/examples.rs)
- Fenced code blocks in Markdown highlighted in their own language
- trim-on-save test; CI: cargo-deny (advisories/licenses/bans/sources) + MSRV job; rust-version corrected 1.85 → 1.90 (tree-sitter needs it)
- Over-engineering review (opus): safe cuts applied (-111/+69 lines): one byte→char check and one view-for-buffer lookup shared by Lua + socket, one tab-aware grapheme width, dead Serialize derives, unused methods/deps, a no-op hook. Kept: the Rust test copy of the keymap (core tests run without Lua) and the Span/Segment split (cross-crate move, low value).
- packaging/: packaging guide + Homebrew formula template (unpublished)

## Doing
- 2026-12-22: landing site https://orbit-editor.pages.dev (Cloudflare Pages project orbit-editor, account lubabs770; `site/`, deploy: `python3 site/build.py && npx wrangler pages deploy site/dist --project-name orbit-editor --branch main`). `/guide`, `/lua`, `/docs` redirect to the docs site; `/install.sh`, `/install.ps1` install the latest release.
- 2026-12-22: repo made public (Sam). Docs site (mdBook from docs/, `.github/workflows/docs.yml`) at https://lubabs770.github.io/orbit/. v0.4.0 (M1–M4) published from main (46c0d53) with Linux and Windows builds from CI; GitHub had no macOS arm64 runner, so the macOS build was made locally from the tag (rustc 1.95, minos 11.0, same archive layout) and uploaded. CI is green on all three OSes again (first real run since billing: fixed a clippy lint on Rust 1.100, Windows `\\?\` paths in the folder adapter, two tests that assumed bash). M5 (AI) merged 2026-12-22 (Sam): #8 m5a, #9 m5b, #10 m5c. Still owed: one manual run against the real Anthropic API; v0.5.0 not tagged.
- M5 (AI): decided 2026-12-22 (decision log in docs/superpowers/specs/M5-proposal.md; all as recommended except 6: a real selection sends only itself). M5a (providers, keys, `<space>i`, `<space>I`, `*ai-log*`, prompt history): PR #8. M5b (virtual text, ghost text): PR #9, base m5a. M5c (ACP agent buffers, `<space>c`): branch m5c, stacked on m5b. All reviewed by opus and fixed; none merged.

- 2026-12-23: real terminal (branch real-terminal): `:term` runs programs in a full emulator (`alacritty_terminal`; crates/orbit/src/terminal.rs), replacing M4 decision 1 for `:term` only (Sam). `:proc`, `<space>e` and runbooks keep the editable process buffers. Sam may want an editable terminal later: `Buffer::colors` already keeps colours on plain text.

- 2026-12-23: keys overlay (`show_keys`, `:show-keys`; crates/orbit/src/keylog.rs) and dividers between stacked windows (branch keys-and-dividers, on top of real-terminal). Later that day (Sam): the divider between stacked windows is an empty statusline (`ui.statusline`); side-by-side windows keep the line (`ui.window`).

## Next (follow-ups, none blocking)
- Terminal: join lines the terminal wrapped when yanking; cursor shapes; focus reports
- M4 gaps: a pty line over ~1 KB to a program in canonical mode is cut short; runbook sessions and process buffers are Unix-only (Windows uses pipes, no pty); `env` adapter needs a setenv API; a runbook run is two undo steps; folds don't come back on undo
- SIGTERM/SIGHUP should save unsaved buffers like a panic does (needs a signal handler)
- File picker: stream the walk from a thread instead of a 400 ms cap
- Remaining ~150 Helix themes; dynamic grammars; buffer tab line rendering
- Packaging (Homebrew/AUR/winget) after Sam tags a release

## Decisions taken for Sam (open items, sensible defaults)
- M4 pty: libc openpty instead of portable-pty (portable-pty adds 9 crates); Windows gets pipes.
- M4 trash: never deletes for good (macOS uses NSFileManager, so no Finder prompt); if the trash refuses, nothing is deleted. Decision 9 said to fall back to deleting; the review showed that fallback fired on any error, so it was dropped.
- M4 process buffers keep no undo history (output is not your edit).
- Default theme: `pick-a-theme`, deliberately ugly (Sam, 2026-12-21).
- M1 grammars statically linked (rust, lua, python, markdown, toml, json); dynamic runtime/grammars is a follow-up.
- 36 Helix themes shipped; the remaining ~150 are a follow-up.
- Lua picker backends cut from M1 (opus: per-keystroke sync Lua, undefined shape); nucleo + fzf only.
- Socket protection on Unix: private 0700 folder (macOS can't set socket file modes).
- LuaJIT's JIT compiler is off so runaway-loop protection works (interpreter is fast enough for config).
- Lua offsets are bytes, not chars (matches Lua strings).
- Markdown: inline grammar and fenced code (rust/lua/python/toml/json by info string) parsed per visible block at highlight time, no cache.

## Blockers
- (none) — note: Fable unavailable, consults use opus.
