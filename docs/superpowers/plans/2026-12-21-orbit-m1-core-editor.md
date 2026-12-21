# Orbit M1 — Core Editor Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A usable terminal editor with Helix-style editing, multiple cursors, tree-sitter highlighting, themes (including the live `terminal` theme), splits and floats, pickers, which-key, a cursor trail, Lua configuration and a JSON-RPC state socket with `orbit ctl`.

**Architecture:** A Cargo workspace of four crates. `orbit-core` holds pure editor state with no I/O to terminals or Lua. `orbit-lua` embeds LuaJIT and the Lua API. `orbit-tui` handles drawing and input translation. `orbit` is the lib+bin that owns `App` (`Rc<RefCell<Editor>>` + Lua + the dispatcher), the main loop, the socket and the CLI. Every action is a named command. Events queue up in `Editor` and `App` drains them to Lua hooks and socket subscribers.

**Tech Stack:** Rust 2021 (stable 1.95), ropey 1.6, tree-sitter 0.27 + statically linked grammars, crossterm 0.29, ratatui 0.30, mlua 0.12 (`luajit`, `vendored`), nucleo-matcher 0.3, interprocess 2, serde/serde_json, toml, regex, unicode-segmentation, unicode-width, ignore.

**Spec:** `docs/superpowers/specs/2026-12-21-orbit-design.md` (section 4 = M1).

## Global Constraints

- License MIT OR Apache-2.0 in every crate's `Cargo.toml`. Ported Helix themes keep MPL-2.0 headers.
- Platforms: macOS, Linux, Windows. CI runs on all three.
- Config dir: `$XDG_CONFIG_HOME/orbit`, else `~/.config/orbit` (macOS too), `%APPDATA%\orbit` on Windows.
- Orbit never downloads anything at runtime.
- Modes: Normal, Insert, Select, and the `:` prompt. Leader `<space>`. Which-key delay default 400 ms.
- One command = one transaction = one undo step, regardless of cursor count.
- A Lua error never crashes Orbit. A broken `init.lua` falls back to defaults. `--clean` skips user config.
- Saves are atomic (temp file in the same dir → fsync → rename, permissions preserved).
- Local cargo only as `CARGO_BUILD_JOBS=4 nice -n 10 cargo test …`. Full matrix and release builds on GitHub Actions.
- Lean dependencies: nothing beyond the Tech Stack list without a PROGRESS.md note.

**Deviation from the spec, decided for M1:** grammars are **statically linked** crates (rust, lua, python, markdown, toml, json) instead of `runtime/grammars/` dynamic libraries. Dynamic grammar loading and the full Helix theme port are follow-ups. Both are noted in PROGRESS.md.

## Review Focus

1. **Multi-byte text** (emoji, CJK, combining marks): cursor motion and rendering must move by grapheme and never drift. Test in Tasks 4 and 10.
2. **Overlapping selections after an edit** (e.g. `C` repeatedly at end of file, deleting across cursors): selections must merge, never duplicate or panic. Test in Tasks 2 and 4.
3. **Empty buffer / empty last line:** every motion and delete on `""` and `"a\n"` must not panic. Test in Task 4.
4. **Lua error inside a hook or command mid-dispatch:** the editor stays usable and the borrow of `Editor` is released. Test in Task 7.
5. **Saving a file in a read-only dir or with no path:** a clear error message, never data loss. Test in Task 12.


## Changes from the opus plan review (2026-12-21) — these override the tasks below

1. **Undo groups.** `History` gets `begin_group()` / `end_group()` with a nesting depth. Changes made while a group is open are composed with `ChangeSet::compose` and committed as one revision when the outermost group closes. The inverse carries the selection from before the group. Insert mode keeps a group open from entering to `<esc>`. `run_command` opens a group around the outermost command. Test: `ixyz<esc>u` restores the original text **and** selection, and a Lua command that edits twice is one undo step.
2. **Dispatch lives in orbit-lua** as `orbit_lua::dispatch(editor: &Rc<RefCell<Editor>>, lua: &Lua, name, args, count)`. There's no `Weak`/`set_dispatch`. Every API callback uses `try_borrow_mut`, mapped to an `mlua::Error` (never a panic). No mlua `send` feature. Lua functions are stored as `RegistryKey`s, and redefining a command drops the old key.
3. **Handlers:** `Handler::Native(fn(&mut Editor, &Args) -> Result<(), String>) | Script(i64) | Host(String)`. `Host` commands (`lua.eval`, `lua.source`, pickers, `recover`) are dispatched by `App`. `atomic_write` moves into `orbit-core/src/save.rs` so `file.save` stays native.
4. **Counts and next-char:** `Dispatch::Run { name, args, count: Option<usize> }`. Commands read the count from `Editor::take_count()` for native commands, and it's passed as the 2nd parameter for Lua. Next-char commands (`r`, `f`, `t`, `F`, `T`) set `editor.await_char = Some(name)`, and the next key re-dispatches `Run { name, args: [char] }`. `PromptKind::{Command, Regex { command }}` (`s` = `select.regex`).
5. **Selection invariants:** `Selection::ensure_invariants(text, min_width_1: bool)` snaps to grapheme boundaries and widens to 1 grapheme (except at EOF of an empty doc). It runs after every command on **every** view.
6. **Modes are keyed by name:** `Mode::{Normal, Insert, Select, Custom(String)}`, `mode.name()`, with keymaps keyed by the name string.
7. **Task 5 uses `EditSpan`:** `Syntax::update(&mut self, new: &Rope, spans: &[EditSpan])`. Byte and Point come from the new rope, old-end comes from scanning `deleted` (`Point.column` is bytes). Use `parse_with_options` over `chunk_at_byte`, and a rope `TextProvider` for predicates. The **earliest** matching pattern wins for a span. Markdown is cut from M1 (needs the inline grammar).
8. **TUI:** use `ratatui::crossterm` (no separate crossterm dependency). Query the palette **once, before** starting the input thread. No re-query on focus; Windows returns `None`. Width calculations use ratatui's unicode-width.
9. **Lua API shape:** id-backed handles with methods (`orbit.buffer.current():text()`, `:edit(from,to,text)`, `orbit.view.current():selections()`, `:set_selections()`). Decided before Task 7 with an opus consult.
10. **Other:** a panic hook that only restores the terminal goes in Task 11. Picker backends can be registered from Lua (`orbit.picker.register_backend(name, fn(items, query) -> ranked)`). Lua-side tests in `runtime/test/*.lua` run headless (Task 8). Drop the `x86_64-apple-darwin` release target. interprocess: `GenericFilePath` on Unix, `GenericNamespaced` on Windows, writer thread per connection, stale-socket cleanup. nucleo: `Config::DEFAULT.match_paths()` for files. Deviation recorded: the TUI reads `&Editor` directly, not over the socket API.
11. **Task 4 is split:** 4a editor/apply/undo/harness, 4b motions + commands, 4c layout (done).

