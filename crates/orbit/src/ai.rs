//! M5a: AI on selections. `<space>i` rewrites each selection (or inserts
//! at each cursor) by an instruction; `<space>I` asks a question and
//! answers in `*ai*`. Requests go through `curl` on the jobs engine (no
//! HTTP crate): the key and body are written to curl's stdin as a config
//! file, never put on its command line. Providers are the Lua table
//! `orbit.ai.providers` (runtime/lua/ai.lua); two wire formats exist:
//! Anthropic Messages and OpenAI-compatible chat completions.

use mlua::Table;
use orbit_core::Editor;
use orbit_lua::Runtime;
use serde_json::{json, Value};

use crate::jobs::shell_command;

/// A provider, as read from `orbit.ai.providers[name]`.
#[derive(Debug, Clone, Default)]
pub struct Provider {
    pub name: String,
    /// `"anthropic"` or `"openai"`.
    pub format: String,
    pub url: String,
    pub model: String,
    pub effort: Option<String>,
    pub max_tokens: u32,
    pub key_env: Option<String>,
    pub key_cmd: Option<String>,
    /// Anthropic server-side refusal fallback (`"default"`).
    pub fallbacks: Option<String>,
    /// Anthropic `thinking.type`, e.g. `"disabled"` for fast ghost text.
    pub thinking: Option<String>,
}

/// What a request is for.
pub enum Task<'a> {
    /// Rewrite `selection` by `instruction`.
    Rewrite { selection: &'a str },
    /// Insert at the cursor: `file` is the context, `line` the cursor's
    /// line with `<<CURSOR>>` marking the spot.
    Insert {
        file: &'a str,
        line: &'a str,
        line_no: usize,
    },
    /// Answer a question about `context` (a selection or the file).
    Ask { context: &'a str },
    /// Complete the text between `prefix` and `suffix` (ghost text).
    Ghost { prefix: &'a str, suffix: &'a str },
}

pub struct Request<'a> {
    pub instruction: &'a str,
    pub path: &'a str,
    pub language: &'a str,
    pub task: Task<'a>,
}

const EDIT_SYSTEM: &str = "You edit code inside a text editor. Reply with only the new text, \
exactly as it should appear in the file: no explanation, no markdown code fences.";
const GHOST_SYSTEM: &str = "You are a code completion engine. Reply with only the text that \
goes at <CURSOR>: usually the rest of the line, at most a few lines. No explanation, no code \
fences, nothing repeated from before or after the cursor. Reply with nothing if unsure.";
const ASK_SYSTEM: &str = "You answer questions about code inside a text editor. Be brief and \
concrete; use markdown.";

/// The user content: blocks of text, the first one cacheable (the whole
/// file is the same for every action on this file within the cache
/// window; parallel requests sent together each write it, the next reads).
fn content(r: &Request) -> (Vec<(String, bool)>, &'static str) {
    let head = format!("File: {} ({})", r.path, r.language);
    match &r.task {
        Task::Rewrite { selection } => (
            vec![(
                format!(
                    "{head}\nInstruction: {}\n\nRewrite this selection:\n<selection>\n{selection}\n</selection>",
                    r.instruction
                ),
                false,
            )],
            EDIT_SYSTEM,
        ),
        Task::Insert { file, line, line_no } => (
            vec![
                (format!("{head}\n<file>\n{file}\n</file>"), true),
                (
                    format!(
                        "The cursor is on line {line_no}, at <<CURSOR>>:\n{line}\n\nInstruction: {}\n\
                         Reply with only the text to insert at <<CURSOR>>.",
                        r.instruction
                    ),
                    false,
                ),
            ],
            EDIT_SYSTEM,
        ),
        Task::Ghost { prefix, suffix } => (
            vec![(format!("{head}\n\n{prefix}<CURSOR>{suffix}"), false)],
            GHOST_SYSTEM,
        ),
        Task::Ask { context } => (
            vec![
                (format!("{head}\n<code>\n{context}\n</code>"), true),
                (format!("Question: {}", r.instruction), false),
            ],
            ASK_SYSTEM,
        ),
    }
}

