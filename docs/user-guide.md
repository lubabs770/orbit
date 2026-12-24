# Orbit user guide

Orbit is a modal terminal editor. If you know Helix, you already know most
of it; if you know Vim, the main difference is the order: **select first,
then act**. This guide covers everything in Milestone 1. The Lua API has its
own reference: [lua-api.md](lua-api.md).

## 1. First run

```sh
orbit notes.md src/main.rs     # open files
orbit                          # an empty scratch buffer
orbit --clean file.txt         # skip your config (for when it's broken)
```

The bottom line is the statusline: mode (`NOR`, `INS`, `SEL`), file name
(`[+]` when unsaved), git branch, and `line:column`. Messages appear there
too; `:messages` shows the full history.

Quit with `:q` (refuses if anything is unsaved), `:q!` to discard, `:wq` to
save and quit.

**On another machine.** `orbit ssh HOST [PATH]` opens Orbit on HOST through
your own `ssh` (your keys, agent and `~/.ssh/config` apply). Orbit runs
there, so the shell, git, language servers and `:term` are the host's. If
HOST has no Orbit it asks, then installs it to `~/.local`. If HOST has no
Orbit config, yours is copied there (up to 256 KB); one that exists is
never touched. A different version on HOST is noted, then opened anyway.

## 2. Modes and the selection model

| Mode | Enter with | What keys do |
| --- | --- | --- |
| Normal | `<esc>` | move, select, act on the selection |
| Insert | `i a I A o O` | type text |
| Select | `v` | movements *extend* the selection instead of replacing it |
| Prompt | `:` `/` `s` | type a command, search or regex |

There is always a selection. A plain cursor is a one-character selection.
Movements select what they move over: `w` selects the next word, `x` the
line. Then an action applies to it: `d` deletes, `c` deletes and enters
insert mode, `y` yanks, `r<char>` replaces every character.

So "delete a word" is `wd`, "change a line" is `xc`, "delete three lines"
is `xxxd` or `3xd`.

Counts go before a key: `3w`, `5j`, `2f,`.

## 3. Multiple cursors

Every action works on every selection at once.

| Keys | What |
| --- | --- |
| `C` / `<A-C>` | add a cursor on the line below / above |
| `s` + regex + `<ret>` | select every match inside the selection |
| `<A-s>` | split the selection into one per line |
| `%` | select the whole file (then `s` to pick matches) |
| `,` | keep only the primary selection |
| `;` | collapse each selection to its cursor |

Example: rename `foo` to `bar` in a block: select the block (`x` a few
times), `sfoo<ret>`, `c`, type `bar`, `<esc>`.

## 4. Moving around

| Keys | What |
| --- | --- |
| `h j k l` | left, down, up, right |
| `w b e`, `W B E` | word start / back / end (capitals: whitespace-separated words) |
| `f t F T` + char | to / till a character on the line, forward or back |
| `gg`, `ge`, `G` + count | start of file, end of file, go to line |
| `gh gl gs` | line start, line end, first non-blank |
| `/` text `<ret>`, `n N` | search, next, previous |
| `:12` | go to line 12 |

The mouse works too: click to place the cursor, drag to select, scroll.

## 5. Editing

| Keys | What |
| --- | --- |
| `i a` | insert before / after the selection |
| `I A` | insert at line start / end |
| `o O` | open a line below / above |
| `d c y` | delete, change, yank |
| `p P` | paste after / before |
| `<gt> <lt>` (`>` `<`) | indent, unindent |
| `J` | join lines |
| `~` | toggle case |
| `u U` | undo, redo |
| `<space>y`, `<space>p`, `<space>P` | system clipboard copy, paste after, before |

The system clipboard uses `pbcopy`/`pbpaste` on macOS, `wl-copy`, `xclip`
or `xsel` on Linux, and `clip.exe` on Windows; with none of those it uses
the terminal's OSC 52 clipboard.

