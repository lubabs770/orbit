-- The file manager (M4): a folder opens as a list of names you edit like
-- text. Change a name to rename it (or move it: sub/name), delete a line
-- to delete the file (to the system trash), add a line to create a file
-- (a name ending in / makes a folder). :w applies, asking first when
-- something would be deleted.
--   <ret>  open the file or folder under the cursor
--   -      go up (from a file: open its folder)
--   (      show or hide the details (permissions, owner, size, dates)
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