/// The JSON body for `p`'s wire format.
/// Ghost text is a few lines at most: replies are capped here, whatever
/// the provider's `max_tokens` (which is for edits and answers).
const GHOST_TOKENS: u32 = 128;

pub fn body(p: &Provider, r: &Request) -> Value {
    let ghost = matches!(r.task, Task::Ghost { .. });
    let max_tokens = if ghost {
        p.max_tokens.min(GHOST_TOKENS)
    } else {
        p.max_tokens
    };
    if let ("ollama", Task::Ghost { prefix, suffix }) = (p.format.as_str(), &r.task) {
        // Ollama's own fill-in-the-middle: the model's template does it
        return json!({
            "model": p.model,
            "prompt": prefix,
            "suffix": suffix,
            "stream": false,
            "options": {"num_predict": max_tokens, "temperature": 0},
        });
    }
    let (blocks, system) = content(r);
    if p.format != "anthropic" {
        let text: Vec<String> = blocks.into_iter().map(|(t, _)| t).collect();
        let mut b = json!({
            "model": p.model,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": text.join("\n\n")},
            ],
        });
        // only ghost text is capped: OpenAI's own field (max_tokens is
        // refused by its reasoning models)
        if ghost {
            b["max_completion_tokens"] = json!(max_tokens);
        }
        return b;
    }
    let content: Vec<Value> = blocks
        .into_iter()
        .map(|(text, cache)| {
            let mut b = json!({"type": "text", "text": text});
            if cache {
                b["cache_control"] = json!({"type": "ephemeral"});
            }
            b
        })
        .collect();
    let mut b = json!({
        "model": p.model,
        "max_tokens": max_tokens,
        "system": system,
        "messages": [{"role": "user", "content": content}],
    });
    if let Some(e) = &p.effort {
        b["output_config"] = json!({ "effort": e });
    }
    if let Some(f) = &p.fallbacks {
        b["fallbacks"] = json!(f);
    }
    if let Some(t) = &p.thinking {
        b["thinking"] = json!({ "type": t });
    }
    b
}

/// Quotes a value for a curl config file.
fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// How the request authenticates.
#[derive(Debug, Clone, PartialEq)]
pub enum Auth {
    None,
    /// `x-api-key` (Anthropic) or `Authorization: Bearer` (OpenAI).
    Key(String),
    /// A bearer token from the `ant auth login` sign-in.
    Bearer(String),
}

/// curl's config, written to its stdin (`curl -sS -K -`): the key never
/// appears on a command line.
pub fn curl_config(p: &Provider, auth: &Auth, body: &Value) -> String {
    let mut headers = vec!["content-type: application/json".to_string()];
    let base = p.url.trim_end_matches('/');
    let url = if p.format == "openai" {
        format!("{base}/chat/completions")
    } else if p.format == "ollama" {
        // ghost text uses Ollama's own /api/generate (its body has a
        // "prompt"); everything else its OpenAI-compatible chat
        match body.get("prompt") {
            Some(_) => format!("{base}/api/generate"),
            None => format!("{base}/v1/chat/completions"),
        }
    } else {
        headers.push("anthropic-version: 2023-06-01".into());
        if p.fallbacks.is_some() {
            headers.push("anthropic-beta: server-side-fallback-2026-07-01".into());
        }
        p.url.clone()
    };
    match auth {
        Auth::Key(k) if p.format == "anthropic" => headers.push(format!("x-api-key: {k}")),
        Auth::Key(k) | Auth::Bearer(k) => headers.push(format!("authorization: Bearer {k}")),
        Auth::None => {}
    }
    let mut out = format!("url = {}\n", quote(&url));
    for h in headers {
        out.push_str(&format!("header = {}\n", quote(&h)));
    }
    out.push_str(&format!("data-binary = {}\n", quote(&body.to_string())));
    out
}

