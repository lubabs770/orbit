# M5 spec: AI

Status: **decided** (see the decision log). The sections below are the
original proposal, kept for the reasoning; where the log differs, the log
wins.

## Decision log

Sam approved on the plan card on **2026-12-22**: all as recommended,
except decision 6.

| # | Decision | Final |
| --- | --- | --- |
| 0 | Shape | Three PRs in order: **M5a** providers, keys, `<space>i`; **M5b** ghost text and virtual text; **M5c** ACP agent buffers. |
| 1 | HTTP | `curl` through the jobs engine; keys on stdin, never in argv. |
| 2 | Providers | Anthropic Messages and OpenAI-compatible formats, in `orbit.ai.providers`. |
| 3 | Keys | Environment variables, `key_cmd`, or the `ant auth login` sign-in; never stored. |
| 4 | Models | `claude-opus-5-5` at effort `low` for actions; `claude-haiku-5-5` for ghost text. |
| 5 | `<space>i` | Instruction prompt; each selection rewritten in place in parallel; one undo step; `:ai`, `<space>I` / `:ai-ask`. |
| 6 | Context | **Changed by Sam: a real selection sends only that selection** (with the instruction, language and path). With only a cursor, the whole file goes (up to 3000 lines, else 200 lines around the cursor), cached across cursors. |
| 7 | Ghost text when | Off by default; when on, after 300 ms idle in insert; `Tab` accepts; `<A-\>` asks once. |
| 8 | Ghost text how | Prefix/suffix prompt for Anthropic and OpenAI, native `suffix` for Ollama; virtual text in core. |
| 9 | Agents | ACP client; markdown conversation buffer; tool calls folded; plan as a checklist. |
| 10 | Which agents | `orbit.agents` table (Claude Code via its ACP adapter, Gemini, any ACP agent); never installed by Orbit; `<space>c`. |
| 11 | Agent files | Orbit serves `fs/read_text_file` / `fs/write_text_file` through buffers; writes saved, asks if you have unsaved edits. |
| 12 | Permissions | Asked in the prompt line; "always" per session; `agent.permission` event. |
| 13 | MCP | Agents get `orbit mcp` for this instance by default. |
| 14 | Visibility | Statusline spinner and an `*ai-log*` buffer with tokens and estimated cost. |

M5 in the roadmap (design spec, section 3): agent buffers (ACP), ghost-text
completion, AI as a selection → action, and provider config. Two AI pieces
already exist: the MCP server (M3) and the state socket plus `orbit ctl`
(M1).

The facts below about the Anthropic API and the Agent Client Protocol (ACP)
were checked against current docs on 2026-12-22.

## 0. Shape

| Option | Shape |
| --- | --- |
| A. One PR | Too big. The three parts barely touch each other. |
| **B. Three PRs in order** | **M5a**: providers, keys and `<space>i` (AI on selections). **M5b**: ghost text, which needs a new core primitive, virtual text. **M5c**: agent buffers over ACP. |

**Recommend B.** M5b uses M5a's providers. M5c doesn't depend on either,
but it is the biggest part, so it goes last.

## 1. How Orbit makes HTTP requests

