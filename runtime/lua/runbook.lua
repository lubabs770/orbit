-- Runbooks (M4): code blocks in markdown are runnable. <space>r on a block
-- runs it by its fence language (through orbit.runner); the output goes in
-- a `~~~output` block right under it, a re-run replaces it, and long
-- output is folded (zo opens it). The file stays plain markdown.
--
--   ```sh                each block runs on its own, in a fresh process
--   ```sh session        blocks with `session` share one shell (cd,
--   ```py session=db     variables, imports carry over), named or per language
--
-- Nothing runs unless you press the key on a block. :runbook-all runs every
-- block from the top, one after another.

if not orbit.process then return end -- needs the editor host

local windows = package.config:sub(1, 1) == "\\"
local quote, temp_file = orbit._runner.quote, orbit._runner.temp_file

orbit.runbook = {
  -- fence language -> orbit.runner / sessions key, when they differ
  aliases = {
    python = "py", python3 = "py", shell = "sh", console = "sh",
    javascript = "js", node = "js", typescript = "ts", ruby = "rb",
    golang = "go", rust = "rs", perl = "pl",
  },
  -- output longer than this many lines is folded
  fold_over = 10,
  -- how to keep a session: the program, and the line that runs a block's
  -- file and then prints `done` (so Orbit knows where its output ends)
  sessions = {},
}

-- Sessions read from a pipe with the terminal's echo off: no prompts, no
-- echo, only what the code prints. A block runs from a file (no line
-- limit), with stdin closed so it can't eat what comes next, and an error
-- in it doesn't end the session.
local function shell_session(sh)
  return {
    cmd = "stty -echo; cat | " .. sh,
    send = function(file, done) return "command . " .. quote(file) .. " </dev/null; echo '" .. done .. "'" end,
  }
end
orbit.runbook.sessions.sh = shell_session("sh")
orbit.runbook.sessions.bash = shell_session("bash --norc --noprofile")
orbit.runbook.sessions.zsh = shell_session("zsh -f")
orbit.runbook.sessions.py = {
  cmd = [[stty -echo; exec python3 -u -c 'import sys, traceback
g = {"__name__": "__main__"}
for line in sys.stdin:
    try: exec(line, g)
    except BaseException: traceback.print_exc()
    sys.stdout.flush()']],
  send = function(file, done)
    local lit = ("%q"):format(file)
    return ("exec(compile(open(%s).read(), %s, 'exec'))\nprint(%q)"):format(lit, lit, done)
  end,
}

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

-- Fenced blocks: { open=, close=, indent=, lang=, session= } (line numbers).
local function blocks(lines)
  local out, open = {}, nil
  for n, line in ipairs(lines) do
    line = line:gsub("\r$", "")
    if open then
      local fence = line:match("^%s*([`~]+)%s*$")
      if fence and fence:sub(1, 1) == open.char and #fence >= #open.fence then
        open.close = n
        table.insert(out, open)
        open = nil
      end
    else
      local indent, fence, info = line:match("^(%s*)([`~][`~][`~]+)%s*(.-)%s*$")
      if fence then
        local lang = (info:match("^([%w_+-]+)") or ""):lower()
        local session
        for word in info:gmatch("%S+") do
          if word == "session" then session = "" end
          session = word:match("^session=([%w_-]+)$") or session
        end
        open = { open = n, fence = fence, char = fence:sub(1, 1), indent = indent, lang = lang, session = session }
      end
    end
  end
  return out
end

local function output_after(bs, b)
  for _, o in ipairs(bs) do
    if o.open == b.close + 1 and o.lang == "output" then return o end
  end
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

local function ext_of(b) return orbit.runbook.aliases[b.lang] or b.lang end

-- Why `b` can't run, or nil.
local function cannot(b)
  local ext = ext_of(b)
  if b.lang == "output" then return "that's an output block" end
  if ext == "" then return "the block has no language" end
  if ext == "lua" then return nil end
  if b.session then
    if windows then return "sessions need a Unix terminal" end
    if not orbit.runbook.sessions[ext] then
      return "no session for " .. b.lang .. ": add orbit.runbook.sessions." .. ext
    end
  elseif not orbit.runner[ext] then
    return "don't know how to run " .. b.lang .. ": add orbit.runner." .. ext
  end
