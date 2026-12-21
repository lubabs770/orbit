-- surround.lua: wrap every selection in a pair, at every cursor at once.
--   <space>s(  <space>s[  <space>s{  <space>s<  <space>s"  <space>s'  <space>s`
--   <space>sd  deletes the characters just outside each selection
-- Install: copy into ~/.config/orbit/lua/ and add `require("surround")`
-- to init.lua.

local pairs_ = {
  ["("] = { "(", ")" }, ["["] = { "[", "]" }, ["{"] = { "{", "}" },
  ["<lt>"] = { "<", ">" }, ['"'] = { '"', '"' }, ["'"] = { "'", "'" },
  ["`"] = { "`", "`" },
}

local function wrap(open, close)
  local view = orbit.view.current()
  local buf = view:buffer()
  local edits = {}
  for _, r in ipairs(view:selections()) do
    local from, to = math.min(r.anchor, r.head), math.max(r.anchor, r.head)
    table.insert(edits, { from, from, open })
    table.insert(edits, { to, to, close })
  end
  -- offsets are all in the original text: one batch, one undo step
  buf:edit(edits)
end

local function unwrap()
  local view = orbit.view.current()
  local buf = view:buffer()
  local edits = {}
  for _, r in ipairs(view:selections()) do
    local from, to = math.min(r.anchor, r.head), math.max(r.anchor, r.head)
    if from > 0 and to < buf:len() then
      table.insert(edits, { from - 1, from, "" })
      table.insert(edits, { to, to + 1, "" })
    end
  end
  buf:edit(edits)
end

orbit.keymap.group("normal", "<space>s", "surround")
for key, p in pairs(pairs_) do
  orbit.command.define("surround." .. p[1], function() wrap(p[1], p[2]) end,
    { desc = "surround with " .. p[1] .. p[2] })
  orbit.keymap.set("normal", "<space>s" .. key, "surround." .. p[1])
end
orbit.command.define("surround.delete", unwrap, { desc = "delete surrounding pair" })
orbit.keymap.set("normal", "<space>sd", "surround.delete")
