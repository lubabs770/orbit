//! Dogfooding through the whole app: the Lua keymap, prompts, pickers and
//! a render after every step, at several terminal sizes.
use std::time::Instant;

use orbit::app::{default_runtime_dir, App, AppOptions};
use orbit_core::Key;
use orbit_tui::ratatui::buffer::Buffer;
use orbit_tui::ratatui::layout::Rect;
use orbit_tui::{draw, Frame, Trail};

const SEQS: &[&str] = &[
    "w",
    "b",
    "e",
    "j",
    "k",
    "5j",
    "gg",
    "ge",
    "x",
    "d",
    "u",
    "U",
    "ix<esc>",
    "o  hi<esc>",
    "C",
    ",",
    "J",
    "<gt>",
    "<space>",
    "<esc>",
    "<space>w",
    "<esc>",
    "<space>wv",
    "<space>ww",
    "<space>wq",
    "<C-w>s",
    "<C-w>q",
    "<space>F",
    "itext<esc>",
    "<space>q",
    "<space>b<esc>",
    "<space>tgr<ret>",
    "<space>t<esc>",
    ":vs<ret>",
    ":q<ret>",
    ":12<ret>",
    ":lua orbit.message('m')<ret>",
    ":nonsense<ret>",
    "/fn<ret>",
    "n",
    "N",
    "sfn<ret>",
    "%",
    ";",
    "v5l<esc>",
    "2f(",
    "r!",
    "<space>f<esc>",
    ":messages<ret>",
    ":bp<ret>",
];

#[test]
fn dogfood_app_with_rendering() {
    let src = concat!(env!("CARGO_MANIFEST_DIR"), "/src/app.rs");
    let original = std::fs::read_to_string(src).unwrap();
    let app = App::new(AppOptions {
        clean: true,
        config_dir: None,
        runtime_dir: default_runtime_dir(),
        palette: None,
    })
    .unwrap();
    app.open_files(&[src.into()]);
    let trail = Trail::new(8, std::time::Duration::from_millis(150));
    let sizes = [(80u16, 24u16), (20, 6), (200, 60), (3, 3), (120, 10)];
    let mut state = 12345u64;
    for step in 0..600 {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let seq = SEQS[(state >> 33) as usize % SEQS.len()];
        for k in Key::parse_seq(seq).unwrap() {
            app.handle_key(k);
        }
        let (w, h) = sizes[step % sizes.len()];
        let area = Rect::new(0, 0, w, h);
        let mut buf = Buffer::empty(area);
        let focus = app.rt.editor.borrow().focus;
        let (l, r) = app.rt.statusline(focus);
        let seg = |v: Vec<orbit_lua::Span>| v.into_iter().map(|s| (s.text, s.style)).collect();
        let picker = app.picker_view();
        let ed = app.rt.editor.borrow();
        assert!(
            !ed.should_quit || ed.buffers.values().all(|b| !b.modified),
            "quit with unsaved changes"
        );
        let f = Frame {
            editor: &ed,
            statusline: (seg(l), seg(r)),
            which_key: None,
            picker: picker.as_ref(),
            trail: Some(&trail),
            now: Instant::now(),
        };
        draw(&mut buf, area, &f);
    }
    // the file on disk was never written (no :w in the sequences)
    assert_eq!(std::fs::read_to_string(src).unwrap(), original);
}
