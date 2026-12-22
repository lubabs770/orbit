-- surround.lua: Helix-style pairs on `m`, at every selection at once.
--   ms(  add a pair around each selection     md(  delete the nearest pair
--   mr([ replace one pair with another        mi( / ma(  select inside / around
--   mm   jump to the matching bracket
-- Any of ( ) [ ] { } < > " ' ` names a pair; an opener or closer both work.

local surround = {}

local pairs_ = {
  ["("] = { "(", ")" }, [")"] = { "(", ")" },
  ["["] = { "[", "]" }, ["]"] = { "[", "]" },
  ["{"] = { "{", "}" }, ["}"] = { "{", "}" },
  ["<"] = { "<", ">" }, [">"] = { "<", ">" },
  ['"'] = { '"', '"' }, ["'"] = { "'", "'" }, ["`"] = { "`", "`" },
}
surround.pairs = pairs_

local function pair_of(ch)
  return pairs_[ch] or { ch, ch }
end

-- The nearest pair (o, c) enclosing [from, to): 0-based offsets of the
-- opener and closer, or nil.
function surround.find(text, from, to, o, c)
  local n = #text
  local function ch(i) return text:sub(i + 1, i + 1) end
  local last = math.max(to - 1, from)
  if o == c then
    -- quotes don't nest: count them on the line to tell openers from
    -- closers (an odd count before `from` means we're inside a string)
    local line_start = 0
    for i = from - 1, 0, -1 do if ch(i) == "\n" then line_start = i + 1 break end end
    local count = 0
    for i = line_start, from - 1 do if ch(i) == o then count = count + 1 end end
    local a
    if count % 2 == 1 then
      for i = from - 1, line_start, -1 do if ch(i) == o then a = i break end end
      -- a cursor on the closing quote: that's the pair
      if ch(from) == o then return a, from end
    elseif ch(from) == o then
      a = from
    else
      return nil
    end
    for i = math.max(a + 1, last), n - 1 do
      local x = ch(i)
      if x == "\n" then return nil end
      if x == c then return a, i end
    end
    return nil
  end
  -- a cursor on the closer belongs to that pair
  local start = from
  if ch(from) == c then start = from - 1 end
  local depth = 0
  local i = start
  while i >= 0 do
    local x = ch(i)
    if x == c and i ~= from then
      depth = depth + 1
    elseif x == o then
      if depth == 0 then
        local d, b = 0, nil
        for j = i + 1, n - 1 do
          local y = ch(j)
          if y == o then d = d + 1
          elseif y == c then
            if d == 0 then b = j break end
            d = d - 1
          end
        end
        if b and b >= last then return i, b end
      else
        depth = depth - 1
      end
    end
    i = i - 1
  end
  return nil
end

local function each_pair(ch, f, edit_only)
  local view = orbit.view.current()
  local buf = view:buffer()
  local text = buf:text()
  local p = pair_of(ch)
  local out, seen = {}, {}
  for _, r in ipairs(view:selections()) do
    local from, to = math.min(r.anchor, r.head), math.max(r.anchor, r.head)
    local a, b = surround.find(text, from, to, p[1], p[2])
    -- two cursors inside one pair change it once
    if a and seen[a] and edit_only then a, b = nil, nil end
    if a then seen[a] = true end
    f(r, a, b, out)
  end
  return view, buf, out
end

orbit.command.define("surround.add", function(ctx)
  local ch = ctx.args[1]
  if not ch then return orbit.command.await_char("surround.add") end
  local p = pair_of(ch)
  local view = orbit.view.current()
  local edits = {}
  for _, r in ipairs(view:selections()) do
    local from, to = math.min(r.anchor, r.head), math.max(r.anchor, r.head)
    table.insert(edits, { from, from, p[1] })
    table.insert(edits, { to, to, p[2] })
  end
  view:buffer():edit(edits)
end, { desc = "surround each selection with a pair" })

orbit.command.define("surround.delete", function(ctx)
  local ch = ctx.args[1]
  if not ch then return orbit.command.await_char("surround.delete") end
  local _, buf, edits = each_pair(ch, function(_, a, b, out)
    if a then
      table.insert(out, { a, a + 1, "" })
      table.insert(out, { b, b + 1, "" })
    end
  end, true)
  if #edits == 0 then return orbit.message("no surrounding " .. ch, "error") end
  buf:edit(edits)
end, { desc = "delete the nearest pair" })

local replace_from
orbit.command.define("surround.replace", function(ctx)
  local ch = ctx.args[1]
  if not ch then return orbit.command.await_char("surround.replace") end
  replace_from = ch
  orbit.command.await_char("surround.replace_with")
end, { desc = "replace the nearest pair with another" })

orbit.command.define("surround.replace_with", function(ctx)
  local ch, from = ctx.args[1], replace_from
  replace_from = nil
  if not ch or not from then return end
  local q = pair_of(ch)
  local _, buf, edits = each_pair(from, function(_, a, b, out)
    if a then
      table.insert(out, { a, a + 1, q[1] })
      table.insert(out, { b, b + 1, q[2] })
    end
  end, true)
  if #edits == 0 then return orbit.message("no surrounding " .. from, "error") end
  buf:edit(edits)
end, { desc = "the new pair for surround.replace" })

local function select_pair(name, inside)
  orbit.command.define(name, function(ctx)
    local ch = ctx.args[1]
    if not ch then return orbit.command.await_char(name) end
    local view, _, sels = each_pair(ch, function(r, a, b, out)
      if not a then
        table.insert(out, r)
      elseif inside then
        table.insert(out, { anchor = a + 1, head = b })
      else
        table.insert(out, { anchor = a, head = b + 1 })
      end
    end)
    view:set_selections(sels, view:primary())
  end, { desc = inside and "select inside a pair" or "select around a pair" })
end
select_pair("surround.select_inside", true)
select_pair("surround.select_around", false)

orbit.command.define("surround.match", function()
  local view = orbit.view.current()
  local text = view:buffer():text()
  local sels = {}
  for _, r in ipairs(view:selections()) do
    -- the cursor's character starts at the last char boundary before head
    local c = r.head
    if r.head > r.anchor then
      c = r.head - 1
      -- step back over UTF-8 continuation bytes (LuaJIT has no utf8 lib)
      while c > 0 and text:byte(c + 1) >= 0x80 and text:byte(c + 1) < 0xC0 do c = c - 1 end
    end
    local p = pairs_[text:sub(c + 1, c + 1)]
    local a, b
    if p and p[1] ~= p[2] then a, b = surround.find(text, c, c + 1, p[1], p[2]) end
    if a then
      local target = (c == a) and b or a
      table.insert(sels, { anchor = target, head = target + 1 })
    else
      table.insert(sels, r) -- not on a bracket: stay
    end
  end
  view:set_selections(sels, view:primary())
end, { desc = "jump to the matching bracket" })

orbit.keymap.group("normal", "m", "match / surround")
orbit.keymap.set("normal", "mm", "surround.match")
orbit.keymap.set("normal", "ms", "surround.add")
orbit.keymap.set("normal", "md", "surround.delete")
orbit.keymap.set("normal", "mr", "surround.replace")
orbit.keymap.set("normal", "mi", "surround.select_inside")
orbit.keymap.set("normal", "ma", "surround.select_around")
for _, k in ipairs({ "mm", "ms", "mi", "ma" }) do
  orbit.keymap.set("select", k, ({ mm = "surround.match", ms = "surround.add",
    mi = "surround.select_inside", ma = "surround.select_around" })[k])
end

return surround
