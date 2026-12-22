-- Send code to a REPL (M4). <space>e sends each selection, or the line, to
-- the REPL for this file's language (by extension), starting it in a split
-- the first time. Lua runs inside Orbit. Change or add languages in your
-- init.lua:
--   orbit.repl.py = "ipython"
--   orbit.repl.sql = "sqlite3 my.db"
-- :repl-attach [buffer] points this file at a process buffer you already
-- have (the only running one when no buffer is given).
orbit.repl = {
  py = "python3", js = "node", ts = "deno", rb = "irb",
  sh = "sh", bash = "bash", zsh = "zsh", fish = "fish",
  hs = "ghci", ml = "ocaml", r = "R", jl = "julia",
  ex = "iex", exs = "iex", erl = "erl", clj = "clojure",
  scm = "guile", rkt = "racket", php = "php -a", pl = "perl -de0",
}

local attached = {} -- source buffer id -> process buffer id
local started = {} -- REPL command -> process buffer id

local function running(id)
  for _, p in ipairs(orbit.process.list()) do
    if p.buffer == id and p.running then return true end
  end
  return false
end

local function chars(s)
  return select(2, s:gsub("[^\128-\191]", ""))
end

-- Each selection longer than the cursor, else the cursor's line.
local function code(buf, view)
  local text, out = buf:text(), {}
  local sels = view:selections()
  for _, r in ipairs(sels) do
    local from, to = math.min(r.anchor, r.head), math.max(r.anchor, r.head)
    local s = text:sub(from + 1, to)
    if chars(s) > 1 then table.insert(out, (s:gsub("\n$", ""))) end
  end
  if #out == 0 then
    local line = buf:offset_to_pos(math.min(sels[1].anchor, sels[1].head))
    out = { buf:line(line) or "" }
  end
  return out
end

local function run_lua(src)
  local f, err = load(src, "=repl")
  if not f then return orbit.message(err, "error") end
  local ok, res = pcall(f)
  if not ok then return orbit.message(tostring(res), "error") end
  if res ~= nil then orbit.message("=> " .. tostring(res)) end
end

orbit.command.define("repl.send", function()
  local buf, view = orbit.buffer.current(), orbit.view.current()
  local path = buf:path() or ""
  local ext = path:match("%.([%w_]+)$")
  if ext == "lua" or buf:language() == "lua" then
    for _, src in ipairs(code(buf, view)) do run_lua(src) end
    return
  end
  local target = attached[buf.id]
  if not (target and running(target)) then
    local cmd = ext and orbit.repl[ext]
    if not cmd then
      return orbit.message("no REPL for this file: set orbit.repl." .. (ext or "<ext>")
        .. " or use :repl-attach", "error")
    end
    target = started[cmd]
    if not (target and running(target)) then
      target = orbit.process.open(cmd, { focus = false })
      started[cmd] = target
    end
    attached[buf.id] = target
  end
  for _, src in ipairs(code(buf, view)) do
    -- a block of several lines ends with a blank one (Python needs it)
    if src:find("\n") then src = src .. "\n" end
    orbit.process.send(target, src)
  end
end, { desc = "send the selections (or the line) to this language's REPL" })

orbit.command.define("repl.attach", function(ctx)
  local buf = orbit.buffer.current()
  local id = tonumber(ctx.args[1])
  if not id then
    local live = {}
    for _, p in ipairs(orbit.process.list()) do
      if p.running and p.buffer ~= buf.id then table.insert(live, p) end
    end
    if #live ~= 1 then
      local names = {}
      for _, p in ipairs(live) do table.insert(names, p.buffer .. " (" .. p.command .. ")") end
      return orbit.message("repl-attach <buffer>: running: " .. (#names > 0 and table.concat(names, ", ") or "none"), "error")
    end
    id = live[1].buffer
  end
  if not running(id) then return orbit.message("buffer " .. id .. " has no running program", "error") end
  attached[buf.id] = id
  orbit.message("sending to buffer " .. id)
end, { desc = "send this file's code to a process buffer: repl.attach [buffer]" })

orbit.keymap.set("normal", "<space>e", "repl.send", { desc = "send to REPL" })
orbit.keymap.set("select", "<space>e", "repl.send", { desc = "send to REPL" })