---

### Task 1: Workspace scaffold + CI

**Files:**
- Create: `Cargo.toml` (workspace, `resolver = "2"`, `[workspace.package]` with `edition = "2021"`, `license = "MIT OR Apache-2.0"`, `[workspace.dependencies]` pinning the Tech Stack)
- Create: `crates/orbit-core/{Cargo.toml,src/lib.rs}`, `crates/orbit-lua/…`, `crates/orbit-tui/…`, `crates/orbit/{Cargo.toml,src/lib.rs,src/main.rs}`
- Create: `.github/workflows/ci.yml`: matrix `ubuntu-latest, macos-latest, windows-latest`, steps `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`. Cache `~/.cargo` + `target` with `Swatinem/rust-cache@v2`.

- [ ] Step 1: Scaffold the crates. Each `lib.rs` has one smoke test `#[test] fn builds() {}`.
- [ ] Step 2: `CARGO_BUILD_JOBS=4 nice -n 10 cargo test --workspace` → PASS.
- [ ] Step 3: Commit `chore: workspace scaffold + CI`, push, confirm the CI run is green with `gh run watch`.

### Task 2: Selection primitives

**Files:** `crates/orbit-core/src/selection.rs`

**Interfaces — Produces:**
- `pub struct Range { pub anchor: usize, pub head: usize }` (char indices). Methods `point(pos) -> Range`, `from() -> usize`, `to() -> usize`, `cursor(text: RopeSlice) -> usize` (the char the block cursor sits on: `head` if `head < anchor`, else `prev_grapheme(head)` when the range is non-empty), `map(&ChangeSet) -> Range`.
- `pub struct Selection { ranges: SmallVec-free Vec<Range>, primary: usize }`. Constructors `single(anchor, head)`, `new(ranges, primary)`. Methods `ranges()`, `primary() -> Range`, `primary_index()`, `transform(|Range| Range) -> Selection`, `push(Range)`, `normalize()`, `iter()`. Invariant: never empty, sorted by `from()`, overlapping/adjacent-overlapping ranges merged (the primary follows its merged range).

- [ ] Step 1: Tests `merge_overlapping`, `primary_follows_merge`, `never_empty` (constructing with `vec![]` panics with a debug assert; `new` with empty input returns `single(0,0)`), `sorted_after_push`.
```rust
let s = Selection::new(vec![Range::new(5,8), Range::new(0,3), Range::new(2,6)], 0);
assert_eq!(s.ranges(), &[Range::new(0,8)]); assert_eq!(s.primary_index(), 0);
```
- [ ] Step 2: Run → FAIL. Step 3: Implement. Step 4: Run → PASS. Step 5: Commit `feat(core): selection primitives`.

### Task 3: ChangeSet, Transaction, undo history

**Files:** `crates/orbit-core/src/transaction.rs`, `crates/orbit-core/src/history.rs`

