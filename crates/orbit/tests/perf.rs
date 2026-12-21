//! Rough timings on a 50k-line Rust file (debug build numbers are ~10x
//! slower than release). Run: cargo test -p orbit --test perf -- --nocapture
use std::time::Instant;

use orbit::app::{default_runtime_dir, App, AppOptions};
use orbit_core::Key;
use orbit_tui::ratatui::buffer::Buffer;
use orbit_tui::ratatui::layout::Rect;
use orbit_tui::{draw, Frame};

fn feed(app: &App, keys: &str) {
    for k in Key::parse_seq(keys).unwrap() {
        app.handle_key(k);
    }
}

fn frame_ms(app: &App) -> f64 {
    let area = Rect::new(0, 0, 160, 50);
    let mut buf = Buffer::empty(area);
    let t = Instant::now();
    let ed = app.rt.editor.borrow();
    let f = Frame {
        editor: &ed,
        statusline: (vec![], vec![]),
        which_key: None,
        picker: None,
        trail: None,
        now: Instant::now(),
    };
    let info = draw(&mut buf, area, &f);
    drop(ed);
    if let Some((_, r, _)) = info.views.first() {
        let focus = app.rt.editor.borrow().focus;
        app.rt.editor.borrow_mut().ensure_cursor_visible(
            focus,
            orbit_core::Rect {
                x: r.x,
                y: r.y,
                w: r.width,
                h: r.height,
            },
        );
    }
    t.elapsed().as_secs_f64() * 1000.0
}

#[test]
fn big_file_timings() {
    let dir = std::env::temp_dir().join(format!("orbit-perf-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("big.rs");
    let mut src = String::new();
    for i in 0..50_000 / 5 {
        src.push_str(&format!("fn f{i}(x: u32) -> u32 {{\n    // comment {i}\n    let s = \"str\";\n    x + {i}\n}}\n"));
    }
    std::fs::write(&p, &src).unwrap();
    let app = App::new(AppOptions {
        clean: true,
        config_dir: None,
        runtime_dir: default_runtime_dir(),
        palette: None,
    })
    .unwrap();
    let mut report = Vec::new();
    let mut time = |label: &str, f: &mut dyn FnMut()| {
        let t = Instant::now();
        f();
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        report.push(format!("{label:<28} {ms:>9.1} ms"));
        ms
    };
    let open = time("open + parse", &mut || {
        app.open_files(std::slice::from_ref(&p))
    });
    let f1 = frame_ms(&app);
    time("  i", &mut || feed(&app, "i"));
    let key = time("  x (typed)", &mut || feed(&app, "x"));
    time("  <esc>", &mut || feed(&app, "<esc>"));
    time("type in a comment (valid)", &mut || {
        feed(&app, "u2gjgli z<esc>")
    });
    time("type at end of file (error)", &mut || {
        feed(&app, "geox<esc>")
    });
    let f2 = frame_ms(&app);
    time("ge (end of file)", &mut || feed(&app, "ge"));
    let f3 = frame_ms(&app);
    time("undo", &mut || feed(&app, "u"));
    time("% then ; (select all)", &mut || feed(&app, "%;"));
    time("search /comment 9999", &mut || {
        feed(&app, "/comment 9999<ret>")
    });
    let f4 = frame_ms(&app);
    for r in &report {
        println!("{r}");
    }
    println!("frames: first {f1:.1} ms, after edit {f2:.1} ms, at end {f3:.1} ms, after search {f4:.1} ms");
    let _ = std::fs::remove_dir_all(&dir);
    // generous debug-build ceilings: catch quadratic blowups, not tune
    assert!(open < 10_000.0 && key < 500.0 && f3 < 500.0);
}

#[test]
#[ignore]
fn typing_loop() {
    let dir = std::env::temp_dir().join(format!("orbit-perf2-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("big.rs");
    let src: String = (0..10_000)
        .map(|i| {
            format!("fn f{i}(x: u32) -> u32 {{\n    // c\n    let s = \"str\";\n    x + {i}\n}}\n")
        })
        .collect();
    std::fs::write(&p, &src).unwrap();
    let app = App::new(AppOptions {
        clean: true,
        config_dir: None,
        runtime_dir: default_runtime_dir(),
        palette: None,
    })
    .unwrap();
    app.open_files(std::slice::from_ref(&p));
    feed(&app, "i");
    for _ in 0..30 {
        feed(&app, "x");
    }
}