end

local sessions = {} -- buffer:ext:name -> process buffer id
local seq = 0

local function running(id)
  for _, p in ipairs(orbit.process.list()) do
    if p.buffer == id and p.running then return true end
  end
  return false
end

-- Empties (or makes) the output block under `b`, stopping what still
-- streams into the old one; returns the line where output goes in.
local function output_block(buf, b, lines, starts)
  local text = buf:text()
  local from = starts[b.close + 1] or #text
  local to = from
  local old = output_after(blocks(lines), b)
  if old then
    orbit.command.run("shell.stop_into", { tostring(old.open), tostring(old.close) })
    orbit.process.cancel_captures(old.open, old.close)
    to = starts[old.close + 1] or #text
  end
  local prefix = (not starts[b.close + 1] and text:sub(-1) ~= "\n") and "\n" or ""
  local fence = b.indent .. "~~~"
  buf:edit(from, to, prefix .. fence .. "output\n" .. fence .. "\n")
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

-- Runs `b`; returns what job.finished will name when it's done (nil when
-- it already is).
local function run_block(buf, b)
  local why = cannot(b)
  if why then
    orbit.message(why, "error")
    return nil, why
  end
  local lines, starts = split(buf:text())
  local code = {}
  for n = b.open + 1, b.close - 1 do
    -- the fence's indent isn't part of the code (a block in a list)
    local l = lines[n]:gsub("\r$", "")
    if l:sub(1, #b.indent) == b.indent then l = l:sub(#b.indent + 1) end
    table.insert(code, l)
  end
  code = table.concat(code, "\n") .. "\n"
  local ext = ext_of(b)
  local close = output_block(buf, b, lines, starts)
  local fold = orbit.runbook.fold_over
  if ext == "lua" then
    local _, st = split(buf:text())
    buf:edit(st[close], st[close], run_lua(code))
    return nil
  end
  local tmp, f = temp_file(buf:path(), ext)
  f:write(code)
  f:close()
  if b.session then
    local s = orbit.runbook.sessions[ext]
    local key = buf.id .. ":" .. ext .. ":" .. b.session
    local id = sessions[key]
    if not (id and running(id)) then
      id = orbit.process.open(s.cmd, { focus = false })
      sessions[key] = id
    end
    seq = seq + 1
    local done = "<<orbit-" .. seq .. ">>"
    orbit.process.capture(id, done, close, fold, tmp)
    orbit.process.send(id, s.send(tmp, done))
    return done
  end
  local cmd = orbit.runner[ext]:gsub("{file}", function() return quote(tmp) end)
  orbit.command.run("shell.stream_into", { cmd, tostring(close), tmp, tostring(fold) })
  return cmd
end

orbit.command.define("runbook.run", function()
  local buf = orbit.buffer.current()
  local sel = orbit.view.current():selections()[1]
  local line = buf:offset_to_pos(math.min(sel.anchor, sel.head))
  local b = at_line(blocks((split(buf:text()))), line)
  if not b then return orbit.message("not in a code block", "error") end
  run_block(buf, b)
end, { desc = "run the markdown code block under the cursor" })

-- :runbook-all: the k-th runnable block, then the next once it's done.
-- ponytail: waits on job.finished by command text; two identical blocks
-- in a row may start together.
orbit.command.define("runbook.run_all", function()
  local buf = orbit.buffer.current()
  local k, hook = 0, nil
  local function step()
    while true do
      k = k + 1
      local n, target = 0, nil
      for _, b in ipairs(blocks((split(buf:text())))) do
        if b.lang ~= "output" and not cannot(b) then
          n = n + 1
          if n == k then target = b break end
        end
      end
      if not target then
        if hook then orbit.off(hook) end
        return
      end
      local wait = run_block(buf, target)
      if wait then
        if hook then orbit.off(hook) end
        hook = orbit.on("job.finished", function(ev)
          if ev.command == wait then
            orbit.off(hook)
            hook = nil
            step()
          end
        end)
        return
      end
    end
  end
  step()
end, { desc = "run every code block in this markdown file, from the top, in order" })