**Interfaces — Produces:**
- `pub enum Assoc { Before, After }`
- `pub struct ChangeSet` built from sorted, non-overlapping `(from: usize, to: usize, insert: Option<Tendril=String>)` triples via `ChangeSet::from_changes(doc_len: usize, changes: impl IntoIterator<Item=(usize,usize,Option<String>)>) -> ChangeSet`. Internally a Helix-style op list `Retain(n) | Delete(n) | Insert(String)`.
- `ChangeSet::apply(&self, rope: &mut Rope)`, `map_pos(pos, Assoc) -> usize`, `invert(&self, original: &Rope) -> ChangeSet`, `compose(self, other) -> ChangeSet`, `is_empty()`.
- `ChangeSet::edits(&self, original: &Rope) -> Vec<Edit>` where `pub struct Edit { start_char, old_end_char, new_end_char }`. Task 5 uses it to build tree-sitter `InputEdit`s.
- `pub struct Transaction { pub changes: ChangeSet, pub selection: Option<Selection> }` with `Transaction::change(doc: &Rope, changes) -> Self` and `.with_selection(sel)`.
- `pub struct History` (linear): `commit(revision: Transaction /*the applied one*/, inverse: Transaction)`, `undo() -> Option<Transaction>`, `redo() -> Option<Transaction>`. Undo returns the inverse to apply. A new commit after undo truncates redo.

- [ ] Step 1: Tests `apply_insert_delete`, `map_pos_assoc` (insert at the cursor: `Before` stays, `After` moves), `invert_roundtrip` (apply then apply invert == original for 3 random-ish multi-change cases), `compose_equals_sequential`, `history_undo_redo_truncate`.
- [ ] Step 2: Run → FAIL. Step 3: Implement. Step 4: Run → PASS. Step 5: Commit `feat(core): changesets, transactions, linear history`.
- [ ] Step 6: **Consult opus** (Agent, model `opus`, "think hard"): review `selection.rs` + `transaction.rs` + `history.rs` for correctness of mapping/invert/compose and the merge invariant. Apply fixes, commit.

### Task 4: Editor state, motions and the native command set

**Files:** `crates/orbit-core/src/{buffer.rs,view.rs,editor.rs,graphemes.rs,movement.rs,commands.rs,keymap.rs,layout.rs,event.rs}`

**Interfaces — Produces:**
- `pub type BufferId = u32; pub type ViewId = u32;`
- `Buffer { id, text: Rope, path: Option<PathBuf>, language: Option<LanguageId>, history: History, modified: bool, syntax: Option<Syntax> /*Task 5*/ }`
- `View { id, buffer: BufferId, selection: Selection, scroll: (usize /*line*/, usize /*col*/) }`
- `pub enum Mode { Normal, Insert, Select }` and `Editor.prompt: Option<Prompt { kind: PromptKind::Command, input: String }>`.
- `Editor { buffers, views, layout: Layout, focus: ViewId, mode, registers: HashMap<char, Vec<String>>, commands: CommandRegistry, keymaps: Keymaps, pending_keys: Vec<Key>, count: Option<usize>, events: Vec<EditorEvent>, messages: Vec<Message>, options: Options, theme: Theme /*Task 6*/, should_quit: bool }`
- `Editor::new() -> Editor` (one scratch buffer + view). `open(path) -> io::Result<ViewId>`. `apply(view: ViewId, txn: Transaction)` applies to the buffer, maps the selections of **every** view on that buffer, sets the view's selection if given, records history and pushes `EditorEvent::BufferChanged { buffer }`. `undo(view)`, `redo(view)`.
- `pub enum EditorEvent { BufferChanged{buffer}, ModeChanged{mode}, BufferOpened{buffer}, BufferSaved{buffer} }` (serializable, `#[serde(tag="event")]`).
- `CommandRegistry`: `define(name: &str, desc: &str, handler: Handler)`, `get(name) -> Option<&CommandEntry>`, `list() -> Vec<(String,String)>`. `pub enum Handler { Native(fn(&mut Editor, &Args) -> Result<(), String>), Script(i64 /*opaque id owned by orbit-lua*/) }`. `pub type Args = Vec<String>`.
- `Key { code: KeyCode, mods: Mods }` with `Key::parse_seq("<space>f") -> Vec<Key>`, notation `C-x`, `A-x`, `S-x`, `<esc> <ret> <tab> <bs> <del> <space> <left> <right> <up> <down> <home> <end> <pgup> <pgdn>`.
- `Keymaps`: per-mode trie. `set(mode, keys: &[Key], target: KeyTarget)` where `KeyTarget = Command(String)`; `lookup(mode, pending: &[Key]) -> Lookup { Matched(String) | Prefix(Vec<(Key, String /*desc or sub-prefix label*/)>) | None }`; `describe_prefix(mode, prefix: &str, label: &str)` for which-key group names.
- `Editor::handle_key(key) -> Dispatch` where `pub enum Dispatch { Run(String, Args), Pending, Inserted, Ignored }`. It resolves counts (digits in Normal/Select), the trie and insert-mode text. **It does not run commands.** The caller (App) runs them so Script handlers work.
- `Editor::run_native(name, args) -> Result<(), String>` runs only `Handler::Native`. It is used by App and tests.
- `graphemes.rs`: `next_grapheme(slice, char_idx)`, `prev_grapheme`, `grapheme_width(&str) -> usize`.
- `layout.rs`: `Layout { root: Node, floats: Vec<Float> }`, `Node = Leaf(ViewId) | Split { dir: Dir::{Horizontal,Vertical}, children: Vec<Node> }`, `Float { rect: FloatRect { x_pct, y_pct, w_pct, h_pct }, layout: Box<Layout> }` (floats nest through their own `Layout`). `split(focus, dir) -> ViewId`, `close(view)`, `open_float(rect, view)`, `close_float()`, `compute(area: Rect) -> Vec<(ViewId, Rect)>` (tiled first, then floats in stack order). `Rect { x, y, w, h: u16 }` is defined in core (no ratatui dependency).