/// The key: `key_cmd`'s output, else `$key_env`, else (Anthropic) the
/// `ant` sign-in, else none (a local server).
/// How every request runs: `-q` first so `~/.curlrc` is never read (it
/// could log headers, the key among them), and a stalled server gives up.
pub const CURL: &str = "curl -q -sS --connect-timeout 15 --max-time 600 -K -";

/// Bodies past this fail in curl's config reader (a line is capped at
/// 10 MiB there), so they're refused up front with a clearer message.
pub const MAX_BODY: usize = 8 << 20;

thread_local! {
    /// Keys from `key_cmd` / `ant`, kept for the session so a slow command
    /// (a Keychain prompt, a token refresh) doesn't stall every request.
    static KEYS: std::cell::RefCell<std::collections::HashMap<String, (Auth, std::time::Instant)>> =
        Default::default();
}

pub fn resolve_auth(p: &Provider) -> Result<Auth, String> {
    let auth = resolve_auth_uncached(p)?;
    match &auth {
        Auth::Key(k) | Auth::Bearer(k) if k.chars().any(|c| c.is_control()) => Err(format!(
            "ai: the key for {} has a line break or control character in it",
            p.name
        )),
        _ => Ok(auth),
    }
}

fn resolve_auth_uncached(p: &Provider) -> Result<Auth, String> {
    let cached = |cmd: &str, ttl: u64, f: &dyn Fn() -> Option<Auth>| -> Option<Auth> {
        let hit = KEYS.with(|k| {
            k.borrow()
                .get(cmd)
                .filter(|(_, at)| at.elapsed().as_secs() < ttl)
                .map(|(a, _)| a.clone())
        });
        hit.or_else(|| {
            let a = f()?;
            KEYS.with(|k| {
                k.borrow_mut()
                    .insert(cmd.to_string(), (a.clone(), std::time::Instant::now()))
            });
            Some(a)
        })
    };
    let run = |cmd: &str| -> Option<String> {
        let out = shell_command(cmd).output().ok()?;
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (out.status.success() && !s.is_empty()).then_some(s)
    };
    if let Some(cmd) = &p.key_cmd {
        return cached(cmd, u64::MAX, &|| run(cmd).map(Auth::Key))
            .ok_or_else(|| format!("ai: `{cmd}` (key_cmd for {}) gave no key", p.name));
    }
    if let Some(k) = p.key_env.as_deref().and_then(|v| std::env::var(v).ok()) {
        if !k.trim().is_empty() {
            return Ok(Auth::Key(k.trim().to_string()));
        }
    }
    if p.format == "anthropic" {
        // sign-in tokens are short-lived: ask again after a few minutes
        let ant = "ant auth print-credentials --access-token";
        return cached(ant, 300, &|| run(ant).map(Auth::Bearer)).ok_or_else(|| {
            format!(
                "ai: no key for {}: set ANTHROPIC_API_KEY, set orbit.ai.providers.{}.key_cmd, \
                     or run `ant auth login`",
                p.name, p.name
            )
        });
    }
    Ok(Auth::None)
}

/// Tokens a reply used, for the log.
#[derive(Debug, Default, PartialEq)]
pub struct Usage {
    pub model: String,
    pub input: u64,
    pub output: u64,
    pub cached: u64,
    pub cut_off: bool,
}

impl Usage {
    /// "12 tokens in, 3 out, ~$0.0001" with prices from `orbit.ai.prices`
    /// (dollars per million tokens: { in, out, cache_read }).
    pub fn note(&self, rt: &Runtime) -> String {
        let mut s = format!("{} tokens in, {} out", self.input, self.output);
        if self.cached > 0 {
            s.push_str(&format!(", {} from cache", self.cached));
        }
        let price = |i: usize| -> Option<f64> {
            let orbit: Table = rt.lua.globals().get("orbit").ok()?;
            let ai: Table = orbit.get("ai").ok()?;
            let prices: Table = ai.get("prices").ok()?;
            // a reply may name a dated id (`m1-20260101`): the longest
            // price key it starts with
            let p: Table = prices.get(self.model.as_str()).ok().or_else(|| {
                prices
                    .pairs::<String, Table>()
                    .flatten()
                    .filter(|(k, _)| !k.is_empty() && self.model.starts_with(k.as_str()))
                    .max_by_key(|(k, _)| k.len())
                    .map(|(_, t)| t)
            })?;
            p.get(i).ok()
        };
        if let (Some(pin), Some(pout)) = (price(1), price(2)) {
            let pc = price(3).unwrap_or(pin);
            let fresh = self.input.saturating_sub(self.cached) as f64;
            let usd = (fresh * pin + self.cached as f64 * pc + self.output as f64 * pout) / 1e6;
            s.push_str(&format!(", about ${usd:.4}"));
        }
        if self.cut_off {
            s.push_str(" (cut off at max_tokens)");
        }
        s
    }
}

