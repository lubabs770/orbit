//! Dogfooding: random Helix-style editing on Orbit's own source files.
//! Checks no panics, selections stay valid, and undo-all restores the file.

use orbit_core::testing::{editor, feed};

const SEQS: &[&str] = &[
    "w",
    "b",
    "e",
    "W",
    "B",
    "E",
    "h",
    "j",
    "k",
    "l",
    "3j",
    "10l",
    "gg",
    "ge",
    "gh",
    "gl",
    "gs",
    "x",
    "2x",
    "%;",
    ";",
    "<A-;>",
    ",",
    "C",
    "<A-C>",
    "<A-s>",
    "d",
    "c<esc>",
    "y",
    "p",
    "P",
    "u",
    "U",
    "ix<esc>",
    "a()<esc>",
    "A;<esc>",
    "I//<esc>",
    "o\tlet z = 1;<esc>",
    "O<esc>",
    "<gt>",
    "<lt>",
    "J",
    "~",
    "rZ",
    "f(",
    "t)",
    "F ",
    "T{",
    "v3l<esc>",
    "vjd",
    "i<ret><esc>",
    "i<bs><bs><esc>",
    "i<del><esc>",
    "i👍é<esc>",
    "xd",
    "wwd",
    "Cd",
    "ge3J",
];

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize
    }
}

fn check(ed: &orbit_core::Editor, ctx: &str) {
    for v in ed.views.values() {
        let len = ed.buffers[&v.buffer].text.len_chars();
        for r in v.selection.iter() {
            assert!(
                r.anchor <= len && r.head <= len,
                "{ctx}: range {r:?} past end {len}"
            );
        }
    }
}

fn run_file(path: &str, seed: u64, steps: usize) -> bool {
    let src = std::fs::read_to_string(path).unwrap();
    let mut ed = editor("#[|]#");
    ed.open(std::path::Path::new(path)).unwrap();
    let mut rng = Lcg(seed);
    let mut log = Vec::new();
    for i in 0..steps {
        let seq = SEQS[rng.next() % SEQS.len()];
        log.push(seq);
        feed(&mut ed, seq);
        check(
            &ed,
            &format!(
                "{path} step {i} after {:?}",
                &log[log.len().saturating_sub(5)..]
            ),
        );
    }
    let edited = ed.text().to_string();
    // undo everything: back to the file on disk
    while ed.buffer().history.can_undo() {
        ed.undo();
    }
    assert_eq!(
        ed.text().to_string(),
        src,
        "{path}: undo-all differs (seed {seed}, keys {log:?})"
    );
    assert!(
        !ed.buffer().modified,
        "{path}: undo-all still marked modified"
    );
    while ed.buffer().history.can_redo() {
        ed.redo();
    }
    assert_eq!(
        ed.text().to_string(),
        edited,
        "{path}: redo-all differs (seed {seed})"
    );
    // the undo tree: back to the root and forward to the newest revision
    feed(&mut ed, ":earlier 100000<ret>");
    assert_eq!(
        ed.text().to_string(),
        src,
        "{path}: :earlier to root differs (seed {seed})"
    );
    feed(&mut ed, ":later 100000<ret>");
    feed(&mut ed, ":earlier 100000<ret>");
    assert_eq!(
        ed.text().to_string(),
        src,
        "{path}: root after a round trip (seed {seed})"
    );
    // syntax tree stays in step with the text
    if let Some(s) = &ed.buffer().syntax {
        assert_eq!(
            s.tree().root_node().end_byte(),
            ed.text().len_bytes(),
            "{path}: tree length"
        );
    }
    edited != src
}

#[test]
fn dogfood_own_sources() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/");
    for (i, f) in [
        "src/editor.rs",
        "src/commands.rs",
        "src/selection.rs",
        "../../runtime/lua/statusline.lua",
        "../../Cargo.toml",
        "../../README.md",
    ]
    .iter()
    .enumerate()
    {
        let mut changed = 0;
        for seed in 0..12u64 {
            changed += run_file(&format!("{root}{f}"), seed * 1000 + i as u64, 400) as usize;
        }
        assert!(
            changed >= 10,
            "{f}: random editing barely changed anything ({changed}/12)"
        );
    }
}
