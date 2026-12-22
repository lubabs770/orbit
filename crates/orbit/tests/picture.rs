//! Pictures and other files that aren't text open as a description.
use orbit::app::{default_runtime_dir, App, AppOptions};

fn app() -> App {
    App::new(AppOptions {
        clean: true,
        config_dir: None,
        runtime_dir: default_runtime_dir(),
        palette: None,
    })
    .unwrap()
}

#[test]
fn a_picture_opens_as_its_description_and_is_never_written_over() {
    let dir = std::env::temp_dir().join(format!("orbit-picture-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let png = dir.join("sunset.png");
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    bytes.extend(640u32.to_be_bytes());
    bytes.extend(480u32.to_be_bytes());
    bytes.extend([8, 6, 0, 0, 0, 0xff, 0xfe]);
    std::fs::write(&png, &bytes).unwrap();
    // JPEG: SOI, an APP0 segment, then a frame header with 120 × 90
    let jpg = dir.join("cat.jpg");
    let mut j = vec![0xff, 0xd8, 0xff, 0xe0, 0, 4, 0, 0, 0xff, 0xc0, 0, 11, 8];
    j.extend(90u16.to_be_bytes());
    j.extend(120u16.to_be_bytes());
    j.extend([3, 0xff, 0xd9]);
    std::fs::write(&jpg, &j).unwrap();
    let blob = dir.join("data.bin");
    std::fs::write(&blob, [0u8, 159, 146, 150, 255]).unwrap();

    let a = app();
    let open = |p: &std::path::Path| {
        a.rt.dispatch("file.open", &vec![p.display().to_string()], None)
            .unwrap()
    };
    open(&png);
    {
        let ed = a.rt.editor.borrow();
        let t = ed.text().to_string();
        assert!(t.starts_with("sunset.png: PNG picture, 640 × 480, "), "{t}");
        assert!(ed.buffer().path.is_none(), "no path, so :w can't write it");
        let line = ed.text().char_to_line(ed.selection().primary().head);
        let cursor_line = ed.text().line(line).to_string();
        // (by name: Windows' temp folder can be spelled two ways)
        assert!(cursor_line.contains("sunset.png"), "{cursor_line}");
        assert!(!cursor_line.starts_with("sunset"), "opener: {cursor_line}");
        assert!(!ed.buffer().unsaved(), "closing doesn't ask");
    }
    // the same picture again: the same buffer
    let n = a.rt.editor.borrow().buffers.len();
    open(&png);
    assert_eq!(a.rt.editor.borrow().buffers.len(), n);
    let _ = a.rt.dispatch("file.save", &vec![], None);
    assert_eq!(std::fs::read(&png).unwrap(), bytes, "untouched");

    open(&jpg);
    assert!(a
        .rt
        .editor
        .borrow()
        .text()
        .to_string()
        .contains("JPEG picture, 120 × 90"));
    open(&blob);
    assert!(a
        .rt
        .editor
        .borrow()
        .text()
        .to_string()
        .starts_with("data.bin: not text, 5 bytes"));
    let _ = std::fs::remove_dir_all(&dir);
}