/// The reply's text and what it used, or why it failed.
pub fn parse_reply(format: &str, raw: &str) -> Result<(String, Usage), String> {
    let v: Value = serde_json::from_str(raw.trim()).map_err(|_| {
        let first = raw
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(200)
            .collect::<String>();
        format!("ai: not a JSON reply: {first}")
    })?;
    if let Some(msg) = v["error"]["message"].as_str().or(v["error"].as_str()) {
        return Err(format!("ai: {msg}"));
    }
    let u = &v["usage"];
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    let model = v["model"].as_str().unwrap_or("").to_string();
    if let (true, Some(text)) = (format == "ollama", v["response"].as_str()) {
        let usage = Usage {
            model,
            input: n_top(&v, "prompt_eval_count"),
            output: n_top(&v, "eval_count"),
            cut_off: v["done_reason"] == "length",
            ..Default::default()
        };
        return Ok((text.to_string(), usage));
    }
    if format != "anthropic" {
        let text = v["choices"][0]["message"]["content"]
            .as_str()
            .ok_or("ai: reply has no text")?;
        let usage = Usage {
            model,
            input: n("prompt_tokens"),
            output: n("completion_tokens"),
            cut_off: v["choices"][0]["finish_reason"] == "length",
            ..Default::default()
        };
        return Ok((text.to_string(), usage));
    }
    if v["stop_reason"] == "refusal" {
        return Err("ai: the model declined this request".into());
    }
    let blocks = v["content"].as_array().ok_or("ai: reply has no content")?;
    // after a refusal fallback, only what follows the fallback block counts
    let from = blocks
        .iter()
        .rposition(|b| b["type"] == "fallback")
        .map_or(0, |i| i + 1);
    let text: String = blocks[from..]
        .iter()
        .filter(|b| b["type"] == "text")
        .filter_map(|b| b["text"].as_str())
        .collect();
    let cached = n("cache_read_input_tokens");
    let usage = Usage {
        model,
        // Anthropic counts cache reads apart from input_tokens
        input: n("input_tokens") + cached + n("cache_creation_input_tokens"),
        output: n("output_tokens"),
        cached,
        cut_off: v["stop_reason"] == "max_tokens",
    };
    Ok((text, usage))
}

fn n_top(v: &Value, k: &str) -> u64 {
    v[k].as_u64().unwrap_or(0)
}

/// Models wrap code in ``` fences despite being asked not to: unwrap a
/// reply that is one fenced block.
pub fn strip_fences(text: &str) -> String {
    let t = text.trim();
    if let (Some(rest), true) = (t.strip_prefix("```"), t.ends_with("```") && t.len() > 6) {
        if let Some(nl) = rest.find('\n') {
            let inner = &rest[nl + 1..rest.len() - 3];
            return inner.strip_suffix('\n').unwrap_or(inner).to_string() + "\n";
        }
    }
    text.to_string()
}

