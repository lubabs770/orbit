-- Agents (M5c): coding agents that speak ACP, in a markdown buffer.
-- Orbit never installs them; `orbit --health` shows what's missing.
--
-- <space>c      open the agent buffer for this folder (the default agent)
-- :agent NAME   start another one
-- In the buffer: type after `## you`, Enter sends, Ctrl-C stops the turn.
-- Permission requests are asked in the prompt line: a, A, r or R.
--
-- Add any ACP agent: orbit.agents.mine = { cmd = { "my-agent", "--acp" } }

orbit.agents = {
  default = "claude",
  -- hand agents Orbit's own MCP server (your selections, diagnostics,
  -- the commands you use)
  mcp = true,
  claude = {
    cmd = { "claude-agent-acp" },
    install = "npm install -g @zed-industries/claude-agent-acp",
  },
  gemini = {
    cmd = { "gemini", "--experimental-acp" },
    install = "npm install -g @google/gemini-cli",
  },
}

orbit.keymap.set("normal", "<space>c", "agent.open", { desc = "agent for this folder" })
