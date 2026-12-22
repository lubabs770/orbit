-- Git tags as an editable listing, built on orbit.adapter (see
-- runtime/lua/branches.lua for the built-in branches one).
--   :tags   list this repository's tags
-- Rename a line to rename the tag, delete a line to delete it, add a line
-- to tag HEAD. :w applies.
-- Copy this file into ~/.config/orbit/lua/ and require it from init.lua.

local function git(dir, ...)
  local r = orbit.exec({ "git", "-C", dir, ... })
  if r.code ~= 0 then error((r.stderr:gsub("%s+$", "")), 0) end
  return r.stdout
end

orbit.adapter.define("git-tag", {
  list = function(ctx)
    ctx.title = "*tags* " .. ctx.arg
    ctx.cwd = ctx.arg
    local out = {}
    for name in git(ctx.arg, "tag", "--list"):gmatch("[^\n]+") do
      table.insert(out, name)
    end
    return out
  end,
  apply = function(ctx, ch)
    for _, r in ipairs(ch.renamed) do
      git(ctx.arg, "tag", r.text, r.id) -- new name on the same commit
      git(ctx.arg, "tag", "-d", r.id)
    end
    for _, id in ipairs(ch.deleted) do git(ctx.arg, "tag", "-d", id) end
    for _, name in ipairs(ch.added) do git(ctx.arg, "tag", name) end
  end,
})

orbit.command.define("git.tags", function()
  local path = orbit.buffer.current():path()
  local dir = path and path:match("^(.*)[/\\]") or os.getenv("PWD") or "."
  local cur = orbit.adapter.current()
  if cur then dir = cur.arg end
  orbit.adapter.open("git-tag", (git(dir, "rev-parse", "--show-toplevel"):gsub("%s+$", "")))
end, { desc = "git tags as an editable list" })
