-- AI (M5). Providers and which one each feature uses. Change any of it in
-- your init.lua, e.g.
--   orbit.ai.use.edit = "sonnet"
--   orbit.ai.providers.ollama.model = "qwen2.5-coder:7b"
--   orbit.ai.use.edit = "ollama"
--
-- Keys: key_cmd's output (e.g. "security find-generic-password -w -s
-- anthropic"), else the key_env variable, else for Anthropic the
-- `ant auth login` sign-in. Orbit never stores a key.
--
-- <space>i  rewrite each selection by an instruction; with only a cursor,
--           insert there (the whole file goes along as context)
-- <space>I  ask about the selection (or the file); the answer goes in *ai*
-- :ai-log   every request sent, with tokens

local anthropic = "https://api.anthropic.com/v1/messages"

orbit.ai = {
  providers = {
    claude = {
      format = "anthropic", url = anthropic, model = "claude-opus-5-5",
      effort = "low", key_env = "ANTHROPIC_API_KEY", fallbacks = "default",
    },
    sonnet = {
      format = "anthropic", url = anthropic, model = "claude-sonnet-5-5",
      effort = "low", key_env = "ANTHROPIC_API_KEY", fallbacks = "default",
    },
    -- ghost text: small and fast; thinking off (Haiku allows it at low effort)
    haiku = {
      format = "anthropic", url = anthropic, model = "claude-haiku-5-5",
      effort = "low", thinking = "disabled", max_tokens = 128, key_env = "ANTHROPIC_API_KEY",
    },
    -- OpenAI-compatible: set a model to use these
    openai = { format = "openai", url = "https://api.openai.com/v1", key_env = "OPENAI_API_KEY" },
    -- Ollama: ghost text uses its native fill-in-the-middle (pick a code
    -- model with FIM, e.g. qwen2.5-coder); the rest its OpenAI-compatible API
    ollama = { format = "ollama", url = "http://localhost:11434", max_tokens = 128 },
  },
  use = { edit = "claude", ask = "claude", ghost = "haiku" },
  -- a cursor-only action sends the whole file up to this many lines
  file_lines = 3000,
  -- ghost text: suggestions while you type in insert mode, after a pause.
  -- Off by default: when on, code goes out without you pressing a key.
  -- <A-\> asks once even when off; Tab takes a suggestion.
  ghost = false,
  ghost_delay_ms = 300,
  -- dollars per million tokens { in, out, cache read }, for the estimate
  -- in *ai-log*. Estimates only: check the providers' current prices.
  prices = {
    ["claude-opus-5-5"] = { 4, 20, 0.20 },
    ["claude-sonnet-5-5"] = { 2, 10, 0.10 },
    ["claude-haiku-5-5"] = { 0.10, 0.50, 0.01 },
  },
}

-- statusline: shown while AI requests are out
if orbit.ai_pending and orbit.statusline then
  table.insert(orbit.statusline.right, 1, function()
    local n = orbit.ai_pending()
    if n == 0 then return "" end
    return { text = " ⋯ ai" .. (n > 1 and (" " .. n) or "") .. " ", style = "ui.statusline.hint" }
  end)
end

orbit.keymap.set("normal", "<space>i", "ai.edit", { desc = "AI: rewrite selections" })
orbit.keymap.set("select", "<space>i", "ai.edit", { desc = "AI: rewrite selections" })
orbit.keymap.set("normal", "<space>I", "ai.ask", { desc = "AI: ask about this" })
orbit.keymap.set("select", "<space>I", "ai.ask", { desc = "AI: ask about this" })
orbit.keymap.set("insert", "<A-\\>", "ai.ghost", { desc = "AI: suggest here" })
