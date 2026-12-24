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

-- Compiled languages: build next to the file, run, then delete the binary.
if package.config:sub(1, 1) ~= "\\" then
  local build = function(compiler)
    return compiler .. " {file} -o {file}.bin && {file}.bin; s=$?; rm -f {file}.bin; exit $s"
  end
  orbit.runner.c = build("cc")
  for _, ext in ipairs({ "cpp", "cc", "cxx" }) do
    orbit.runner[ext] = build("c++")
  end
end

local windows = package.config:sub(1, 1) == "\\"

local function quote(s)
  if windows then return '"' .. s .. '"' end
  return "'" .. s:gsub("'", "'\\''") .. "'"
end

local function chars(s)
  return select(2, s:gsub("[^\128-\191]", ""))
end

local seq = 0
-- seeded per Lua state, so two Orbits (or tests) starting in the same
-- second don't pick the same names
math.randomseed(os.time() + math.floor(os.clock() * 1e6) + (tonumber(tostring({}):match("(%x+)$"), 16) or 0) % 1e6)
-- A temp file beside the source (so relative imports work), unique per
-- run; in the system temp folder when that folder isn't writable.
local function temp_file(path, ext)
  seq = seq + 1
  local name = (".orbit-run-%d-%d-%d.%s"):format(os.time(), math.random(1e6), seq, ext or "txt")
  local dir = path and path:match("^(.*)[/\\]")
  if path and not dir then dir = "." end
  if dir and not (dir:match("^/") or dir:match("^%a:")) then
    dir = (os.getenv("PWD") or ".") .. "/" .. dir
  end
  if dir then
    local p = dir .. "/" .. name
    local f = io.open(p, "w")
    if f then return p, f end
  end
  local base = os.tmpname()
  os.remove(base)
  local p = base .. "." .. (ext or "txt")
  return p, assert(io.open(p, "w"))
end

-- The code to run: each selection longer than the cursor, else the whole text.
local function chunks(buf, view)
  local text = buf:text()
  local out = {}
  for _, r in ipairs(view:selections()) do
    local from, to = math.min(r.anchor, r.head), math.max(r.anchor, r.head)
    local s = text:sub(from + 1, to)
    if chars(s) > 1 then table.insert(out, s) end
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

-- for runbook.lua
orbit._runner = { quote = quote, temp_file = temp_file }

orbit.command.define("run", function()
  local buf, view = orbit.buffer.current(), orbit.view.current()
  local path = buf:path()
  local ext = path and path:match("%.([%w_]+)$")
  if (ext == "md" or ext == "markdown" or buf:language() == "markdown") and orbit.runbook then
    return orbit.command.run("runbook.run")
  end
  if ext == "lua" or buf:language() == "lua" then
    for _, code in ipairs(chunks(buf, view)) do run_lua(code) end
    return
  end
  local shebang = (buf:line(1) or ""):match("^#!%s*(.-)%s*$")
  local template = shebang and (shebang .. " {file}") or (ext and orbit.runner[ext])
  if not template then
    return orbit.message("don't know how to run this: add orbit.runner." .. (ext or "<ext>"), "error")
  end
  local all = chunks(buf, view)
  for i, code in ipairs(all) do
    local tmp, f = temp_file(path, ext)
    f:write(code)
    f:close()
    local cmd = template:gsub("{file}", function() return quote(tmp) end)
    -- shell.run_command streams into this buffer's *run* buffer and
    -- deletes the temp file when the program exits
    orbit.command.run("shell.run_command", { cmd, tmp, tostring(i), tostring(#all) })
  end
end, { desc = "run this file, or each selection (shebang, then orbit.runner)" })

orbit.keymap.set("normal", "<space>r", "run", { desc = "run file / selections" })