Over SSH (`SSH_CONNECTION` or `SSH_TTY` set) copying goes through OSC 52
first, so it reaches the clipboard of the machine you sit at, not the
server's. Your own clipboard can't be read back that way: paste it with
your terminal (Cmd-V, Ctrl-Shift-V); `<space>p` pastes what Orbit last
copied. Inside tmux, OSC 52 needs `set -g set-clipboard on`. The cursor
trail starts off over SSH (`orbit.option.set("cursor_trail", true)` brings it back).

### Pairs and surround

Typing `(` inserts `()` with the cursor between; typing `)` in front of a
`)` steps over it; backspace between an empty pair deletes both. Quotes
pair only before a space, the end of the line or a closer, and never right
after a letter (`don't` stays as typed). It works at every cursor.
`orbit.option.set("auto_pairs", false)` turns it off;
`orbit.pairs("py", "()[]{}\"\"''")` sets the pairs for one file extension
(`""` for all others). Rust and Lisp files don't pair `'`.

| Keys | What |
| --- | --- |
| `ms(` | surround every selection with `()` |
| `md(` | delete the nearest `()` around each selection |
| `mr([` | replace the nearest `()` with `[]` |
| `mi(` `ma(` | select inside / around the nearest `()` |
| `mm` | jump to the matching bracket |

Any of `( ) [ ] { } < > " ' `` ` `` names a pair. Surround is Lua:
`runtime/lua/surround.lua`.

### The undo tree

Every command is one undo step. Undoing and then editing does not lose the
undone work: it is kept as a branch.

```
:earlier         one step back in time (any branch)
:earlier 10      ten steps back
:earlier 5m      the text as it was five minutes ago (s, m, h, d)
:later 2h        forward again
```

`u`/`U` walk the current branch; `:earlier`/`:later` walk time.

## 6. Files, buffers, windows

| Keys / command | What |
| --- | --- |
| `<space>f` | file picker (fuzzy; respects `.gitignore`) |
| `<space>b` | buffer picker |
| `:e path` | open a file (a picture or other non-text file shows what it is, and a line that opens it in your viewer with `<A-!>`) |
| `:w`, `:w path` | save, save as |
| `:bn :bp :bc` | next, previous, close buffer |
| `:vs`, `:sp` | split vertically, horizontally |
| `<space>w` or `<C-w>` then `v s w q o` | split, split, next window, close, only |
| `<space>F`, `<space>q` | open a floating scratch window, close it |

Floats can nest: open a float from inside a float.

Saves are atomic (a temporary file, then rename), keep the file's
permissions, and write through symlinks.

Pickers: type to filter, `<up>/<down>` or `<C-n>/<C-p>` to move, `<ret>` to
open, `<esc>` to cancel. To use your own `fzf` for matching, set
`orbit.option.set("picker_backend", "fzf")` (`ORBIT_FZF` picks the binary).

## 7. Commands and the which-key panel

Every key runs a named command, and `:` accepts any command name, so
`:move.down` works like `j`. `orbit ctl commands` lists them all.
As you type, the panel lists the commands that match, or the files and
folders after `:e`, `:w`, `:cd` and `:source`. `Tab` and `Shift-Tab` (or
the arrow keys) move through the list and put the highlighted entry in;
a single match goes straight in, and a folder then lists what's inside.
`panel_max_height` (12 rows by default) caps how tall the panel gets.

`Shift-Tab` goes the other way wherever `Tab` moves through a list (the
`:` list, pickers, the completion menu); in insert mode it unindents.

Press `<space>` and wait: a panel lists what can follow. The delay is
`which_key_delay_ms` (400 by default); `which_key = false` turns it off.

## 8. Themes

`<space>t` opens the theme preview: moving through the list changes the
look for this session only, and `<esc>` restores the previous theme. `:theme gruvbox` switches directly.

The default theme, `alfalfa`, is a deliberately garish light theme,
and the statusline nags until you change it: the point is that you choose.
Put `orbit.option.set("theme", "<name>")` in `init.lua` to keep your pick.

Orbit ships 36 themes ported from Helix, plus `terminal`, which uses your
terminal's own 16 colours and background, so Orbit matches whatever your
terminal is set to. Your own themes go in `~/.config/orbit/themes/` in
Helix's format; `inherits = "onedark"` extends an existing one.

Syntax highlighting is built in (tree-sitter) for Rust, C, C++, Go, Python,
Lua, JavaScript, TypeScript and TSX, Bash, HTML, CSS, JSON, TOML, YAML and
Markdown, including code blocks inside Markdown.

## 9. Configuration

**Recording a demo?** `:show-keys` (or `orbit.option.set("show_keys",
true)`) shows the keys you press in a small label at the bottom right for a
second. What you type into a terminal or process buffer is left out, since
it may be a password; `enter`, `ctrl-c` and the like still show. Text typed
anywhere else, the `:` prompt included, does show.

Config is Lua, in `~/.config/orbit/init.lua` (`$XDG_CONFIG_HOME/orbit`,
`%APPDATA%\orbit` on Windows).

```lua
orbit.option.set("theme", "catppuccin_mocha")
orbit.option.set("line_numbers", "relative")
orbit.option.set("soft_wrap", true)
orbit.option.set("tab_width", 4)
orbit.option.set("cursor_trail", false)

orbit.keymap.set("normal", "<space>h", function()
  orbit.message("hello")
end, { desc = "say hello" })
```

Options: `theme`, `theme_background`, `which_key`, `which_key_delay_ms`,
`line_numbers` (`absolute`/`relative`/`off`), `soft_wrap`, `buffer_tabs`,
`picker_backend` (`nucleo`/`fzf`), `cursor_trail`, `cursor_trail_len`,
`cursor_trail_ms`, `mouse`, `tab_width`, `scrolloff`, `shell_output`,
`shell_stream` (see section 10), `diagnostics`, `format_on_save`,
`completion_auto` (section 11), `auto_pairs` (section 5), `git_blame_inline`
(section 12).

Try things live: `:lua orbit.option.set("soft_wrap", true)`, or
`:source ~/.config/orbit/init.lua` after editing your config.

A broken config never stops Orbit from starting: the error goes to
`*messages*` and the defaults stay.

### Plugins

There is no plugin manager. A plugin is a Lua file in
`~/.config/orbit/lua/` that you `require` from `init.lua`. Orbit's own
keymap, statusline and which-key are Lua in `runtime/lua/`: read them, copy
them, override them.

Two examples ship in [`examples/`](https://github.com/lubabs770/orbit/tree/main/examples), each tested in CI (the
built-in surround, `runtime/lua/surround.lua`, is a third worth reading):

- `trim-whitespace.lua`: `:trim` strips trailing whitespace in one undo
  step; optional trim on save.
- `word-count.lua`: a word count in the statusline and `:words`.

```lua
-- init.lua
require("trim-whitespace").on_save = true
require("word-count")
```

A runaway plugin (an infinite loop) is stopped after 2 seconds with an
error instead of freezing the editor.

## 10. The shell

The shell and the buffer are one thing. Type a command on a line, press
`<A-!>`, and its output streams in below it. Edit the command and press
`<A-!>` again: the old output is replaced, and one `u` undoes the whole run.

| Keys | What |
| --- | --- |
| `<A-!>` | run the line (or each selection) as a shell command |
| `!` | prompt for a command; insert its output at every cursor |
| `\|` | prompt for a command; pipe each selection through it and replace it with the output (a failing command changes nothing) |
| `<space>!` | run the line; output into a new buffer in a split |
| `<space>r`, `:run` | run the file, or each selection, with the right program |
| `<C-c>` | stop this buffer's jobs |
| `:jobs`, `:cd [dir]`, `:pipe cmd` | list jobs; show or set the buffer's folder; pipe without the key |

Every buffer has its own working folder: its file's folder, until you
change it with `:cd`, or by running a line that is just `cd somewhere`.
If [zoxide](https://github.com/ajeetdsouza/zoxide) is installed, a name
that isn't a folder is looked up there (`:cd orbit` goes to your most-used
match, as `z orbit` would), and so is a bare name after `:e` that doesn't
exist (`:e ./notes` still makes a new file). Folders you visit in Orbit
are added to zoxide. `zoxide = false` turns this off.

Output and `:term` open below the buffer you're in;
`orbit.option.set("output_split", "right")` puts them beside it.

With several selections, each one gets its own process, all running at
once (at most one per CPU core; the rest wait their turn).

Programs run through `$SHELL -c` with plain pipes, so they see `TERM=dumb`
and `NO_COLOR=1` and print no colours. Interactive programs (a REPL, a
server you talk to) go in a terminal or a process buffer (below).

**Where output goes** is an option:

```lua
orbit.option.set("shell_output", "inline")  -- below the command (default)
-- "buffer": a new buffer in a split, focused
-- "buffer-background": the same, but you stay where you are
-- "replace": the command text is replaced by its output
orbit.option.set("shell_stream", false)     -- insert once at the end instead of live
```

**The runner** (`<space>r`) picks the program from the file's `#!` line,
then from its extension: `orbit.runner.py = "python3"`, and so on; add your
own in `init.lua`. It runs the text as it is in the buffer, saved or not,
through a temporary file next to yours (so relative imports work) that is
deleted afterwards. A `.lua` file, or a Lua selection, runs inside Orbit
itself, with the whole `orbit` API. Output goes to a `*run*` buffer
beside the source.

**Hooks:** `orbit.on("job.finished", function(ev) ... end)` gets
`ev.command`, `ev.code` and `ev.buffer` when a job ends.

### Terminal

`:term` opens your shell in a split; `:term htop` runs a program. It's a
real terminal: colours, `Tab`, your shell's plugins, vim, htop and fzf all
work, and it resizes with its window.

While you type in it (`TRM` in the statusline) every key goes to the
program, `Esc` included. One key is Orbit's:

| Keys | What |
| --- | --- |
| `<C-\>` | normal mode: move, search and yank over the scrollback |
| `i` (in normal mode) | back to typing |
| mouse | the program's if it asked for it; else the wheel scrolls and dragging selects |

From normal mode, `<C-w>w` goes to the next window. A terminal you aren't
in stays live. In normal mode its text is a copy from when you got there:
nothing you change in it reaches the program. Lines the terminal wrapped
stay split when you yank them.

`exit` closes a shell's window. After `:term <command>`, the output stays
as text with an `[exited N]` line. `:bc` stops the program.

To use another key, or open a terminal with one:

```lua
orbit.option.set("terminal_escape", "<F2>")
orbit.keymap.set("normal", "<space>T", "terminal.open", { desc = "terminal" })
```

### Process buffers and REPLs

`:proc python3` runs a line-based program (a REPL, a server) as editable
text instead, in a split. The buffer is ordinary text: search it,
select it, yank from it. Everything after the program's last output is
your input line.

| Keys (in a process buffer) | What |
| --- | --- |
| `<ret>` (insert mode) | send the input line |
| `<A-p>`, `<A-n>` (insert mode) | previous / next input |
| `<C-c>` | interrupt the program (Ctrl-c) |
| `<C-d>` (insert mode) | end of input (Ctrl-d) |
| `:process-kill` | stop it |

Closing the buffer (`:bc`) stops the program. `:q` while programs run
warns once; `:q` again stops them and quits. When a program ends, the
buffer keeps its transcript with an `[exited N]` line.

**Send code to a REPL:** `<space>e` sends each selection, or the cursor's
line, to the REPL for the file's language, starting it in a split the
first time (your cursor stays in the file). A `.lua` file runs inside
Orbit instead. The table is in `runtime/lua/repl.lua`:

```lua
orbit.repl.py = "ipython"          -- change one
orbit.repl.sql = "sqlite3 my.db"   -- add one
```

`:repl-attach` points the file at a process buffer you already started
(the only running one, or `:repl-attach <buffer id>`).

On macOS and Linux the program gets a real terminal (a PTY), so REPLs
show their prompts and don't hold back output. Orbit strips colour and
cursor codes and keeps the text; a progress bar that redraws its line
shows only its last state. On Windows the program gets pipes for now, so
some REPLs need their interactive flag (`python -i`).

Programs see `TERM=dumb` and `INSIDE_ORBIT=1`. For your shell, use `:term`:
plugins that redraw the line as you type garble a process buffer.

### Editable listings: folders and branches

Some buffers stand for things: a folder's files, a repository's branches.
You edit them as text, and `:w` makes it so.

**Folders.** `orbit .`, `:e src/`, or `-` from any file (its folder opens
with the cursor on it) shows the folder's entries, folders first, each
ending in `/`.

| Do this | And `:w` does |
| --- | --- |
| change a name | renames it; `sub/name` moves it into `sub/` (made if missing) |
| delete the line | moves it to the system trash |
| add a line | creates an empty file; ending in `/` makes a folder |
| `<ret>` | (no `:w`) opens the file or folder under the cursor |
| `-` | (no `:w`) goes up a folder |
| `(` | (no `:w`) shows or hides the details |
| `<space><space>` | previews the file under the cursor, or every selected line, as Finder's Space does |

**Previews** use the first of these that is there: Quick Look on macOS,
GNOME's Sushi on Linux, the QuickLook app on Windows, and otherwise a
window in Orbit (over SSH too) showing a text file's start, a folder's
names, or what a picture is. `Esc`, `q` or `<space><space>` closes that
window. Reorder or add previewers with `orbit.dired.previewers` (see
`runtime/lua/dired.lua`); keep only the last entry to always use Orbit's
window.

Each name has dimmed details beside it: permissions, owner, size, created
and modified (`Dec 24 14:05`, or `Dec 24  2025` when older than six
months). They aren't text: editing only ever touches names, and a new line
has none until `:w`. Creation time isn't kept by every filesystem, and
permissions and owner are Unix only: those show blank. A narrow window
drops columns from the left first. In `init.lua`:

```lua
orbit.dired.details = false                    -- start hidden; ( shows them
orbit.dired.columns = { "size", "modified" }   -- any of perms owner size created modified
orbit.dired.columns = { "perms", function(e) return e.link and "link" or "" end }
```

A function column gets the `orbit.fs.list` entry and returns its text.

`:w` asks first when something would be deleted ("rename 1, delete 2,
create 0: apply? (y/n)"); `n` keeps your edits. Renaming onto a name that
exists is refused, never overwritten. Until `:w`, `u` undoes as usual and
`:q` won't let you quit with edits pending. If there is no trash (a
network drive), deleting deletes for good and says so.

How lines are matched: each listed line is tracked invisibly, so you can
edit a name anywhere in it, retype it whole, or delete and add lines
around it. A line you yank and paste elsewhere is a new file (empty), not
a move: to move, edit the name.

**Git branches.** `:branches` lists them (the title says which one you're
on). Rename a line to rename the branch, delete a line to delete it
(`git branch -d`: only merged branches; use `git branch -D` for others),
add a line to create one at HEAD; `<ret>` switches to it.

**Your own.** These are Lua adapters (`runtime/lua/dired.lua`,
`runtime/lua/branches.lua`); `examples/git-tags.lua` is one more. An
adapter is a `list` function and an `apply` function; see the Lua API.

### Runbooks

A markdown file is a runbook. Put the cursor in a fenced code block and
press `<space>r`. The block runs by its fence language, using the same
table as the runner (`orbit.runner`; `lua` runs inside Orbit). Its output
goes in a `~~~output` block right under it (tildes, so output that holds
```` ``` ```` lines can't end it early):

````markdown
```sh
ls ~/notes | wc -l
```
~~~output
42
~~~
````

- Running again replaces the output block. `<space>r` in an output block
  runs the block above it.
- Output longer than 10 lines (`orbit.runbook.fold_over`) is folded under
  the block, shown as one line and a count. `zo` opens it, `zc` closes it.
- The file stays plain markdown. Save it and the output is saved too.
- `:runbook-all` runs every block from the top, each once the one before
  has finished. Blocks with no language or no runner are skipped.
- A block indented inside a list runs without the indent, and its output
  block keeps it.
- Each block runs on its own, in a fresh process. Put `session` on the
  fence (```` ```sh session ````) and blocks share one shell, so `cd`,
  variables and imports carry over. Use `session=name` for more than one.
  Sessions exist for `sh`, `bash`, `zsh` and `py`; add your own in
  `orbit.runbook.sessions`. A session is a process buffer, so `:b` shows
  it. An error in a block doesn't end the session. Output that arrives
  while you're typing waits until you leave insert mode. Sessions need a
  Unix terminal.
- Nothing runs unless you press the key. There is no trust prompt.

### Folding

`zf` folds the selected lines, `za` toggles the fold under the cursor,
`zo`/`zc` open and close it, `zR`/`zM` open and close every fold. A
closed fold shows its first line and how many lines it hides. `j` and
`k` step over it, and moving into it opens it. Lua:
`buf:fold(first, last, closed)` and `buf:folds()`.

## 11. Language servers, formatters, linters

Open a file and Orbit starts its language server, if one is installed:
rust-analyzer, basedpyright or pyright, lua-language-server, gopls,
typescript-language-server, clangd, taplo, marksman, the JSON server.
Orbit never installs anything. Run `orbit --health` (or `:health`) to see
what is found and the command to install what isn't.

| Keys | What |
| --- | --- |
| `K` | documentation for the symbol under the cursor (any key closes it) |
| `gd` `gy` `gi` | go to definition, type definition, implementation |
| `gr` | references, in a picker |
| `<space>s` | symbols in this file |
| `<space>R`, `:rename name` | rename everywhere |
| `<space>a` | code actions (quick fixes, refactors) |
| `<space>=`, `:format` | format the file |
| `]d` `[d` | next / previous diagnostic |
| `<space>d` `<space>D` | diagnostics in this file / the workspace |
| `<space>k` | the full messages on this line |
| `:lsp-restart` | restart the servers |

**Diagnostics** colour the line number (red for an error, yellow for a
warning; with line numbers off, a letter `E W I H` marks the line) and
underline the code; errors also show their message at the end of the line.
Change it:

```lua
orbit.option.set("diagnostics", "sign")    -- the gutter only
orbit.option.set("diagnostics", "default") -- gutter + underline, errors at line end
orbit.option.set("diagnostics", "inline")  -- every message at its line end
```

**Completion** pops up as you type. `<C-n>`/`<C-p>` or the arrows move,
`<Tab>` or `<C-y>` accepts, and `<Enter>` accepts only after you moved in the
list (otherwise it's a newline). `<Esc>` closes the list. `<C-x>` opens it by
hand; `orbit.option.set("completion_auto", false)` makes that the only way.
Without a server it offers words from your open buffers. Signature help
shows above the cursor after `(`.

**Formatting on save** is on: before each `:w`, Orbit runs the formatter for
the file (from `orbit.formatters`, if the program is installed, for example
rustfmt, ruff, gofmt, prettier, stylua) or else the language server's. A
formatter that fails or takes over 3 seconds leaves the text alone and the
file is saved anyway. Turn it off with
`orbit.option.set("format_on_save", false)`.

**Linters** from `orbit.linters` (shellcheck for shell scripts by default)
run after each save; their findings are diagnostics like the server's.

Everything is configured in Lua (`runtime/lua/lsp.lua` has the defaults):

```lua
-- another server for Python
orbit.lsp.languages.python.servers = {
  { name = "pylsp", cmd = { "pylsp" }, settings = { pylsp = { plugins = {} } } },
}
-- a new language
orbit.lsp.languages.zig = {
  extensions = { "zig" }, roots = { "build.zig" },
  servers = { { name = "zls", cmd = { "zls" }, install = "brew install zls" } },
}
orbit.formatters.zig = "zig fmt --stdin"
orbit.linters.py = { cmd = "ruff check --output-format concise %f" }
```

## 12. Git

In a git repository, the gutter marks lines changed against the index:
a bar for added (`diff.plus`) and changed (`diff.delta`) lines, `▔` where
lines were removed (`diff.minus`). Orbit runs the `git` command when a file
is opened or saved and when the terminal regains focus; without git on
PATH nothing shows.

| Keys | What |
| --- | --- |
| `]g` `[g` | next / previous change |
| `<space>gr` | reset the change under the cursor to the index's text |
| `<space>gb` | who last changed this line |
| `:blame` | the whole file's blame, in a buffer |

`orbit.option.set("git_blame_inline", true)` shows the cursor line's blame
after its text. Staging and commits are left to a future git plugin; Lua
has `orbit.git.hunks()` and `orbit.git.blame(line)` to build one.

## 12b. AI

**Set up.** Orbit uses Anthropic's API by default. It needs one of these:
- `ANTHROPIC_API_KEY` in your environment
- a `key_cmd` that prints the key (e.g. from the macOS Keychain)
- the `ant auth login` sign-in

`orbit --health` shows which one it found. Requests go through `curl`. The
key goes to curl on its standard input, never on a command line, and is
never written anywhere.

**`<space>i`: change code by an instruction.** Type what you want ("add
error handling", "rename to snake_case").
- Each selection is rewritten in place, all at once, as one undo step: `u`
  takes the whole edit back.
- A selection sends only itself, the file's path and language, and the
  instruction.
- With only a cursor, the reply goes in at the cursor, and the whole file
  (up to 3000 lines) goes along as context.
- `Alt-p` in the prompt brings back earlier instructions. Every prompt
  remembers its history, `:` included.

**`<space>I`: ask.** A question about the selection (or the file). The
answer goes in the `*ai*` buffer beside it.

**What it costs.** `:ai-log` lists every request: the exact text sent, the
tokens used and an estimated cost. While requests are out, the statusline
shows `⋯ ai`.

**Ghost text.** Suggestions as you type, shown dimmed at the end of the
line. `Tab` takes one; any other key carries on as normal.
- Off by default, because when it's on, code goes out without you
  pressing a key. Turn it on with `orbit.ai.ghost = true`. It asks after
  300 ms without typing (`orbit.ai.ghost_delay_ms`).
- `Alt-\` asks once, even when it's off.
- It uses Claude Haiku (fast and cheap). A local Ollama code model works
  too and sends nothing off your machine: `orbit.ai.use.ghost = "ollama"`.
- Only at the end of a line, or before closing brackets and quotes.

**Other models.** In your `init.lua`:
```lua
orbit.ai.use.edit = "sonnet"                -- cheaper and faster than the default Opus
orbit.ai.providers.ollama.model = "qwen2.5-coder:7b"
orbit.ai.use.edit = "ollama"                -- a local model; nothing leaves your machine
orbit.ai.providers.claude.key_cmd = "security find-generic-password -w -s anthropic"
```
Providers speak either Anthropic's format or the OpenAI-compatible one,
which covers OpenAI, Ollama, LM Studio, OpenRouter and llama.cpp.

## 12c. Agents

Coding agents that speak ACP (the Agent Client Protocol) run in a
markdown buffer.
- **Start:** `<space>c` opens the agent for this folder (Claude by default).
  `:agent gemini` starts another.
- **Talk:** type after `## you` at the bottom; `Enter` sends. Replies stream
  in above. `Ctrl-C` stops the current turn.
- **Tool calls** show as one line each with their status. Their output is
  folded under it (`za` opens it). The agent's plan shows as a checklist.
- **Permissions** are asked in the prompt line: `a` allow once, `A` always,
  `r` reject, `R` reject always. Press `Esc` to leave one for later, then
  answer it with `:agent-answer`.
- **Files:** the agent reads your buffers, unsaved edits included. Its
  writes go into the open buffer (one undo step) and are saved. If you have
  unsaved edits there, Orbit asks first.
- **Orbit's MCP server:** agents get it, so they can see your selections
  and diagnostics and run Orbit commands. Turn it off with
  `orbit.agents.mcp = false`.

Orbit never installs agents. `orbit --health` lists them with install
commands:
- Claude: `npm install -g @zed-industries/claude-agent-acp` (uses your
  Claude Code login)
- Gemini: `npm install -g @google/gemini-cli`

Add any other ACP agent with `orbit.agents.NAME = { cmd = { "prog", "--acp" } }`.

## 13. Scripting from outside: `orbit ctl`

Each running Orbit listens on a private local socket and sets
`ORBIT_SOCKET` for programs started from it. `orbit ctl` talks to it (the
newest instance by default, or `--socket PATH`).

```sh
orbit ctl state              # mode, buffers, views, selections (JSON)
orbit ctl run file.save      # run any command
orbit ctl read 1             # buffer 1's text
orbit ctl sel get            # selections of the focused view
orbit ctl raw buffer.edit '{"id":1,"from":0,"to":0,"text":"hi"}'
```

The protocol is JSON-RPC 2.0, one object per line. Methods: `state.get`,
`command.list`, `command.run`, `buffer.read`, `buffer.edit`,
`buffer.diagnostics`, `selection.set`, `events.subscribe`. Offsets are
bytes.

### Agents: `orbit mcp`

`orbit mcp` is an MCP server (stdio) for coding agents. It drives the
Orbit you are looking at, through the same socket:

```sh
claude mcp add orbit -- orbit mcp     # Claude Code; other clients: command `orbit mcp`
```

The agent gets these tools:
- `state`: buffers, focus, selections
- `read_buffer`: numbered lines, unsaved changes included
- `edit_buffer`: by line range or exact text
- `open_file`, `list_commands`, `run_command`, `diagnostics`
- `select`: you see the selection

Each edit is one undo step, so `u` takes back an agent's change.
Nothing is saved until the agent runs `file.save` or you `:w`.

Everything is allowed by default, including shell commands, the runner
and Lua: it's your agent on your own socket. `orbit mcp --no-shell`
refuses those commands. It guards against accidents, not against a
hostile agent: one that can edit and save files can still get code run
(through a build script, a git config, your `init.lua`).

An agent stays with the Orbit it first reached, even if you start
another. Diagnostics columns are characters, 1-based.

## 14. Crash recovery

If Orbit crashes it restores your terminal and saves unsaved buffers to
`~/.local/state/orbit/recovery` (private to you). On the next start it
tells you; `:recover` opens them (with their original paths, marked
unsaved) and `:recover-clear` deletes them.

## 15. Troubleshooting

| Symptom | Try |
| --- | --- |
| Config error at startup | `:messages`, or start with `orbit --clean` |
| Colours look wrong | `:theme onedark` (a fixed palette), or check `$COLORTERM` for truecolor |
| `terminal` theme shows defaults | your terminal didn't answer the colour query (some multiplexers block it) |
| Clipboard does nothing on Linux | install `wl-clipboard` (Wayland) or `xclip` (X11) |
| `orbit ctl` finds nothing | run it from a shell started inside Orbit, or pass `--socket` |
| Can't find `runtime/` | set `ORBIT_RUNTIME=/path/to/orbit/runtime` |
| `:w` in a folder says "already exists" | two lines have the same name, or the new name is taken: nothing was overwritten |
| A shell in `:proc` shows garbled lines | use `:term`, a real terminal |
| `<C-\>` does nothing in a terminal | something outside Orbit takes it: set `terminal_escape` (section 10) |