| Option | Notes |
| --- | --- |
| **A. `curl`, through the M2 jobs engine** | No new crates. curl ships with macOS, Linux distributions and Windows 10 and later. `curl -N` streams server-sent events line by line into the code that already streams shell output. Keys go in on stdin (`curl -K -`), never on the command line, where `ps` would show them. |
| B. The official Rust SDK (`anthropic` crate) | Typed and maintained, but async only, so it brings tokio and an HTTP stack. It covers Anthropic only, and it needs Rust 1.94.1 (Orbit's minimum is 1.90). |
| C. `ureq` plus rustls | A blocking HTTP client, about 20 to 30 crates. One client for every provider. |

**Recommend A.** It keeps the dependency tree lean and treats all providers
the same way. If curl is missing, `orbit --health` says so.

## 2. Which providers

| Option | Notes |
| --- | --- |
| **A. Two wire formats: Anthropic Messages, and OpenAI-compatible** | The OpenAI format covers OpenAI, Ollama, LM Studio, OpenRouter and llama.cpp's server. Providers are a Lua table: `orbit.ai.providers.local = { format = "openai", url = "http://localhost:11434/v1", model = "qwen2.5-coder" }`. |
| B. Anthropic only | Less code, but no local models. |
| C. Each provider as a Lua plugin | The most flexible, but every plugin would redo streaming and error handling. |

**Recommend A.** The spec names Anthropic, OpenAI and Ollama, and A covers
all three with two formats.

## 3. API keys

| Option | Notes |
| --- | --- |
| **A. Environment variables, a `key_cmd`, or the `ant` sign-in** | `ANTHROPIC_API_KEY` and `OPENAI_API_KEY` work as-is. Or set `key_cmd = "security find-generic-password -w -s anthropic"` (or `pass ...`, `op read ...`), and Orbit runs it when it needs the key. For Anthropic with no key set, Orbit uses the `ant auth login` sign-in if you have one (`ant auth print-credentials --access-token`). |
| B. Keys in a config file | Simple, but keys end up in dotfile repos. |

**Recommend A.** Orbit never writes a key to disk or into a log.

## 4. Default models

| Use | Recommended | Alternatives |
| --- | --- | --- |
| `<space>i` actions | **`claude-opus-5-5`** at effort `low` ($4 / $20 per million tokens in / out) | `claude-sonnet-5-5` ($2 / $10), or any provider's model |
| Ghost text | **`claude-haiku-5-5`** ($0.10 / $0.50), fast and cheap enough to run on every pause | A local Ollama model (free, private, slower on a laptop) |

Thinking can't be turned off on Opus 5.5, so effort is the speed knob;
`low` keeps actions quick. Both defaults are one line in `init.lua` to
change.

## 5. `<space>i`: AI on selections

| Option | Notes |
| --- | --- |
| **A. Type an instruction; each selection is rewritten in place** | `<space>i` asks for an instruction ("add error handling"). Every selection goes out in parallel, and each reply streams in over its selection, like `\|` from M2. The whole edit is one undo step, so `u` rejects it. `Alt-p` in the prompt brings back earlier instructions. |
| B. A diff to accept or reject | Safer for large edits, but a second step every time. |
| C. The reply in a side buffer | Good for questions, but awkward for edits. |

**Recommend A.** Also `:ai <instruction>` for scripts, and `:ai-ask`
(`<space>I`) for a question about the selection, answered in a side buffer.
That gives C for when you want an answer, not an edit.

## 6. What context goes with an action

| Option | Notes |
| --- | --- |
| A. Only the selection | The cheapest, but the model doesn't know the names around it. |
| **B. The whole file (up to 3000 lines), plus the language and path** | Much better edits. The file goes first and is marked for prompt caching, so parallel cursors share it: one cursor pays for the file, the rest mostly read it from the cache. For a longer file, 200 lines around each selection. |
| C. Files from the whole project | A job for agents (section 9), not quick actions. |

**Recommend B.** The 3000-line cap is a Lua option.

## 7. Ghost text: when it appears

| Option | Notes |
| --- | --- |
| **A. Off by default. When on, it appears after 300 ms of no typing in insert mode** | It sends code without you pressing a key, so you opt in: `orbit.option.set("ghost_text", true)`, or only for some languages. `Tab` accepts it (otherwise `Tab` inserts a tab as usual), and typing dismisses or narrows it. |
| B. On by default | Convenient, but your code leaves the machine before you've agreed to that. |
| C. Only on a key (`<A-\>`) | Private and cheap, but a key per suggestion. |

**Recommend A**, with C's key as well, so you can ask for one suggestion
while ghost text is off.

## 8. Ghost text: how it's asked for, and how it's drawn

The Anthropic API has no fill-in-the-middle endpoint in the docs I checked.
Ollama's native API takes a `suffix` for models trained on it.

| Option | Notes |
| --- | --- |
| **A. Per provider** | Anthropic and OpenAI: a prompt holding the text before the cursor and the text after it (about 100 lines each way), asking only for what goes at the cursor. Ollama: its native `suffix`. |
| B. The prompt form everywhere | Simpler, but local code models do worse without their native format. |

Drawing needs **virtual text**: dimmed text shown in the buffer that isn't
part of it, so it never reaches undo, saves or `:w`. It goes in the core and
the renderer, and later serves inlay hints and inline blame.

**Recommend A**, and virtual text as a general core feature.

## 9. Agent buffers

| Option | Notes |
| --- | --- |
| **A. An ACP client; the conversation is a markdown buffer** | ACP is JSON-RPC over stdio between an editor and an agent. `:agent claude` starts one. You type at the bottom, as in a process buffer (M4a), and the agent's reply streams in above. Tool calls show up as folded blocks (M4c folds) with their status, and the agent's plan as a checklist. It is plain text you can search and yank from. |
| B. Run the agent's own terminal UI in a process buffer | Doesn't work: Claude Code is a full-screen program, and M4's process buffers show plain text, not a terminal screen. |
| C. Only MCP (what exists now) | The agent drives Orbit from outside. You still switch windows. |

**Recommend A.**

## 10. Which agents

| Option | Notes |
| --- | --- |
| **A. A Lua table of ACP commands** | `orbit.agents.claude` (Claude Code through its ACP adapter) and `orbit.agents.gemini` (`gemini --experimental-acp`), and you can add any ACP agent. As with language servers, Orbit never installs them; `orbit --health` shows the install commands. |
| B. Claude Code only | Less to test, but it locks out the rest. |

**Recommend A.** `<space>c` opens the agent buffer for the current folder,
or starts one.

## 11. Files the agent reads and writes

ACP lets the editor answer the agent's file reads and writes
(`fs/read_text_file`, `fs/write_text_file`).

| Option | Notes |
| --- | --- |
| **A. Orbit answers them** | The agent reads what's in your buffers, unsaved edits included. A write goes into the buffer as one undo step and is saved, so the agent's tests see it. If you have unsaved edits in that buffer, Orbit asks first. |
| B. The agent writes to disk itself | Orbit would need to notice changed files and reload them, which it doesn't do yet. Your unsaved edits and the agent's could clash. |

**Recommend A.** The agent's shell commands (the ACP terminal capability)
stay out of M5: the agent runs its own commands.

## 12. Permission requests

ACP agents ask before risky tool calls, offering allow once, allow always,
reject once and reject always.

| Option | Notes |
| --- | --- |
| **A. Ask in the prompt line** | `agent wants to: run cargo test  (a)llow once, (A)lways, (r)eject`. "Always" lasts for that agent session. |
| B. A Lua policy that answers for you | `orbit.agent.allow = { read = true }` and similar. Handy, but easy to get wrong. |

**Recommend A**, plus an `agent.permission` event, so B can be written in
Lua later.

## 13. Give agents Orbit's own MCP server

| Option | Notes |
| --- | --- |
| **A. Yes, by default** | When Orbit starts an agent session it passes `orbit mcp` (M3) as an MCP server pointed at this instance. The agent can then see your selections and diagnostics, open files in your editor and run Orbit commands. |
| B. Off | The agent sees only files. |

**Recommend A.** This is the "agent-native" idea from the vision: the agent
uses the same commands you do.

## 14. Seeing what's sent and what it costs

| Option | Notes |
| --- | --- |
| **A. A spinner while a request runs, and an `*ai-log*` buffer** | The statusline shows when something is in flight. `:ai-log` lists every request: provider, model, tokens in and out, the estimated cost, and the exact text sent. Prices are a Lua table you can update. |
| B. Nothing | Lean, but you can't see where your money or your code went. |

**Recommend A.**

## Left out of M5

- A plain chat buffer with no agent: agent buffers cover it.
- Agents running commands in Orbit's process buffers (the ACP terminal
  capability): later.
