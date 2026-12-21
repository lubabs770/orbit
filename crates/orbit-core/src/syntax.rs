//! Tree-sitter syntax trees and highlight spans.
//!
//! M1 links a few grammars statically; loading them from `runtime/grammars/`
//! is a follow-up.

use std::ops::Range as ByteRange;
use std::path::Path;
use std::sync::OnceLock;

use ropey::Rope;
use streaming_iterator::StreamingIterator;
use tree_sitter::{InputEdit, Language, Parser, Point, Query, QueryCursor, Tree};

use crate::transaction::EditSpan;

/// Block-level Markdown in Helix's capture names (the crate's own query uses
/// Neovim's). Inline markup (emphasis, code spans, links) needs the inline
/// grammar injected per paragraph: a follow-up.
const MARKDOWN_BLOCK_HIGHLIGHTS: &str = r#"
(atx_heading) @markup.heading
(setext_heading) @markup.heading
[(atx_h1_marker) (atx_h2_marker) (atx_h3_marker) (atx_h4_marker) (atx_h5_marker) (atx_h6_marker)] @markup.heading.marker
(fenced_code_block) @markup.raw.block
(indented_code_block) @markup.raw.block
(fenced_code_block_delimiter) @punctuation.bracket
(info_string) @label
(block_quote) @markup.quote
[(list_marker_minus) (list_marker_plus) (list_marker_star) (list_marker_dot) (list_marker_parenthesis)] @markup.list
[(task_list_marker_checked) (task_list_marker_unchecked)] @markup.list
(thematic_break) @punctuation.delimiter
(link_reference_definition) @markup.link.url
(pipe_table_header) @markup.heading
"#;

/// Inline Markdown (emphasis, code spans, links), parsed per `inline` node
/// of the block tree when highlighting: only visible paragraphs pay.
const MARKDOWN_INLINE_HIGHLIGHTS: &str = r#"
(code_span) @markup.raw.inline
(emphasis) @markup.italic
(strong_emphasis) @markup.bold
[(emphasis_delimiter) (code_span_delimiter)] @punctuation.bracket
(link_text) @markup.link.text
(image_description) @markup.link.text
[(link_destination) (uri_autolink)] @markup.link.url
(link_label) @markup.link.label
(backslash_escape) @constant.character.escape
"#;

fn markdown_queries() -> Option<&'static (Query, Query)> {
    static Q: OnceLock<Option<(Query, Query)>> = OnceLock::new();
    Q.get_or_init(|| {
        let block = Query::new(
            &tree_sitter_md::LANGUAGE.into(),
            "(inline) @inline
             (fenced_code_block (info_string (language) @lang) (code_fence_content) @code)",
        )
        .ok()?;
        let inline = Query::new(
            &tree_sitter_md::INLINE_LANGUAGE.into(),
            MARKDOWN_INLINE_HIGHLIGHTS,
        )
        .ok()?;
        Some((block, inline))
    })
    .as_ref()
}

