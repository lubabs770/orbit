-- trim-whitespace.lua: strip trailing spaces and tabs from every line.
--   :trim          trim the current buffer (one undo step)
--   trim on save   require("trim-whitespace").on_save = true
-- Install: copy into ~/.config/orbit/lua/ and `require("trim-whitespace")`.

local M = { on_save = false }

function M.trim(buf)
  buf = buf or orbit.buffer.current()
  local edits = {}
  for n = 1, buf:line_count() do
    local line = buf:line(n)
    local s = line:find("[ \t]+$")
    if s then
      local start = buf:pos_to_offset(n, 1)
      table.insert(edits, { start + s - 1, start + #line, "" })
    end
  end
  if #edits > 0 then
    buf:edit(edits)
  end
  return #edits
end

orbit.command.define("trim", function()
  local n = M.trim()
  orbit.message(n == 0 and "nothing to trim" or ("trimmed " .. n .. " line(s)"))
end, { desc = "trim trailing whitespace" })

-- Trims after a save and saves again, so the file on disk is clean too.
local saving = false
orbit.on("buffer.saved", function(ev)
  if M.on_save and not saving and M.trim(ev.buffer) > 0 then
    saving = true
    orbit.defer(function()
      orbit.command.run("file.save")
      saving = false
    end)
  end
end)

return M