/// Reads `orbit.ai.providers[orbit.ai.use[task]]`.
pub fn provider(rt: &Runtime, task: &str) -> Result<Provider, String> {
    let get = || -> mlua::Result<Option<Provider>> {
        let orbit: Table = rt.lua.globals().get("orbit")?;
        let ai: Option<Table> = orbit.get("ai")?;
        let Some(ai) = ai else { return Ok(None) };
        let uses: Table = ai.get("use")?;
        let name: String = uses.get(task)?;
        let providers: Table = ai.get("providers")?;
        let p: Option<Table> = providers.get(name.as_str())?;
        let Some(p) = p else { return Ok(None) };
        Ok(Some(Provider {
            name: name.clone(),
            format: p
                .get::<Option<String>>("format")?
                .unwrap_or_else(|| "anthropic".into()),
            url: p.get::<Option<String>>("url")?.unwrap_or_default(),
            model: p.get::<Option<String>>("model")?.unwrap_or_default(),
            effort: p.get("effort")?,
            max_tokens: p.get::<Option<u32>>("max_tokens")?.unwrap_or(16000),
            key_env: p.get("key_env")?,
            key_cmd: p.get("key_cmd")?,
            fallbacks: p.get("fallbacks")?,
            thinking: p.get("thinking")?,
        }))
    };
    let p = get()
        .map_err(|e| format!("ai: bad orbit.ai settings: {e}"))?
        .ok_or_else(|| format!("ai: no provider for `{task}` (orbit.ai.use.{task})"))?;
    if p.url.is_empty() || p.model.is_empty() {
        return Err(format!(
            "ai: set orbit.ai.providers.{}.url and .model",
            p.name
        ));
    }
    Ok(p)
}

/// The most lines of a file sent with a cursor-only action, from
/// `orbit.ai.file_lines` (3000).
pub fn file_lines(rt: &Runtime) -> usize {
    let get = || -> mlua::Result<Option<usize>> {
        let orbit: Table = rt.lua.globals().get("orbit")?;
        let ai: Option<Table> = orbit.get("ai")?;
        ai.map_or(Ok(None), |a| a.get("file_lines"))
    };
    get().ok().flatten().unwrap_or(3000)
}

