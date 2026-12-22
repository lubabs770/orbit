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
    haiku = {
      format = "anthropic", url = anthropic, model = "claude-haiku-5-5",
      effort = "low", key_env = "ANTHROPIC_API_KEY",
    },
    -- OpenAI-compatible: set a model to use these
    openai = { format = "openai", url = "https://api.openai.com/v1", key_env = "OPENAI_API_KEY" },
    ollama = { format = "openai", url = "http://localhost:11434/v1" },
  },
  use = { edit = "claude", ask = "claude", ghost = "haiku" },
  -- a cursor-only action sends the whole file up to this many lines
  file_lines = 3000,
}

orbit.keymap.set("normal", "<space>i", "ai.edit", { desc = "AI: rewrite selections" })
orbit.keymap.set("select", "<space>i", "ai.edit", { desc = "AI: rewrite selections" })
orbit.keymap.set("normal", "<space>I", "ai.ask", { desc = "AI: ask about this" })
orbit.keymap.set("select", "<space>I", "ai.ask", { desc = "AI: ask about this" })

