-- word-count.lua: a statusline segment with the buffer's word count, and
-- :words for words, lines and bytes. The count is cached per buffer and
-- recomputed only after an edit.
-- Install: copy into ~/.config/orbit/lua/ and `require("word-count")`.

local cache = {}   -- buffer id -> word count

local function count(buf)
  local n = cache[buf.id]
  if not n then
    n = 0
    for _ in buf:text():gmatch("%S+") do n = n + 1 end
    cache[buf.id] = n
  end
  return n
end

orbit.on("buffer.changed", function(ev) cache[ev.buffer.id] = nil end)

table.insert(orbit.statusline.right, 1, function(view)
  return { text = count(view:buffer()) .. "w ", style = "ui.statusline.inactive" }
end)

orbit.command.define("words", function()
  local buf = orbit.buffer.current()
  orbit.message(("%d words, %d lines, %d bytes"):format(count(buf), buf:line_count(), buf:len()))
end, { desc = "count words, lines and bytes" })
