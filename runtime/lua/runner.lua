-- The runner (M2 prototype): <space>r or :run runs the current buffer, or
-- each selection in parallel when there is a real selection.
--
-- The program comes from the shebang first, then from orbit.runner keyed
-- by file extension; {file} is the file to run. Unsaved text is run from
-- a temporary file next to the original, so relative imports still work.
-- Lua runs inside Orbit itself. Change the table in your init.lua:
--   orbit.runner.py = "uv run {file}"

orbit.runner = {
  py = "python3 {file}",
  js = "node {file}",
  ts = "deno run {file}",
  sh = "sh {file}",
  bash = "bash {file}",
  zsh = "zsh {file}",
  rb = "ruby {file}",
  go = "go run {file}",
  rs = "rust-script {file}",
  pl = "perl {file}",
  php = "php {file}",
}

local function quote(s)
  return "'" .. s:gsub("'", "'\\''") .. "'"
end

-- The code to run: each selection longer than the cursor, else the whole text.
local function chunks(buf, view)
  local text = buf:text()
  local out = {}
  for _, r in ipairs(view:selections()) do
    local from, to = math.min(r.anchor, r.head), math.max(r.anchor, r.head)
    if to - from > 1 then table.insert(out, text:sub(from + 1, to)) end
  end
  if #out == 0 then out = { text } end
  return out
end

local function run_lua(code)
  local f, err = load(code, "=run")
  if not f then return orbit.message(err, "error") end
  local ok, res = pcall(f)
  if ok then
    orbit.message("=> " .. tostring(res))
  else
    orbit.message(tostring(res), "error")
  end
end

orbit.command.define("run", function()
  local buf, view = orbit.buffer.current(), orbit.view.current()
  local path = buf:path()
  local ext = path and path:match("%.([%w_]+)$")
  if ext == "lua" or buf:language() == "lua" then
    for _, code in ipairs(chunks(buf, view)) do run_lua(code) end
    return
  end
  local shebang = (buf:line(1) or ""):match("^#!%s*(.-)%s*$")
  local template = shebang and (shebang .. " {file}") or (ext and orbit.runner[ext])
  if not template then
    return orbit.message("don't know how to run this: add orbit.runner." .. (ext or "<ext>"), "error")
  end
  local dir = path and path:match("^(.*)[/\\]") or "."
  local all = chunks(buf, view)
  for i, code in ipairs(all) do
    local tmp = ("%s/.orbit-run-%d-%d.%s"):format(dir, os.time(), i, ext or "txt")
    local f = assert(io.open(tmp, "w"))
    f:write(code)
    f:close()
    local cmd = template:gsub("{file}", function() return quote(tmp) end)
    -- shell.run_command streams into this buffer's *run* buffer and
    -- deletes the temp file when the program exits
    orbit.command.run("shell.run_command", { cmd, tmp, tostring(i), tostring(#all) })
  end
end, { desc = "run this file, or each selection (shebang, then orbit.runner)" })

orbit.keymap.set("normal", "<space>r", "run", { desc = "run file / selections" })
