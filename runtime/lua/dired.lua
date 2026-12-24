-- The file manager (M4): a folder opens as a list of names you edit like
-- text. Change a name to rename it (or move it: sub/name), delete a line
-- to delete the file (to the system trash), add a line to create a file
-- (a name ending in / makes a folder). :w applies, asking first when
-- something would be deleted.
--   <ret>  open the file or folder under the cursor
--   -      go up (from a file: open its folder)
--   (      show or hide the details (permissions, owner, size, dates)
--   <space><space>  preview what's under the cursor (or every selected line)
--
-- Previews use the first previewer in orbit.dired.previewers that is
-- there and works: Quick Look (macOS), GNOME's Sushi (Linux), QuickLook
-- (Windows), then Orbit's own window (anywhere, over SSH too). Reorder,
-- drop or add your own:
--   table.insert(orbit.dired.previewers, 1, { name = "mine",
--     available = function() return orbit.which("mine") ~= nil end,
--     run = function(paths) orbit.exec({ "mine", paths[1] }, { detach = true }) return true end })
-- A previewer may have close(): true if it closed an open preview, which
-- <space><space> does before opening another.
--
-- Details are drawn beside the names, never part of the text, so editing
-- still only renames. Change them in your init.lua:
--   orbit.dired.details = false            -- hidden until (
--   orbit.dired.columns = { "size", "modified" }
--   orbit.dired.columns = { "perms", function(e) return e.link and "link" or "" end }
-- A column is a name below or a function given the orbit.fs.list entry.
-- Built on orbit.adapter: copy it to make your own.


-- needs the editor host (not there when Lua is embedded on its own)
if not orbit.adapter then return end

local function join(dir, name)
  if dir:sub(-1) == "/" or dir:sub(-1) == "\\" then return dir .. name end
  return dir .. "/" .. name
end

local function bare(name) return (name:gsub("[/\\]+$", "")) end

local function parent(path)
  local p = bare(path):match("^(.*)[/\\][^/\\]+$")
  if not p then return path end -- already the top
  if p == "" then return "/" end
  if p:match("^%a:$") then return p .. "\\" end -- C: is a drive's cwd; C:\ its root
  return p
end

local function human(n)
  if not n then return "" end
  if n < 1024 then return tostring(n) end
  for _, u in ipairs({ "K", "M", "G", "T" }) do
    n = n / 1024
    if n < 1024 or u == "T" then
      return (n < 10 and "%.1f%s" or "%.0f%s"):format(n, u)
    end
  end
end

-- ls style: the time within the last six months, else the year
local function when(t)
  if not t then return "" end
  if os.time() - t < 182 * 24 * 3600 and t <= os.time() + 3600 then
    return os.date("%b %e %H:%M", t)
  end
  return os.date("%b %e  %Y", t)
end

local COLUMNS = {
  perms = function(e) return e.mode or "" end,
  owner = function(e) return e.owner or "" end,
  size = function(e) return e.dir and "-" or ("%5s"):format(human(e.size)) end,
  created = function(e) return when(e.created) end,
  modified = function(e) return when(e.modified) end,
}

orbit.dired = orbit.dired or {}
if orbit.dired.details == nil then orbit.dired.details = true end
orbit.dired.columns = orbit.dired.columns or { "perms", "owner", "size", "created", "modified" }

local function details(e)
  local out = {}
  for _, c in ipairs(orbit.dired.columns) do
    local f = type(c) == "function" and c or COLUMNS[c]
    local ok, v = pcall(f or function() return "?" end, e)
    table.insert(out, ok and tostring(v or "") or "!")
  end
  return out
end

orbit.adapter.define("dir", {
  list = function(ctx)
    ctx.title = join(ctx.arg, "")
    ctx.cwd = ctx.arg
    local out = {}
    for _, e in ipairs(orbit.fs.list(ctx.arg)) do
      local name = e.name .. (e.dir and "/" or "")
      if orbit.dired.details then
        table.insert(out, { text = name, details = details(e) })
      else
        table.insert(out, name)
      end
    end
    return out
  end,
  apply = function(ctx, ch)
    local dir = ctx.arg
    -- check every rename first, so one refused name changes nothing
    local leaving = {}
    for _, r in ipairs(ch.renamed) do
      leaving[bare(r.id)] = true
    end
    local taken = {}
    for _, r in ipairs(ch.renamed) do
      local to = bare(r.text)
      -- a.txt -> A.txt on a case-insensitive disk "exists": it's itself
      local itself = to:lower() == bare(r.id):lower()
      if taken[to] or (orbit.fs.exists(join(dir, to)) and not leaving[to] and not itself) then
        return to .. " already exists: nothing was changed"
      end
      taken[to] = true
    end
    for _, r in ipairs(ch.renamed) do
      orbit.fs.rename(join(dir, bare(r.id)), join(dir, bare(r.text)))
    end
    for _, id in ipairs(ch.deleted) do
      orbit.fs.trash(join(dir, bare(id)))
    end
    for _, name in ipairs(ch.added) do
      if name:match("[/\\]$") then
        orbit.fs.mkdir(join(dir, bare(name)))
      else
        orbit.fs.touch(join(dir, name))
      end
    end
  end,
  keys = {
    ["("] = function(ctx)
      -- relisting would need the edits applied first
      if orbit.buffer.current():modified() then
        orbit.message("details: :w or u your edits first")
        return
      end
      orbit.dired.details = not orbit.dired.details
      orbit.adapter.open("dir", ctx.arg, ctx.item and ctx.item.id)
    end,
    ["<ret>"] = function(ctx)
      -- the item as listed: a renamed line opens what's really there
      local path = join(ctx.arg, bare(ctx.item.id))
      if orbit.fs.is_dir(path) then
        orbit.adapter.open("dir", path)
      else
        orbit.command.run("file.open", { path })
      end
    end,
  },
})

orbit.command.define("files.parent", function()
  local cur = orbit.adapter.current()
  if cur and cur.adapter == "dir" then
    if parent(cur.arg) ~= cur.arg then
      local name = bare(cur.arg):match("([^/\\]+)$")
      orbit.adapter.open("dir", parent(cur.arg), name and (name .. "/"))
    end
    return
  end
  local path = orbit.buffer.current():path()
  if path then
    orbit.adapter.open("dir", parent(path), path:match("([^/\\]+)$"))
  else
    orbit.adapter.open("dir", os.getenv("PWD") or ".")
  end
end, { desc = "open the folder of this file (in a folder: go up)" })

orbit.keymap.set("normal", "-", "files.parent", { desc = "folder / up" })

-- ---------------------------------------------------------------- preview

local SSH = os.getenv("SSH_CONNECTION") or os.getenv("SSH_TTY")

local function file_uri(path)
  return "file://" .. (path:gsub("[^%w/%-%._~]", function(c)
    return string.format("%%%02X", c:byte())
  end))
end

local function ql_win()
  local p = (os.getenv("LOCALAPPDATA") or "") .. "\\Programs\\QuickLook\\QuickLook.exe"
  return orbit.fs.exists(p) and p or orbit.which("QuickLook")
end

orbit.dired.previewers = orbit.dired.previewers or {
  { name = "quicklook", -- macOS: Finder's panel; it pages through them all
    available = function() return jit.os == "OSX" and not SSH and orbit.which("qlmanage") end,
    run = function(paths)
      local pid = orbit.exec({ "qlmanage", "-p", unpack(paths) }, { detach = true }).pid
      orbit.dired.quicklook_pid = pid
      -- qlmanage opens behind the terminal: bring it forward, so Space or
      -- Esc there closes it (macOS asks once to let this control System Events)
      orbit.exec({ "osascript", "-e", "delay 0.4", "-e",
        'tell application "System Events" to set frontmost of (first process whose unix id is '
          .. pid .. ") to true" }, { detach = true })
      return true
    end,
    -- the panel it opened, if still open: closed (one at a time)
    close = function()
      local pid = orbit.dired.quicklook_pid
      orbit.dired.quicklook_pid = nil
      return pid ~= nil and orbit.exec({ "kill", tostring(pid) }).code == 0
    end },
  { name = "sushi", -- GNOME: what Files shows on Space; fails if it isn't installed
    available = function()
      return jit.os == "Linux" and not SSH and os.getenv("DBUS_SESSION_BUS_ADDRESS")
        and orbit.which("gdbus")
    end,
    run = function(paths)
      -- ponytail: waits for D-Bus's answer (Sushi answers at once)
      return orbit.exec({ "gdbus", "call", "--session",
        "--dest", "org.gnome.NautilusPreviewer",
        "--object-path", "/org/gnome/NautilusPreviewer",
        "--method", "org.gnome.NautilusPreviewer.ShowFile",
        file_uri(paths[1]), "0", "false" }).code == 0
    end },
  { name = "quicklook-windows", -- the QuickLook app (QL-Win)
    available = function() return jit.os == "Windows" and ql_win() end,
    run = function(paths)
      orbit.exec({ ql_win(), paths[1] }, { detach = true })
      return true
    end },
  { name = "orbit", -- a window in Orbit: works everywhere
    available = function() return true end,
    run = function(paths)
      orbit.command.run("preview.show", { paths[1] })
      return true
    end },
}

orbit.command.define("files.preview", function()
  if orbit.buffer.current():kind() == "preview" then
    orbit.command.run("preview.close")
    return
  end
  -- a preview still open closes instead (as Space does in Finder)
  for _, pv in ipairs(orbit.dired.previewers) do
    if pv.close then
      local ok, closed = pcall(pv.close)
      if ok and closed then return end
    end
  end
  local cur = orbit.adapter.current()
  if not (cur and cur.adapter == "dir") then
    orbit.message("preview: works in a folder listing (- opens one)", "error")
    return
  end
  local paths = {}
  for _, it in ipairs(cur.items) do
    local p = join(cur.arg, bare(it.id))
    if orbit.fs.exists(p) then paths[#paths + 1] = p end
  end
  if #paths == 0 then
    orbit.message("preview: nothing there (:w new names first)", "error")
    return
  end
  for _, pv in ipairs(orbit.dired.previewers) do
    local ok, there = pcall(pv.available)
    if ok and there then
      local ran, shown = pcall(pv.run, paths)
      if ran and shown then return end
    end
  end
  orbit.message("preview: no previewer worked", "error")
end, { desc = "preview the file under the cursor, as Finder's Space does" })

for _, mode in ipairs({ "normal", "select" }) do
  orbit.keymap.set(mode, "<space><space>", "files.preview", { desc = "preview" })
end