**Native commands (Helix semantics, names exactly as below):** `move.left/right/up/down`, `move.word.next_start (w)/prev_start (b)/next_end (e)`, `move.WORD.*` (W/B/E), `move.line.start (gh)/end (gl)/first_nonblank (gs)`, `goto.file.start (gg)/end (ge)`, `goto.line` (count + G), `select.line (x)`, `select.all (%)`, `select.regex (s)` (uses the prompt), `split.selection.lines (A-s)`, `select.collapse (;)`, `select.flip (A-;)`, `select.keep_primary (,)`, `cursor.copy_below (C)`, `cursor.copy_above (A-C)`, `edit.delete (d)`, `edit.change (c)`, `edit.yank (y)`, `edit.paste_after (p)`, `edit.paste_before (P)`, `edit.replace (r)` (next char), `edit.open_below (o)`, `edit.open_above (O)`, `edit.indent (>)`, `edit.unindent (<)`, `edit.join (J)`, `edit.undo (u)`, `edit.redo (U)`, `mode.insert (i)`, `mode.append (a)`, `mode.insert_line_start (I)`, `mode.append_line_end (A)`, `mode.normal (<esc>)`, `mode.select (v)`, `prompt.command (:)`, `file.save`, `file.quit`, `file.write_quit`, `file.open` (arg path), `buffer.next/prev/close`, `window.split_h/split_v/close/focus_next/only`, `float.open_scratch/close`, `insert.newline/backspace/delete/tab`. In Select mode, motions extend (the anchor stays). In Normal mode, word motions select the motion span (Helix).
`:`-commands map to commands: `w`→`file.save`, `q`→`file.quit`, `wq`, `e <path>`→`file.open`, `theme <name>`, `lua <code>` (Task 7), `source <file>` (Task 7), `vs`/`sp`. Unknown → message "unknown command: x".

**Testing harness** (`crates/orbit-core/src/testing.rs`, `#[cfg(any(test, feature="testing"))]`): Helix-style markers. `#[` and `]#` delimit a range whose head is at the `|` side: `#[|foo]#` means head=0, anchor=3; `#[foo|]#` means anchor=0, head=3. A primary marker is `#[`, secondaries `#(`…`)#`. `parse(&str) -> (String, Selection)`, `render(&str, &Selection) -> String`, `fn keys(input: &str, keys: &str, expected: &str)`: builds an Editor with the **Rust default keymap used only by tests** (`keymap::test_defaults()` mirroring the Lua defaults of Task 8; Task 8 adds a test that asserts the Lua keymap binds the same keys to the same names), feeds `Key::parse_seq(keys)` through `handle_key` + `run_native`, and asserts `render` == expected.

- [ ] Step 1: Tests in `crates/orbit-core/tests/keys.rs`:
```rust
keys("#[f|]#oo bar", "wd", "foo#[ |]#bar");           // Helix: w selects "oo ", d deletes → adjust exactly to Helix behaviour while implementing
keys("#[a|]#\nb\nc", "xd", "#[b|]#\nc");
keys("#[a|]#b\ncd\nef", "CC", "#[a|]#b\n#(c|)#d\n#(e|)#f");
keys("#[a|]#", "ix<esc>", "#[x|]#a");
keys("", "dxd", "#[|]#");                              // Review Focus 3: empty buffer never panics
keys("#[👍|]#é", "l", "👍#[é|]#");                       // Review Focus 1: graphemes
keys("#[a|]#b\ncd", "CCCCd", …);                       // Review Focus 2: no panic, selections merged
keys("#[h|]#ello", "ix<esc>u", "#[h|]#ello");           // one command = one undo step
```
The expected strings for Helix-specific motions are verified against Helix behaviour while implementing. **Behaviour is copied, not code.**
- [ ] Step 2: Run → FAIL. Step 3: Implement modules in the order graphemes → buffer/view → editor.apply/undo → movement → keymap → commands → layout. Step 4: Run → PASS (plus layout unit tests `split_then_compute`, `nested_float_compute`). Step 5: Commit per module group (3–4 commits). Push.

### Task 5: Tree-sitter syntax + highlighting spans