/// Appends `text` to the `*ai-log*` buffer (made if needed); it never
/// counts as unsaved work.
pub fn log(ed: &mut Editor, text: &str) {
    let id = match ed
        .buffers
        .values()
        .find(|b| b.title.as_deref() == Some("*ai-log*"))
        .map(|b| b.id)
    {
        Some(id) => id,
        None => {
            let id = ed.new_buffer(orbit_core::Rope::new(), None);
            let b = ed.buffers.get_mut(&id).expect("just made");
            b.title = Some("*ai-log*".into());
            b.kind = Some("process".into());
            id
        }
    };
    let doc = ed.buffers[&id].text.clone();
    let end = doc.len_chars();
    let txn = orbit_core::Transaction::change(&doc, [(end, end, Some(format!("{text}\n")))]);
    ed.apply_to_buffer(id, txn);
    let b = ed.buffers.get_mut(&id).expect("exists");
    b.history.mark_saved();
    b.disk_mtime = b.path.as_deref().and_then(orbit_core::save::modified_time);
    b.modified = false;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anthropic() -> Provider {
        Provider {
            name: "claude".into(),
            format: "anthropic".into(),
            url: "https://api.anthropic.com/v1/messages".into(),
            model: "claude-opus-5-5".into(),
            effort: Some("low".into()),
            max_tokens: 16000,
            fallbacks: Some("default".into()),
            ..Default::default()
        }
    }

    #[test]
    fn a_rewrite_sends_only_the_selection() {
        let r = Request {
            instruction: "upper case",
            path: "a.rs",
            language: "rust",
            task: Task::Rewrite { selection: "foo" },
        };
        let b = body(&anthropic(), &r);
        let text = b["messages"][0]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("<selection>\nfoo\n</selection>") && text.contains("upper case"));
        assert_eq!(b["output_config"]["effort"], "low");
        assert_eq!(b["fallbacks"], "default");
        assert!(b["messages"][0]["content"][0]
            .get("cache_control")
            .is_none());
    }

    #[test]
    fn an_insert_caches_the_file_block() {
        let r = Request {
            instruction: "add a test",
            path: "a.rs",
            language: "rust",
            task: Task::Insert {
                file: "fn a() {}\n",
                line: "<<CURSOR>>",
                line_no: 2,
            },
        };
        let b = body(&anthropic(), &r);
        assert_eq!(
            b["messages"][0]["content"][0]["cache_control"]["type"],
            "ephemeral"
        );
        let openai = Provider {
            format: "openai".into(),
            ..anthropic()
        };
        let b = body(&openai, &r);
        assert_eq!(b["messages"][0]["role"], "system");
        assert!(b["messages"][1]["content"]
            .as_str()
            .unwrap()
            .contains("fn a() {}"));
    }

    #[test]
    fn the_key_goes_in_the_config_not_the_command_line() {
        let c = curl_config(
            &anthropic(),
            &Auth::Key("sk-x".into()),
            &json!({"a": "q\"uote\nnl\\"}),
        );
        assert!(c.contains("header = \"x-api-key: sk-x\""));
        assert!(c.contains("header = \"anthropic-beta: server-side-fallback-2026-07-01\""));
        assert!(
            c.contains(r#"data-binary = "{\"a\":\"q\\\"uote\\nnl\\\\\"}""#),
            "{c}"
        );
        let o = Provider {
            format: "openai".into(),
            url: "http://h/v1/".into(),
            ..anthropic()
        };
        let c = curl_config(&o, &Auth::Key("k".into()), &json!({}));
        assert!(c.contains("url = \"http://h/v1/chat/completions\""));
        assert!(c.contains("authorization: Bearer k"));
        assert!(!curl_config(&o, &Auth::None, &json!({})).contains("authorization"));
    }

    #[test]
    fn only_ghost_text_is_token_capped() {
        let mut p = Provider {
            format: "openai".into(),
            ..anthropic()
        };
        let edit = Request {
            instruction: "x",
            path: "a.rs",
            language: "rust",
            task: Task::Rewrite { selection: "foo" },
        };
        let b = body(&p, &edit);
        assert!(b.get("max_tokens").is_none() && b.get("max_completion_tokens").is_none());
        let g = Request {
            instruction: "",
            path: "a.rs",
            language: "rust",
            task: Task::Ghost {
                prefix: "a",
                suffix: "b",
            },
        };
        assert_eq!(body(&p, &g)["max_completion_tokens"], 128);
        p.format = "anthropic".into();
        assert_eq!(body(&p, &edit)["max_tokens"], 16000);
        assert_eq!(body(&p, &g)["max_tokens"], 128);
    }

    #[test]
    fn replies_parse_per_format() {
        let a = r#"{"content":[{"type":"thinking","thinking":""},{"type":"text","text":"FOO"}],
            "stop_reason":"end_turn","usage":{"input_tokens":10,"output_tokens":2,"cache_read_input_tokens":5}}"#;
        let (text, u) = parse_reply("anthropic", a).unwrap();
        assert_eq!(
            (text.as_str(), u.input, u.output, u.cached),
            ("FOO", 15, 2, 5)
        );
        let fb = r#"{"content":[{"type":"text","text":"x"},{"type":"fallback"},{"type":"text","text":"y"}],"usage":{}}"#;
        assert_eq!(parse_reply("anthropic", fb).unwrap().0, "y");
        let err = r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#;
        assert_eq!(
            parse_reply("anthropic", err).unwrap_err(),
            "ai: invalid x-api-key"
        );
        assert!(parse_reply("anthropic", r#"{"stop_reason":"refusal","content":[]}"#).is_err());
        let o = r#"{"choices":[{"message":{"content":"```rust\nlet x = 1;\n```"}}],"usage":{"prompt_tokens":3,"completion_tokens":4}}"#;
        let (text, u) = parse_reply("openai", o).unwrap();
        assert_eq!(
            (strip_fences(&text).as_str(), u.input, u.output),
            ("let x = 1;\n", 3, 4)
        );
        assert!(parse_reply("openai", "<html>502</html>")
            .unwrap_err()
            .contains("not a JSON reply"));
    }
}