/// Parses `src` (which starts at document byte `offset`) as `lang` and
/// appends its highlight spans in document offsets.
fn highlight_snippet(
    lang: &Language,
    query: &'static Query,
    src: &str,
    offset: usize,
    out: &mut Vec<(ByteRange<usize>, &'static str)>,
) {
    let mut parser = Parser::new();
    if parser.set_language(lang).is_err() {
        return;
    }
    let Some(t) = parser.parse(src, None) else {
        return;
    };
    let names = query.capture_names();
    let mut c = QueryCursor::new();
    let mut caps = c.captures(query, t.root_node(), src.as_bytes());
    while let Some((m, idx)) = caps.next() {
        let cap = m.captures()[*idx];
        let r = cap.node.byte_range();
        let name = names[cap.index as usize];
        if !name.starts_with('_') {
            out.push((r.start + offset..r.end + offset, name));
        }
    }
}

/// Injected spans for a Markdown tree within `bytes`: inline markup in
/// each paragraph and fenced code in its own language. Only the visible
/// part is parsed, on every highlight call.
fn markdown_injections(
    tree: &Tree,
    rope: &Rope,
    bytes: ByteRange<usize>,
) -> Vec<(ByteRange<usize>, &'static str)> {
    let Some((block_q, inline_q)) = markdown_queries() else {
        return Vec::new();
    };
    let slice = |r: ByteRange<usize>| {
        let end = r.end.min(rope.len_bytes());
        rope.byte_slice(r.start.min(end)..end).to_string()
    };
    let names = block_q.capture_names();
    let mut cursor = QueryCursor::new();
    cursor.set_byte_range(bytes);
    let mut matches = cursor.matches(block_q, tree.root_node(), &[] as &[u8]);
    // (range, language) pairs; None = inline markdown
    let mut jobs: Vec<(ByteRange<usize>, Option<LanguageId>)> = Vec::new();
    while let Some(m) = matches.next() {
        let get = |n: &str| {
            m.captures()
                .iter()
                .find(|c| names[c.index as usize] == n)
                .map(|c| c.node.byte_range())
        };
        if let Some(r) = get("inline") {
            jobs.push((r, None));
        } else if let (Some(lang), Some(code)) = (get("lang"), get("code")) {
            if let Some(l) = LanguageId::from_name(&slice(lang)) {
                jobs.push((code, Some(l)));
            }
        }
    }
    let mut out = Vec::new();
    for (r, lang) in jobs {
        let src = slice(r.clone());
        match lang {
            None => highlight_snippet(
                &tree_sitter_md::INLINE_LANGUAGE.into(),
                inline_q,
                &src,
                r.start,
                &mut out,
            ),
            Some(l) => {
                if let Some(q) = l.query() {
                    highlight_snippet(&l.language(), q, &src, r.start, &mut out);
                }
            }
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LanguageId {
    Rust,
    Lua,
    Python,
    Toml,
    Json,
    Markdown,
}

impl LanguageId {
    pub const ALL: [LanguageId; 6] = [
        LanguageId::Rust,
        LanguageId::Lua,
        LanguageId::Python,
        LanguageId::Toml,
        LanguageId::Json,
        LanguageId::Markdown,
    ];

    pub fn name(self) -> &'static str {
        match self {
            LanguageId::Rust => "rust",
            LanguageId::Lua => "lua",
            LanguageId::Python => "python",
            LanguageId::Toml => "toml",
            LanguageId::Json => "json",
            LanguageId::Markdown => "markdown",
        }
    }

    /// From a name like a fenced block's info string: `rust`, `rs`, `py`...
    pub fn from_name(name: &str) -> Option<Self> {
        let name = name.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|l| l.name() == name)
            .or_else(|| Self::from_path(Path::new(&format!("x.{name}"))))
    }

    pub fn from_path(path: &Path) -> Option<Self> {
        if path.file_name().is_some_and(|n| n == "Cargo.lock") {
            return Some(LanguageId::Toml);
        }
        match path.extension()?.to_str()? {
            "rs" => Some(LanguageId::Rust),
            "lua" => Some(LanguageId::Lua),
            "py" | "pyi" => Some(LanguageId::Python),
            "toml" => Some(LanguageId::Toml),
            "json" => Some(LanguageId::Json),
            "md" | "markdown" => Some(LanguageId::Markdown),
            _ => None,
        }
    }

    pub fn from_shebang(first_line: &str) -> Option<Self> {
        let l = first_line.strip_prefix("#!")?;
        if l.contains("python") {
            Some(LanguageId::Python)
        } else if l.contains("lua") {
            Some(LanguageId::Lua)
        } else {
            None
        }
    }

    pub fn detect(path: &Path, text: &Rope) -> Option<Self> {
        Self::from_path(path).or_else(|| {
            let first = if text.len_lines() > 0 {
                text.line(0).to_string()
            } else {
                String::new()
            };
            Self::from_shebang(&first)
        })
    }

    fn language(self) -> Language {
        match self {
            LanguageId::Rust => tree_sitter_rust::LANGUAGE.into(),
            LanguageId::Lua => tree_sitter_lua::LANGUAGE.into(),
            LanguageId::Python => tree_sitter_python::LANGUAGE.into(),
            LanguageId::Toml => tree_sitter_toml_ng::LANGUAGE.into(),
            LanguageId::Json => tree_sitter_json::LANGUAGE.into(),
            LanguageId::Markdown => tree_sitter_md::LANGUAGE.into(),
        }
    }

    fn highlights_source(self) -> &'static str {
        match self {
            LanguageId::Rust => tree_sitter_rust::HIGHLIGHTS_QUERY,
            LanguageId::Lua => tree_sitter_lua::HIGHLIGHTS_QUERY,
            LanguageId::Python => tree_sitter_python::HIGHLIGHTS_QUERY,
            LanguageId::Toml => tree_sitter_toml_ng::HIGHLIGHTS_QUERY,
            LanguageId::Json => tree_sitter_json::HIGHLIGHTS_QUERY,
            LanguageId::Markdown => MARKDOWN_BLOCK_HIGHLIGHTS,
        }
    }

    /// The compiled highlight query, built once per language.
    fn query(self) -> Option<&'static Query> {
        static QUERIES: OnceLock<Vec<(LanguageId, Option<Query>)>> = OnceLock::new();
        let all = QUERIES.get_or_init(|| {
            LanguageId::ALL
                .iter()
                .map(|l| (*l, Query::new(&l.language(), l.highlights_source()).ok()))
                .collect()
        });
        all.iter()
            .find(|(l, _)| *l == self)
            .and_then(|(_, q)| q.as_ref())
    }
}