**Files:** `crates/orbit-core/src/syntax.rs`, `crates/orbit-core/queries/<lang>/highlights.scm` (taken from each grammar crate's `HIGHLIGHTS_QUERY` constant where provided; otherwise vendored from the grammar repo with its license note)

**Interfaces — Produces:**
- `pub enum LanguageId { Rust, Lua, Python, Markdown, Toml, Json }`, `LanguageId::from_path(&Path) -> Option<Self>` (by extension, plus shebang `python`/`lua` from the first line via `from_shebang(&str)`).
- `Syntax::new(lang, &Rope) -> Option<Syntax>`, `Syntax::update(&mut self, old: &Rope, new: &Rope, edits: &[Edit])` (convert char→byte/Point and call `tree.edit` then re-parse with the old tree, reading the rope through `parse_with` chunks), `Syntax::highlights(&self, rope: &Rope, byte_range: Range<usize>) -> Vec<(Range<usize> /*bytes*/, &'static str /*capture name, e.g. "keyword.function"*/)>` (QueryCursor `set_byte_range` + `captures`; later captures override earlier ones for the same span).
- `Editor::apply` calls `syntax.update` after applying changes.

- [ ] Step 1: Tests `detects_language_by_extension_and_shebang`, `rust_keyword_highlighted` (`"fn main() {}"` has a span over `fn` whose capture starts with `keyword`), `incremental_update_matches_fresh_parse` (after inserting text, `tree.root_node().to_sexp()` equals a fresh parse).
- [ ] Steps 2–5: FAIL → implement → PASS → commit `feat(core): tree-sitter syntax + highlight spans`.

### Task 6: Themes

**Files:** `crates/orbit-core/src/theme.rs`, `runtime/themes/*.toml`

**Interfaces — Produces:**
- `Theme { name, styles: HashMap<String, Style>, palette: HashMap<String, Color>, background: Background }`, `Style { fg: Option<Color>, bg: Option<Color>, modifiers: Modifiers /*bold italic underline reversed dim*/ }`, `pub enum Color { Reset, Indexed(u8), Rgb(u8,u8,u8) }`, `pub enum Background { Terminal, Color(Color) }`.
- `Theme::from_toml(name, &str) -> Result<Theme, String>` in Helix format (`"keyword" = "red"`, `"ui.text" = { fg = "...", bg = "...", modifiers = ["bold"] }`, `[palette]`, named ANSI colours `red` → `Indexed(1)` … `light-gray`, `#rrggbb`). Optional top-level `background = "terminal" | "<color>"`. Default: `Color(ui.background.bg)` if set, else `Terminal`.
- `Theme::get(&self, scope: &str) -> Style` with dotted fallback: `keyword.function.builtin` → `keyword.function` → `keyword` → default.
- `Theme::terminal(palette: Option<TermPalette>) -> Theme`, where `TermPalette { colors: [Rgb;16], fg: Rgb, bg: Rgb }`. It maps scopes to ANSI indices (keyword→magenta 5, function→blue 4, string→green 2, type→yellow 3, comment→bright black 8 + italic, constant/number→cyan 6, ui.selection→bg Indexed(8)…) and **always** uses `Background::Terminal` unless overridden by option `theme.background`. Indexed colours render as the terminal's own palette, so the theme follows the terminal live without re-querying. The queried palette is used only to compute legible selection/cursorline shades.
- Ship `runtime/themes/`: 3–4 themes ported from Helix with MPL header comments preserved (e.g. `onedark`, `gruvbox`, `catppuccin_mocha`, `solarized_light`). The bulk port is a follow-up. `Theme::load(name, dirs: &[PathBuf])` looks in user config `themes/` first, then `runtime/themes/`. `terminal` is built in.
- Default theme option: `terminal` (Sam picks the shipped default later; noted in PROGRESS).

- [ ] Step 1: Tests `parses_helix_theme_with_palette`, `dotted_fallback`, `background_default_terminal_when_unset`, `terminal_theme_uses_indexed_colors`.
- [ ] Steps 2–5: FAIL → implement → PASS → commit `feat(core): themes (helix format) + terminal theme`.

### Task 7: Lua runtime and API

**Files:** `crates/orbit-lua/src/{lib.rs,api.rs}`, `crates/orbit/src/app.rs`

**Interfaces — Produces:**
- `orbit::App { editor: Rc<RefCell<Editor>>, lua: orbit_lua::Runtime }`. `App::new(opts: AppOptions { clean: bool, config_dir: Option<PathBuf>, runtime_dir: PathBuf }) -> App`. `App::run_command(&mut self, name, args) -> Result<(), String>`: look up the handler **while borrowing, clone it, drop the borrow**, then `Native` → `borrow_mut` and call; `Script(id)` → `lua.call(id, args)`. **No `RefCell` borrow is ever held across a call into Lua.** `App::handle_key(key)` = `editor.handle_key` then `run_command`. `App::drain_events()` → for each event, `lua.emit(event)` and return the events for socket subscribers.
- `orbit_lua::Runtime::new(editor: Rc<RefCell<Editor>>) -> mlua::Result<Runtime>` installs the global `orbit` table:
  - `orbit.command.define(name, fn, opts?)` → stores `fn` in a Lua table `__orbit_cmds[id]`, then `editor.commands.define(name, opts.desc or "", Handler::Script(id))`.
  - `orbit.command.run(name, ...)` → calls back into `App::run_command` through a `Weak` dispatcher closure installed at init (`Runtime::set_dispatch(Box<dyn Fn(&str, Args) -> Result<(),String>>)`).
  - `orbit.keymap.set(mode, keys, cmd_name | fn)` (a function auto-defines an anonymous command `lua.anon.<n>`), `orbit.keymap.group(mode, prefix, label)`.
  - `orbit.on(event_name, fn)` (`"buffer-changed"`, `"mode-changed"`, `"buffer-opened"`, `"buffer-saved"`).
  - `orbit.buffer.current()` → table snapshot `{ id, path, language, modified, text = function() … end, line_count }` plus `orbit.buffer.edit(id, from, to, text)` (as a transaction).
  - `orbit.view.current()` → `{ id, buffer, selections = { {anchor=, head=}, … }, primary }`, and `orbit.view.set_selections(id, list, primary)`.
  - `orbit.option.set(name, value)` / `orbit.option.get(name)`. `Options` is a typed struct in core: `theme: String`, `which_key: bool`, `which_key_delay_ms: u64 (400)`, `line_numbers: Absolute|Relative`, `soft_wrap: bool (false)`, `buffer_tabs: bool (false)`, `picker_backend: Nucleo|Fzf`, `cursor_trail: bool`, `cursor_trail_len: u8`, `cursor_trail_ms: u64`, `mouse: bool (true)`, `tab_width: u8 (4)`.
  - `orbit.message(text)`, `orbit.mode()`, `orbit.api_version = 1`.
- Every Lua call is wrapped. On error: `editor.messages.push(Message::error(e))`, the statusline shows the first line, and the full text is appended to the `*messages*` buffer.
- Load order in `App::new`: `runtime_dir/lua/init.lua` (requires `keymap`, `statusline`, `whichkey`), then unless `clean`: `config_dir/init.lua` with `package.path` prepended by `config_dir/lua/?.lua;config_dir/lua/?/init.lua`. A config error is reported and startup continues.
- `:lua <code>` and `:source <file>` are Rust commands in `orbit` that evaluate through `Runtime::exec(code, chunk_name)`.
- `config_dir()` resolution follows the Global Constraints. `runtime_dir()` is `$ORBIT_RUNTIME`, else `<exe dir>/runtime`, else `CARGO_MANIFEST_DIR/../../runtime` in debug builds.

- [ ] Step 0: **Consult opus** (think hard) on this API surface + the borrow/dispatch design before writing it. Record changes in this plan.
- [ ] Step 1: Tests in `crates/orbit/tests/lua.rs`: `define_and_run_lua_command` (defines a command that inserts "hi", runs it, text == "hi"), `lua_command_calls_native_command` (re-entrancy: `orbit.command.run("move.right")` inside a Lua command works), `hook_receives_buffer_changed`, `lua_error_is_contained` (a command that `error("boom")` → `run_command` returns Err, messages contain "boom", a following `editor.borrow_mut()` succeeds; Review Focus 4), `broken_init_falls_back` (a config dir whose init.lua has a syntax error → App::new succeeds, defaults keymap present, an error message recorded), `clean_skips_config`.
- [ ] Steps 2–5: FAIL → implement → PASS → commit `feat(lua): runtime, orbit API, contained errors`.

### Task 8: Built-in Lua runtime (keymap, statusline, which-key)

**Files:** `runtime/lua/init.lua`, `runtime/lua/keymap.lua`, `runtime/lua/statusline.lua`, `runtime/lua/whichkey.lua`

**Interfaces — Produces:**
- `keymap.lua` binds every native command in Task 4 to its Helix key, plus `<space>` groups: `f` → `picker.files`, `b` → `picker.buffers`, `w` group (`v` split_v, `s` split_h, `w` focus_next, `q` close, `o` only), `t` → `picker.themes`, `F` → `float.open_scratch`, `:` command prompt. Groups are labelled through `orbit.keymap.group`.
- `statusline.lua` defines `orbit.statusline.segments = { left = {fn,...}, right = {fn,...} }`. Each fn returns `string | {text=, style=}`. Defaults: mode (`NOR`/`INS`/`SEL`), file name + `[+]`, git branch (read `.git/HEAD` up from the buffer path, no process spawn), right: `line:col`. App calls `Runtime::statusline(view_id) -> (Vec<Span>, Vec<Span>)` each frame. Errors are contained and the segment is shown as `!`.
- `whichkey.lua` only sets the defaults (`which_key = true`, delay 400). Rendering is Rust (Task 10).

- [ ] Step 1: Test `lua_keymap_matches_test_defaults` in `crates/orbit/tests/lua.rs`: for every `(mode, keys, name)` in `keymap::test_defaults()`, the Lua-loaded keymap `lookup` returns `Matched(name)`. Test `statusline_default_segments` (contains `NOR` and `1:1` for a fresh buffer).
- [ ] Steps 2–5: FAIL → implement → PASS → commit `feat(runtime): default keymap, statusline, which-key in Lua`.

### Task 9: State API (JSON-RPC socket) + `orbit ctl`

**Files:** `crates/orbit/src/rpc.rs`, `crates/orbit/src/ctl.rs`

**Interfaces — Produces:**
- Endpoint: `interprocess` local socket. Name `orbit-<pid>.sock` in `$XDG_RUNTIME_DIR/orbit/` (else `$TMPDIR/orbit-$USER/`, dir mode 0700, socket 0600) on Unix, named pipe `\\.\pipe\orbit-<pid>` on Windows. Also write `latest` (a text file holding the endpoint name) in that dir.
- Framing: newline-delimited JSON-RPC 2.0 (one JSON object per line). `pub fn handle(app: &mut App, req: Request) -> Response`, where `Request { id: Value, method: String, params: Value }`.
- Methods:
  - `state.get` → `{ mode, focus, cwd, buffers: [{id, path, language, modified, line_count}], views: [{id, buffer, selections:[{anchor,head}], primary}] }`
  - `command.list` → `[{name, desc}]`
  - `command.run {name, args?}` → `null` or error `{code:-32000, message}`
  - `buffer.read {id}` → `{ text }`
  - `buffer.edit {id, from, to, text}` → `null` (one transaction)
  - `events.subscribe` → the connection then also receives notifications `{"jsonrpc":"2.0","method":"event","params":<EditorEvent>}`
- Threading: an accept thread per connection reads lines and sends `AppEvent::Rpc(Request, mpsc::Sender<Response>, conn_id)` into the main loop channel (Task 11). The main loop handles requests on the single owner thread. Subscribers are kept as `HashMap<conn_id, Sender<String>>`.
- `ORBIT_SOCKET` is set in Orbit's own environment at startup (inherited by child processes).
- `orbit ctl <state|commands|run NAME [ARGS..]|read ID|sel get|raw METHOD JSON> [--socket NAME]`: connects via `--socket`, else `$ORBIT_SOCKET`, else `latest`. Prints the pretty JSON result and exits 0, or prints the error message to stderr and exits 1.

- [ ] Step 1: Tests in `crates/orbit/tests/rpc.rs` calling `rpc::handle` directly: `state_get_shape`, `command_run_moves_cursor`, `unknown_method_error_code_-32601`, `buffer_edit_is_one_undo_step`. Plus one socket round-trip test (`#[cfg(unix)]`): start a server on a temp name, `ctl::call(name, "command.list")` returns a list containing `file.save`.
- [ ] Steps 2–5: FAIL → implement → PASS → commit `feat: JSON-RPC state socket + orbit ctl`.

### Task 10: TUI rendering

**Files:** `crates/orbit-tui/src/{lib.rs,render.rs,input.rs,palette.rs,trail.rs}`

**Interfaces — Consumes:** `Editor`, `Theme`, `Layout::compute`, `Syntax::highlights`, statusline spans (passed in).
**Produces:**
- `pub struct Frame<'a> { editor: &'a Editor, statusline: (Vec<Span>, Vec<Span>), which_key: Option<Vec<(String,String)>>, picker: Option<&'a PickerView>, trail: &'a Trail }` and `pub fn draw(buf: &mut ratatui::buffer::Buffer, area: Rect, frame: &Frame)`.
- Layout of the screen: the editor area is everything above; the which-key panel is a full-width panel above the statusline when shown (height = ceil(items / columns) + 1); the statusline is the last line. When the prompt is active, it replaces the statusline (`:` + input).
- Each view: a gutter (line numbers, absolute or relative per option, width = digits + 1, plus 1 reserved sign column), text with tab expansion and grapheme widths, syntax styles from `theme.get(capture)`, selection bg `ui.selection`, primary cursor `ui.cursor.primary` (block via reversed when the theme lacks it), secondary cursors `ui.cursor`, scroll kept so the primary cursor is visible (`Editor::ensure_cursor_visible(view, height, width)` in core). Soft wrap when the option is on. Floats draw over tiled views with a border.
- Background: when `theme.background == Terminal`, never set a bg on text cells (`Color::Reset`). Otherwise fill with the colour.
- `palette.rs`: `query_palette(timeout: Duration) -> Option<TermPalette>`. It writes OSC 4 for 0..16 plus OSC 10/11 queries followed by a DA1 (`ESC[c`) sentinel to the tty, reads raw responses until DA1 or timeout (150 ms), and parses `rgb:RRRR/GGGG/BBBB`. Re-query on `FocusGained`. Uses only crossterm raw mode + std I/O.
- `trail.rs`: `Trail { start: (u16,u16), end: (u16,u16), started: Instant, duration: Duration, len: u8 }`, `Trail::on_cursor_move(from, to, now)`, `cells(now) -> Vec<((u16,u16), u8 /*intensity 0-3*/)>` (interpolated points along the jump, faded by age, drawn with `░▒▓█` in the `ui.cursor` colour), `active(now) -> bool`. Only jumps of more than 1 cell start a trail.
- `input.rs`: `fn to_key(crossterm::event::KeyEvent) -> Option<orbit_core::Key>`, `fn to_mouse(MouseEvent, &[(ViewId, Rect)]) -> Option<MouseAction { Click{view,line,col} | Drag{..} | Scroll{view, delta} }>`.

- [ ] Step 1: Snapshot tests with `ratatui::backend::TestBackend` (assert on `buffer.content` rendered to strings, no snapshot crate): `renders_text_gutter_statusline`, `renders_two_splits`, `renders_float_over_split`, `which_key_panel_full_width_above_statusline`, `terminal_background_never_painted` (every cell bg == Reset with the terminal theme), `wide_chars_do_not_shift_columns` (Review Focus 1: `"👍x"` puts `x` at col gutter+2), `parse_osc_response` (unit test on a captured byte string), `trail_fades_and_ends`.
- [ ] Steps 2–5: FAIL → implement → PASS → commit `feat(tui): rendering, palette query, cursor trail`.

### Task 11: Main loop, pickers, mouse, which-key timing

**Files:** `crates/orbit/src/{main.rs,run.rs,picker.rs}`

**Interfaces — Produces:**
- `pub enum AppEvent { Input(crossterm::event::Event), Rpc(Request, Sender<Response>, u64), Tick }`. One `mpsc` channel. An input thread does `crossterm::event::read()` → send. Ticks come from `recv_timeout`: 16 ms while a trail is active or which-key is pending, otherwise blocking.
- Loop: recv → handle → `app.drain_events()` → push to subscribers → redraw if dirty. Which-key shows when `pending_keys` is non-empty for at least `which_key_delay_ms` and `which_key` is on.
- `picker.rs`: `Picker { items: Vec<String>, query: String, matches: Vec<u32>, selected: usize, kind: PickerKind::{Files, Buffers, Themes} }` rendered as a float (60%×60% centred). `Picker::refilter(&mut self, backend)`: `Nucleo` uses `nucleo_matcher::Matcher` + `pattern::Pattern::parse` with smart case; `Fzf` spawns `fzf --filter <query>`, writes items to stdin, reads ranked lines. If `fzf` is missing, it falls back to Nucleo with a message. File items come from `ignore::WalkBuilder` (respects .gitignore, hidden files skipped) from the cwd, capped at 50k. The themes picker previews live on selection change and restores the original on `<esc>`. Commands: `picker.files`, `picker.buffers`, `picker.themes`. While open, keys go to the picker (`<esc>`, `<ret>`, `C-n/C-p`, `<up>/<down>`, `<bs>`, text).
- Mouse: click places a single cursor (and focuses the view), drag extends the primary range, scroll moves the view by 3 lines.
- Terminal setup and teardown: raw mode, alternate screen, mouse capture (if the option is on), focus change reporting, bracketed paste (paste inserts at all cursors as one transaction).

- [ ] Step 1: Tests `picker_nucleo_ranks_exact_first`, `picker_fzf_missing_falls_back` (PATH without fzf), `paste_inserts_at_all_cursors_one_undo`, `click_sets_cursor` (via `to_mouse` + an App method `App::mouse(action)`).
- [ ] Steps 2–5: FAIL → implement → PASS → commit `feat: main loop, pickers (nucleo/fzf), mouse`.
- [ ] Step 6: Manual smoke run in a Rex pane I own: `cargo run -- README.md`, then type `wd`, `u`, `<space>f`, `:theme`, split, quit. Note the results in PROGRESS.md.

### Task 12: CLI, atomic save, crash recovery

**Files:** `crates/orbit/src/{cli.rs,save.rs,recovery.rs}`

**Interfaces — Produces:**
- `cli::parse(args) -> Cli` by hand, no clap: `orbit [--clean] [--version] [--help] [FILES..]`, `orbit ctl …` (Task 9).
- `save::atomic_write(path: &Path, text: &Rope) -> io::Result<()>`: write the temp file `.<name>.orbit-tmp-<pid>` in the same dir, `sync_all`, copy permissions from the original if it exists, then `rename`. On Windows, rename-over is handled by `std::fs::rename` (replaces the existing file).
- `file.save` on a buffer without a path → error message "no file name: use :w <path>" (`:w <path>` sets the path). A write error → message with the OS error, buffer stays modified (Review Focus 5).
- `recovery.rs`: `install_panic_hook(editor: Weak<RefCell<Editor>>)`: restore the terminal (leave alternate screen, disable raw mode), then for each modified buffer write `<state_dir>/orbit/recovery/<timestamp>-<sanitized name>` plus a sidecar `.path` file. `state_dir` = `$XDG_STATE_HOME` or `~/.local/state`, `%LOCALAPPDATA%` on Windows. The hook uses `try_borrow` so a panic while borrowed still restores the terminal. On startup, if recovery files exist, show the message "recovered N unsaved buffers: :recover to open, :recover-clear to discard" and register commands `recover` / `recover-clear`.

- [ ] Step 1: Tests `atomic_write_replaces_and_keeps_permissions` (unix), `save_without_path_errors_and_keeps_modified`, `save_readonly_dir_errors_keeps_buffer` (unix), `recovery_writes_modified_buffers` (call the write routine directly), `cli_parses_flags_and_files`.
- [ ] Steps 2–5: FAIL → implement → PASS → commit `feat: CLI, atomic saves, crash recovery`.

### Task 13: Release workflow, docs, M1 checkpoint

**Files:** `.github/workflows/release.yml`, `README.md`, `docs/lua-api.md`, `PROGRESS.md`

- [ ] Step 1: `release.yml` on tag `v*`: builds `--release` for `x86_64-unknown-linux-gnu`, `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-pc-windows-msvc`. Each archive = binary + `runtime/` + licenses. Uploads to a GitHub release (draft). **Do not push a tag tonight.** Sam releases.
- [ ] Step 2: README: install from source, keys overview, config location, `orbit ctl` examples. `docs/lua-api.md`: every `orbit.*` function from Task 7 with one example each.
- [ ] Step 3: **Consult opus** (think hard) for a whole-branch code review. Fix the important findings, commit.
- [ ] Step 4: Confirm CI is green on all three OSes. Update PROGRESS.md (done / follow-ups: dynamic grammars, full Helix theme port, undo tree, clipboard). Commit, push.

---

## Follow-ups explicitly out of M1

Dynamic grammar loading from `runtime/grammars/`, the bulk Helix theme port, undo tree, system clipboard, buffer tab line rendering (the option exists; rendering is a follow-up if time runs short), Homebrew/AUR/winget packaging.
