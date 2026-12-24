-- Default statusline. Each segment gets the view being drawn and returns
-- a string or { text = ..., style = "theme.scope" }. Add, remove or replace
-- entries in orbit.statusline.left / orbit.statusline.right.
local short = { normal = "NOR", insert = "INS", select = "SEL" }

-- Typing goes to the program in this window.
local function in_terminal(view)
  return orbit.mode.get() == "insert" and view:buffer():kind() == "terminal"
end

local function mode(view)
  local m = orbit.mode.get()
  if in_terminal(view) then return { text = " TRM ", style = "ui.statusline.mode" } end
  return { text = " " .. (short[m] or m:sub(1, 3):upper()) .. " ", style = "ui.statusline.mode" }
end

local function name(view)
  local b = view:buffer()
  return " " .. b:name() .. (b:modified() and " [+]" or "")
end

-- Reads .git/HEAD from the buffer's folder upwards; never runs git.
local function branch(view)
  local path = view:buffer():path()
  if not path then return "" end
  local dir = path:match("^(.*)[/\\]")
  while dir and dir ~= "" do
    local f = io.open(dir .. "/.git/HEAD", "r")
    if f then
      local head = f:read("*l") or ""
      f:close()
      local ref = head:match("^ref: refs/heads/(.+)$")
      return "  " .. (ref or head:sub(1, 7))
    end
    dir = dir:match("^(.*)[/\\]")
  end
  return ""
end

local function position(view)
  if in_terminal(view) then
    return { text = " " .. orbit.option.get("terminal_escape") .. ": normal mode ", style = "ui.statusline.hint" }
  end
  local buf = view:buffer()
  local line, col = buf:offset_to_pos(view:cursor())
  -- column in characters, not bytes
  local before = (buf:line(line) or ""):sub(1, col - 1)
  local chars = 0
  for i = 1, #before do
    local b = before:byte(i)
    if b < 128 or b >= 192 then chars = chars + 1 end -- skip UTF-8 continuation bytes
  end
  return line .. ":" .. (chars + 1) .. " "
end

-- Shown only while the default theme is active: it is ugly on purpose.
local function theme_hint()
  if orbit.option.get("theme") ~= "alfalfa" then return "" end
  return { text = " <space>t: theme preview ", style = "ui.statusline.hint" }
end

orbit.statusline.left = { mode, name, branch }
orbit.statusline.right = { theme_hint, position }