#[derive(Debug, Clone)]
pub struct Syntax {
    pub lang: LanguageId,
    tree: Tree,
}

fn parser(lang: LanguageId) -> Option<Parser> {
    let mut p = Parser::new();
    p.set_language(&lang.language()).ok()?;
    Some(p)
}

/// Time an incremental reparse may take. A syntax error near the top of a
/// big file makes tree-sitter's error recovery slow; past this budget the
/// old tree (already shifted by the edit) is kept, so colours lag instead
/// of typing.
pub const REPARSE_BUDGET: std::time::Duration = std::time::Duration::from_millis(50);

fn parse(
    p: &mut Parser,
    rope: &Rope,
    old: Option<&Tree>,
    budget: Option<std::time::Duration>,
) -> Option<Tree> {
    let len = rope.len_bytes();
    let deadline = budget.map(|b| std::time::Instant::now() + b);
    let mut progress = |_: &tree_sitter::ParseState| match deadline {
        Some(d) if std::time::Instant::now() > d => std::ops::ControlFlow::Break(()),
        _ => std::ops::ControlFlow::Continue(()),
    };
    let options = tree_sitter::ParseOptions::new().progress_callback(&mut progress);
    p.parse_with_options(
        &mut |byte, _| {
            if byte >= len {
                return &[][..];
            }
            let (chunk, start, _, _) = rope.chunk_at_byte(byte);
            &chunk.as_bytes()[byte - start..]
        },
        old,
        Some(options),
    )
}

fn point_at(rope: &Rope, byte: usize) -> Point {
    let row = rope.byte_to_line(byte);
    Point::new(row, byte - rope.line_to_byte(row))
}

impl Syntax {
    pub fn new(lang: LanguageId, text: &Rope) -> Option<Self> {
        let mut p = parser(lang)?;
        let tree = parse(&mut p, text, None, None)?;
        Some(Syntax { lang, tree })
    }

    /// Updates the tree after a change. `spans` come from
    /// [`ChangeSet::edits`](crate::ChangeSet::edits) on the old text.
    pub fn update(&mut self, new: &Rope, spans: &[EditSpan]) {
        for s in spans {
            let start_byte = new.char_to_byte(s.start);
            let new_end_byte = new.char_to_byte((s.start + s.inserted_chars).min(new.len_chars()));
            let start_position = point_at(new, start_byte);
            let old_end_position = match s.deleted.rfind('\n') {
                Some(i) => Point::new(
                    start_position.row + s.deleted.matches('\n').count(),
                    s.deleted.len() - i - 1,
                ),
                None => Point::new(start_position.row, start_position.column + s.deleted.len()),
            };
            self.tree.edit(&InputEdit {
                start_byte,
                old_end_byte: start_byte + s.deleted.len(),
                new_end_byte,
                start_position,
                old_end_position,
                new_end_position: point_at(new, new_end_byte),
            });
        }
        if let Some(mut p) = parser(self.lang) {
            if let Some(t) = parse(&mut p, new, Some(&self.tree), Some(REPARSE_BUDGET)) {
                self.tree = t;
            }
        }
    }

    pub fn tree(&self) -> &Tree {
        &self.tree
    }

