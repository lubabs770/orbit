-- Git branches as an editable listing (M4): :branches lists them; rename a
-- line to rename the branch, delete a line to delete it (git branch -d:
-- only merged branches), add a line to create one at HEAD. :w applies.
--   <ret>  switch to the branch under the cursor

local function git(dir, ...)
  local r = orbit.exec({ "git", "-C", dir, ... })
  if r.code ~= 0 then error((r.stderr:gsub("%s+$", "")), 0) end
  return r.stdout
end

local function refresh(ctx) orbit.adapter.open("git-branch", ctx.arg) end

orbit.adapter.define("git-branch", {
  list = function(ctx)
    local head = git(ctx.arg, "branch", "--show-current"):gsub("%s+$", "")
    ctx.title = "*branches* " .. ctx.arg .. (head ~= "" and (" (on " .. head .. ")") or "")
    ctx.cwd = ctx.arg
    local out = {}
    for name in git(ctx.arg, "for-each-ref", "--format=%(refname:short)", "refs/heads"):gmatch("[^\n]+") do
      table.insert(out, name)
    end
    return out
  end,
  apply = function(ctx, ch)
    local errors = {}
    local function try(...)
      local ok, err = pcall(git, ctx.arg, ...)
      if not ok then table.insert(errors, err) end
    end
    for _, r in ipairs(ch.renamed) do try("branch", "-m", r.id, r.text) end
    for _, id in ipairs(ch.deleted) do try("branch", "-d", id) end
    for _, name in ipairs(ch.added) do try("branch", name) end
    if #errors > 0 then
      error(table.concat(errors, "; ") .. " (git branch -D <name> deletes an unmerged branch)", 0)
    end
  end,
  keys = {
    ["<ret>"] = function(ctx)
      git(ctx.arg, "switch", ctx.item.id)
      orbit.message("on " .. ctx.item.id)
      refresh(ctx)
    end,
  },
})

orbit.command.define("git.branches", function()
  local path = orbit.buffer.current():path()
  local dir = path and path:match("^(.*)[/\\]") or os.getenv("PWD") or "."
  local cur = orbit.adapter.current()
  if cur and cur.adapter == "dir" then dir = cur.arg end
  local root = git(dir, "rev-parse", "--show-toplevel"):gsub("%s+$", "")
  orbit.adapter.open("git-branch", root)
end, { desc = "git branches as an editable list" })
