-- Runbooks (M4): code blocks in markdown are runnable. <space>r on a block
-- runs it by its fence language (through orbit.runner); the output goes in
-- a block tagged `output` right under it, a re-run replaces it, and long
-- output is folded (zo opens it). The file stays plain markdown.
--
--   ```sh                each block runs on its own, in a fresh process
--   ```sh session        blocks with `session` share one shell (cd,
--   ```py session=db     variables, imports carry over), named or per language
--
-- Nothing runs unless you press the key on a block. :runbook-all runs every
-- block from the top.

if not orbit.process then return end -- needs the editor host

orbit.runbook = {
  -- fence language -> orbit.runner / sessions key, when they differ
  aliases = {
    python = "py", python3 = "py", shell = "sh", console = "sh",
    javascript = "js", node = "js", typescript = "ts", ruby = "rb",
    golang = "go", rust = "rs", perl = "pl",
  },
  -- output longer than this many lines is folded
  fold_over = 10,
  -- how to keep a session: the program, and how to send code followed by
  -- a line that prints `done` (so Orbit knows where the output ends)
  sessions = {},
}

local function pystr(s)
  s = s:gsub("\\", "\\\\"):gsub("'", "\\'"):gsub("\n", "\\n")
  return "'" .. s .. "'"
end

local function shell_session(cmd)
  return {
    cmd = cmd,
    send = function(code, done) return code .. "\necho '" .. done .. "'" end,
  }
end

-- Sessions read code from a pipe with the terminal's echo off: no
-- prompts, no echo, only what the code prints.
orbit.runbook.sessions.sh = shell_session("stty -echo; cat | sh")
orbit.runbook.sessions.bash = shell_session("stty -echo; cat | bash --norc --noprofile")
orbit.runbook.sessions.zsh = shell_session("stty -echo; cat | zsh -f")
orbit.runbook.sessions.py = {
  cmd = [[stty -echo; exec python3 -u -c 'import sys, traceback
g = {"__name__": "__main__"}
for line in sys.stdin:
    try: exec(line, g)
    except BaseException: traceback.print_exc()']],
  -- one line each: the loop above runs a line at a time
  send = function(code, done) return "exec(" .. pystr(code) .. ")\nprint(" .. pystr(done) .. ")" end,
}

local windows = package.config:sub(1, 1) == "\\"
local function quote(s)
  if windows then return '"' .. s .. '"' end
  return "'" .. s:gsub("'", "'\\''") .. "'"
end

-- Lines of `text` and the byte offset where each starts (1-based lines).
local function split(text)
  local lines, starts, pos = {}, {}, 1
  while pos <= #text do
    local nl = text:find("\n", pos, true)
    table.insert(starts, pos - 1)
    table.insert(lines, text:sub(pos, (nl or #text + 1) - 1))
    pos = (nl or #text) + 1
  end
  return lines, starts
end

-- Fenced blocks: { open=, close=, info=, lang=, session= } (line numbers).
local function blocks(lines)
  local out, open = {}, nil
  for n, line in ipairs(lines) do
    if open then
      local fence = line:match("^%s*([`~]+)%s*$")
      if fence and fence:sub(1, 1) == open.char and #fence >= #open.fence then
        open.close = n
        table.insert(out, open)
        open = nil
      end
    else
      local fence, info = line:match("^%s*([`~][`~][`~]+)%s*(.-)%s*$")
      if fence then
        local lang = info:match("^([%w_+-]+)") or ""
        local session = info:match("session=([%w_-]+)") or (info:match("%f[%w]session%f[^%w=]") and lang)
        open = { open = n, fence = fence, char = fence:sub(1, 1), info = info, lang = lang:lower(), session = session }
      end
    end
  end
  return out
end

local function at_line(bs, line)
  for i, b in ipairs(bs) do
    if b.open <= line and line <= b.close then
      -- in an output block: run the block it belongs to
      if b.lang == "output" and i > 1 and bs[i - 1].close + 1 == b.open then return bs[i - 1] end
      return b
    end
  end