    /// Highlight spans intersecting `bytes`, in document order. Apply them in
    /// order: a later (inner) span overrides an earlier one; for identical
    /// ranges the earliest pattern wins.
    pub fn highlights(
        &self,
        rope: &Rope,
        bytes: ByteRange<usize>,
    ) -> Vec<(ByteRange<usize>, &'static str)> {
        let Some(query) = self.lang.query() else {
            return Vec::new();
        };
        let names = query.capture_names();
        let mut cursor = QueryCursor::new();
        cursor.set_byte_range(bytes.clone());
        let text = |node: tree_sitter::Node| {
            let r = node.byte_range();
            let end = r.end.min(rope.len_bytes());
            let start = r.start.min(end);
            rope.byte_slice(start..end)
                .chunks()
                .map(|c| c.as_bytes())
                .collect::<Vec<_>>()
                .into_iter()
        };
        let mut out: Vec<(ByteRange<usize>, &'static str, usize)> = Vec::new();
        let mut caps = cursor.captures(query, self.tree.root_node(), text);
        while let Some((m, idx)) = caps.next() {
            let cap = m.captures()[*idx];
            let range = cap.node.byte_range();
            let name = names[cap.index as usize];
            if name.starts_with('_') {
                continue;
            }
            match out.iter().find(|(r, _, _)| *r == range) {
                Some((_, _, pattern)) if *pattern <= m.pattern_index => continue,
                _ => {}
            }
            out.retain(|(r, _, _)| *r != range);
            out.push((range, name, m.pattern_index));
        }
        if self.lang == LanguageId::Markdown {
            // inline spans sort after block spans at the same range, so they win
            out.extend(
                markdown_injections(&self.tree, rope, bytes)
                    .into_iter()
                    .map(|(r, n)| (r, n, usize::MAX)),
            );
        }
        out.sort_by_key(|(r, _, p)| (r.start, std::cmp::Reverse(r.end), *p));
        out.into_iter().map(|(r, n, _)| (r, n)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transaction::ChangeSet;

    #[test]
    fn detects_language_by_extension_and_shebang() {
        assert_eq!(
            LanguageId::from_path(Path::new("a/b.rs")),
            Some(LanguageId::Rust)
        );
        assert_eq!(
            LanguageId::from_path(Path::new("Cargo.lock")),
            Some(LanguageId::Toml)
        );
        assert_eq!(LanguageId::from_path(Path::new("x.txt")), None);
        let t = Rope::from_str("#!/usr/bin/env python3\nprint(1)\n");
        assert_eq!(
            LanguageId::detect(Path::new("script"), &t),
            Some(LanguageId::Python)
        );
    }

    #[test]
    fn markdown_blocks_highlighted() {
        let text = Rope::from_str("# Title\n\n- item\n\n```rust\nfn x() {}\n```\n");
        let syn = Syntax::new(LanguageId::Markdown, &text).unwrap();
        let hl = syn.highlights(&text, 0..text.len_bytes());
        let has = |name: &str, at: usize| hl.iter().any(|(r, n)| *n == name && r.contains(&at));
        assert!(has("markup.heading", 2), "{hl:?}");
        assert!(has("markup.list", 9), "{hl:?}");
        assert!(has("markup.raw.block", 20), "{hl:?}");
    }

    #[test]
    fn fenced_code_highlighted_in_its_language() {
        let src = "Text\n\n```rust\nfn main() {}\n```\n\n```py\ndef f(): pass\n```\n\n```nope\nfn x\n```\n";
        let text = Rope::from_str(src);
        let syn = Syntax::new(LanguageId::Markdown, &text).unwrap();
        let hl = syn.highlights(&text, 0..text.len_bytes());
        let kw = |needle: &str| {
            let at = src.find(needle).unwrap();
            hl.iter()
                .any(|(r, n)| n.starts_with("keyword") && r.contains(&at))
        };
        assert!(kw("fn main"), "{hl:?}");
        assert!(kw("def f"), "{hl:?}");
        assert!(!kw("fn x"), "unknown language stays plain");
        assert_eq!(LanguageId::from_name("RS"), Some(LanguageId::Rust));
    }

    #[test]
    fn markdown_inline_highlighted() {
        let src = "Some *it* and **bold** and `code` and [link](http://x.y).\n";
        let text = Rope::from_str(src);
        let syn = Syntax::new(LanguageId::Markdown, &text).unwrap();
        let hl = syn.highlights(&text, 0..text.len_bytes());
        let at = |needle: &str| src.find(needle).unwrap() + 1;
        let has = |name: &str, at: usize| hl.iter().any(|(r, n)| *n == name && r.contains(&at));
        assert!(has("markup.italic", at("it*")), "{hl:?}");
        assert!(has("markup.bold", at("bold")), "{hl:?}");
        assert!(has("markup.raw.inline", at("code`")), "{hl:?}");
        assert!(has("markup.link.text", at("link]")), "{hl:?}");
        assert!(has("markup.link.url", at("ttp://")), "{hl:?}");
    }

    #[test]
    fn rust_keyword_highlighted() {
        let t = Rope::from_str("fn main() {}");
        let s = Syntax::new(LanguageId::Rust, &t).unwrap();
        let hl = s.highlights(&t, 0..t.len_bytes());
        assert!(
            hl.iter()
                .any(|(r, n)| *r == (0..2) && n.starts_with("keyword")),
            "{hl:?}"
        );
    }

    #[test]
    fn incremental_update_matches_fresh_parse() {
        let mut t = Rope::from_str("fn main() {\n    let x = 1;\n}\n");
        let mut s = Syntax::new(LanguageId::Rust, &t).unwrap();
        let cs = ChangeSet::from_changes(
            t.len_chars(),
            [
                (3, 7, Some("start".to_string())),
                (16, 17, Some("y\n// é漢\n".to_string())),
            ],
        );
        let spans = cs.edits(&t);
        cs.apply(&mut t);
        s.update(&t, &spans);
        let fresh = Syntax::new(LanguageId::Rust, &t).unwrap();
        assert_eq!(
            s.tree().root_node().to_sexp(),
            fresh.tree().root_node().to_sexp()
        );
    }

    #[test]
    fn all_queries_compile() {
        for l in LanguageId::ALL {
            assert!(l.query().is_some(), "{} highlights query", l.name());
        }
    }
}
