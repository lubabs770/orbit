-- Default keys, Helix-style. Override any of them in your init.lua with
-- orbit.keymap.set / orbit.keymap.del.
local set, group = orbit.keymap.set, orbit.keymap.group

local normal = {
  -- motions
  h = "move.left", ["<left>"] = "move.left",
  l = "move.right", ["<right>"] = "move.right",
  k = "move.up", ["<up>"] = "move.up",
  j = "move.down", ["<down>"] = "move.down",
  w = "move.word.next_start", b = "move.word.prev_start", e = "move.word.next_end",
  W = "move.WORD.next_start", B = "move.WORD.prev_start", E = "move.WORD.next_end",
  gh = "move.line.start", ["<home>"] = "move.line.start",
  gl = "move.line.end", ["<end>"] = "move.line.end",
  gs = "move.line.first_nonblank",
  gg = "goto.file.start", ge = "goto.file.end", G = "goto.line",
  f = "find.next_char", t = "find.till_char",
  F = "find.prev_char", T = "find.till_prev_char",
  -- selections
  x = "select.line", ["%"] = "select.all", s = "select.regex",
  ["<A-s>"] = "split.selection.lines",
  [";"] = "select.collapse", ["<A-;>"] = "select.flip",
  [","] = "select.keep_primary",
  C = "cursor.copy_below", ["<A-C>"] = "cursor.copy_above",
  ["/"] = "search.forward", n = "search.next", N = "search.prev",
  -- edits
  d = "edit.delete", c = "edit.change", y = "edit.yank",
  p = "edit.paste_after", P = "edit.paste_before",
  r = "edit.replace", ["~"] = "edit.toggle_case",
  o = "edit.open_below", O = "edit.open_above",
  ["<gt>"] = "edit.indent", ["<lt>"] = "edit.unindent",
  J = "edit.join", u = "edit.undo", U = "edit.redo",
  -- modes
  i = "mode.insert", a = "mode.append",
  I = "mode.insert_line_start", A = "mode.append_line_end",
  v = "mode.select", ["<esc>"] = "mode.normal",
  [":"] = "prompt.command",
  -- windows
  ["<C-w>v"] = "window.split_v", ["<C-w>s"] = "window.split_h",
  ["<C-w>w"] = "window.focus_next", ["<C-w>q"] = "window.close",
  ["<C-w>o"] = "window.only",
  -- space leader
  ["<space>f"] = "picker.files", ["<space>b"] = "picker.buffers",
  ["<space>t"] = "picker.themes",
  ["<space>wv"] = "window.split_v", ["<space>ws"] = "window.split_h",
  ["<space>ww"] = "window.focus_next", ["<space>wq"] = "window.close",
  ["<space>wo"] = "window.only",
  ["<space>F"] = "float.open_scratch", ["<space>q"] = "float.close",
  ["<space>y"] = "clipboard.yank",
  -- M2: the shell merge (Sam's decision: ! prompts, Alt-! runs the line)
  ["!"] = "shell.insert", ["<A-!>"] = "shell.run_line", ["|"] = "shell.pipe",
  ["<space>!"] = "shell.to_buffer", ["<C-c>"] = "shell.cancel",
  ["<space>p"] = "clipboard.paste_after", ["<space>P"] = "clipboard.paste_before",
  -- M3a: language servers
  K = "lsp.hover", gd = "lsp.definition", gy = "lsp.type_definition",
  gi = "lsp.implementation", gr = "lsp.references",
  ["]d"] = "diagnostics.next", ["[d"] = "diagnostics.prev",
  ["<space>R"] = "lsp.rename", ["<space>a"] = "lsp.code_actions",
  ["<space>s"] = "lsp.symbols", ["<space>d"] = "diagnostics.picker",
  ["<space>D"] = "diagnostics.workspace", ["<space>k"] = "diagnostics.show",
  ["<space>="] = "lsp.format",
  -- M3b: git
  ["]g"] = "git.next_hunk", ["[g"] = "git.prev_hunk",
  ["<space>gb"] = "git.blame_line", ["<space>gr"] = "git.reset_hunk",
  -- M4: folds
  zf = "fold.create", zo = "fold.open", zc = "fold.close", za = "fold.toggle",
  zR = "fold.open_all", zM = "fold.close_all",
}

for keys, cmd in pairs(normal) do
  set("normal", keys, cmd)
  set("select", keys, cmd)
end
set("select", "v", "mode.normal")

-- select mode has the same keys, so the same labels
for _, mode in ipairs({ "normal", "select" }) do
  group(mode, "<space>", "space")
  group(mode, "<space>w", "window")
  group(mode, "g", "goto")
  group(mode, "<C-w>", "window")
  group(mode, "]", "next")
  group(mode, "[", "previous")
  group(mode, "<space>g", "git")
  group(mode, "z", "fold")
end

local insert = {
  ["<esc>"] = "mode.normal", ["<ret>"] = "insert.newline",
  ["<bs>"] = "insert.backspace", ["<del>"] = "insert.delete",
  ["<tab>"] = "insert.tab", ["<S-tab>"] = "edit.unindent", ["<C-x>"] = "lsp.complete",
  ["<left>"] = "move.left", ["<right>"] = "move.right",
  ["<up>"] = "move.up", ["<down>"] = "move.down",
}
for keys, cmd in pairs(insert) do
  set("insert", keys, cmd)
end