end

local seq = 0
local sessions = {} -- session name -> process buffer id

local function running(id)
  for _, p in ipairs(orbit.process.list()) do
    if p.buffer == id and p.running then return true end
  end
  return false
end

-- Empties (or makes) the output block under `b`; returns the line number
-- of its closing fence, where output goes in.
local function output_block(buf, b, lines, starts, bs)
  local text = buf:text()
  local from = starts[b.close + 1] or #text
  local to = from
  for _, o in ipairs(bs) do
    if o.open == b.close + 1 and o.lang == "output" then
      to = starts[o.close + 1] or #text
    end
  end
  local prefix = (not starts[b.close + 1] and text:sub(-1) ~= "\n") and "\n" or ""
  buf:edit(from, to, prefix .. "```output\n```\n")
  return b.close + 2
end

local function run_lua(code)
  local out = {}
  local old = print
  print = function(...)
    local parts = {}
    for i = 1, select("#", ...) do parts[i] = tostring(select(i, ...)) end
    table.insert(out, table.concat(parts, "\t"))
  end
  local f, err = load(code, "=runbook")
  local ok, res = false, err
  if f then ok, res = pcall(f) end
  print = old
  if not ok then table.insert(out, "error: " .. tostring(res))
  elseif res ~= nil then table.insert(out, "=> " .. tostring(res)) end
  return #out > 0 and (table.concat(out, "\n") .. "\n") or ""
end

local function run_block(buf, b)
  local lines, starts = split(buf:text())
  if b.lang == "output" then return orbit.message("that's an output block", "error") end
  local code = table.concat(lines, "\n", b.open + 1, b.close - 1)
  local ext = orbit.runbook.aliases[b.lang] or b.lang
  local close = output_block(buf, b, lines, starts, blocks(lines))
  local fold = orbit.runbook.fold_over
  if ext == "lua" then
    local _, st = split(buf:text())
    buf:edit(st[close], st[close], run_lua(code))
    return
  end
  seq = seq + 1
  if b.session then
    local s = orbit.runbook.sessions[ext]
    if not s then
      return orbit.message("no session for " .. b.lang .. ": add orbit.runbook.sessions." .. ext, "error")
    end
    local id = sessions[b.session]
    if not (id and running(id)) then
      id = orbit.process.open(s.cmd, { focus = false })
      sessions[b.session] = id
    end
    local done = "<<orbit-" .. seq .. ">>"
    orbit.process.capture(id, done, close, fold)
    orbit.process.send(id, s.send(code, done))
    return
  end
  local template = orbit.runner[ext]
  if not template then
    return orbit.message("don't know how to run " .. b.lang .. ": add orbit.runner." .. ext, "error")
  end
  local base = os.tmpname()
  os.remove(base)
  local tmp = base .. "." .. ext
  local f = assert(io.open(tmp, "w"))
  f:write(code .. "\n")
  f:close()
  local cmd = template:gsub("{file}", function() return quote(tmp) end)
  orbit.command.run("shell.stream_into", { cmd, tostring(close), tmp, tostring(fold) })
end

orbit.command.define("runbook.run", function()
  local buf = orbit.buffer.current()
  local sel = orbit.view.current():selections()[1]
  local line = buf:offset_to_pos(math.min(sel.anchor, sel.head))
  local b = at_line(blocks((split(buf:text()))), line)
  if not b then return orbit.message("not in a code block", "error") end
  run_block(buf, b)
end, { desc = "run the markdown code block under the cursor" })

orbit.command.define("runbook.run_all", function()
  local buf = orbit.buffer.current()
  local k = 0
  while true do
    k = k + 1
    local n, target = 0, nil
    for _, b in ipairs(blocks((split(buf:text())))) do
      if b.lang ~= "output" then
        n = n + 1
        if n == k then target = b break end
      end
    end
    if not target then break end
    run_block(buf, target)
  end
end, { desc = "run every code block in this markdown file, from the top" })