- Embeddings and semantic search over the project.

## Summary of recommendations

0. Three PRs: providers and `<space>i` (M5a), ghost text (M5b), agents (M5c).
1. HTTP through `curl` and the jobs engine: no new crates.
2. Two formats: Anthropic Messages and OpenAI-compatible (OpenAI, Ollama and others).
3. Keys from environment variables, a `key_cmd` or the `ant` sign-in; never stored.
4. `claude-opus-5-5` (effort low) for actions, `claude-haiku-5-5` for ghost text.
5. `<space>i` rewrites each selection in parallel, one undo step; `<space>I` asks a question.
6. The whole file (up to 3000 lines) goes with an action, cached across cursors.
7. Ghost text is off by default; when on, after 300 ms idle; `Tab` accepts it.
8. Fill-in-the-middle per provider; virtual text becomes a core feature.
9. Agent buffers over ACP: a markdown conversation, tool calls folded.
10. Agents are a Lua table (Claude Code, Gemini, any ACP agent); never installed by Orbit.
11. Orbit serves the agent's file reads and writes through your buffers.
12. Permission requests are asked in the prompt line.
13. Agents get Orbit's MCP server by default.
14. A statusline spinner and an `*ai-log*` buffer with tokens and cost.

New dependencies: none (curl at runtime). New core primitive: virtual text
(8).
