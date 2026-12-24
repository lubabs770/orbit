//! Real terminals (`:term`) through the real keymap and real programs.
use std::time::Duration;

use orbit::app::{default_runtime_dir, App, AppOptions};
use orbit_core::{Key, Mode};

fn app() -> App {
    App::new(AppOptions {
        clean: true,
        config_dir: None,
        runtime_dir: default_runtime_dir(),
        palette: None,
    })
    .unwrap()
}

fn feed(app: &App, keys: &str) {
    for k in Key::parse_seq(keys).unwrap() {
        app.handle_key(k);
    }
}

fn text(app: &App) -> String {
    app.rt.editor.borrow().text().to_string()
}

fn wait(app: &App, what: &str, f: impl Fn(&App) -> bool) {
    let ok = app.wait_until(Duration::from_secs(20), f);
    assert!(ok, "waited for {what}: {:?} / {:?}", screen(app), text(app));
}

/// The focused terminal's rows, right-trimmed.
fn screen(app: &App) -> Vec<String> {
    let ed = app.rt.editor.borrow();
    let Some(s) = &ed.buffer().screen else {
        return vec![];
    };
    s.rows
        .iter()
        .map(|r| r.iter().map(|(s, _)| s.as_str()).collect::<String>())
        .map(|r| r.trim_end().to_string())
        .collect()
}

#[test]
fn a_command_runs_and_leaves_its_output_as_text() {
    let a = app();
    feed(&a, ":term echo hello<ret>");
    assert_eq!(a.rt.editor.borrow().buffer().name(), "*echo hello*");
    wait(&a, "the exit", |a| text(a).contains("[exited 0]"));
    assert!(text(&a).contains("hello"), "{:?}", text(&a));
    let ed = a.rt.editor.borrow();
    assert_eq!(ed.mode, Mode::Normal);
    let b = ed.buffer();
    assert!(!b.live && b.screen.is_none() && !b.unsaved());
}

#[cfg(unix)]
mod unix {
    use super::*;
    use orbit::terminal::{Mouse, MouseKind};
    use orbit_core::theme::Color;

    fn open(app: &App, cmd: &str) {
        app.rt
            .dispatch("terminal.open", &vec![cmd.to_string()], None)
            .unwrap();
        app.sync_terminals();
    }

    fn shows(app: &App, want: &str) -> bool {
        screen(app).iter().any(|r| r.contains(want))
    }

    #[test]
    fn keys_go_to_the_program_until_the_escape_key() {
        let a = app();
        open(&a, "stty -echo; echo ready; cat -v");
        wait(&a, "ready", |a| shows(a, "ready"));
        // esc and : are the program's; the mode doesn't change
        feed(&a, "<esc>:<ret>");
        wait(&a, "both keys", |a| shows(a, "^[:"));
        assert_eq!(a.rt.editor.borrow().mode, Mode::Insert);
        assert!(a.rt.editor.borrow().prompt.is_none());
        feed(&a, "<C-\\>");
        assert_eq!(a.rt.editor.borrow().mode, Mode::Normal);
        assert!(a.rt.editor.borrow().buffer().screen.is_none());
        assert!(text(&a).contains("ready"));
        feed(&a, "i");
        assert!(shows(&a, "ready"), "live again: {:?}", screen(&a));
    }

    #[test]
    fn colours_on_screen_and_in_the_text() {
        let a = app();
        open(
            &a,
            "printf 'a\\033[31mred\\033[0m \\033[38;2;1;2;3mrgb\\033[0m 漢x\\n'; cat",
        );
        wait(&a, "the text", |a| shows(a, "ared rgb 漢x"));
        {
            let ed = a.rt.editor.borrow();
            let row = &ed.buffer().screen.as_ref().unwrap().rows[0];
            assert_eq!(row[0].1.fg, None);
            assert_eq!(row[1].1.fg, Some(Color::Indexed(1)));
            assert_eq!(row[5].1.fg, Some(Color::Rgb(1, 2, 3)));
            assert_eq!((row[9].0.as_str(), row[10].0.as_str()), ("漢", ""));
        }
        feed(&a, "<C-\\>");
        let ed = a.rt.editor.borrow();
        let spans: Vec<_> = ed
            .buffer()
            .colors
            .iter()
            .map(|(f, t, s)| (*f, *t, s.fg.unwrap()))
            .collect();
        assert_eq!(
            spans,
            [(1, 4, Color::Indexed(1)), (5, 8, Color::Rgb(1, 2, 3))]
        );
    }

    #[test]
    fn the_program_sees_a_real_terminal_and_its_size() {
        let a = app();
        open(
            &a,
            "trap 'stty size' WINCH; echo $TERM; stty size; while :; do sleep 0.05; done",
        );
        wait(&a, "TERM", |a| shows(a, "xterm-256color"));
        // half of the default 24 rows
        wait(&a, "the size", |a| shows(a, "12 80"));
        let (view, area) = {
            let ed = a.rt.editor.borrow();
            let r = orbit_core::Rect {
                x: 0,
                y: 0,
                w: 50,
                h: 9,
            };
            (ed.focus, r)
        };
        assert!(a
            .terminals
            .borrow_mut()
            .resize(&a.rt.editor.borrow(), area, &[(view, area)]));
        wait(&a, "the new size", |a| shows(a, "9 50"));
        assert_eq!(screen(&a).len(), 9);
    }

    #[test]
    fn normal_mode_has_the_scrollback_where_the_screen_was() {
        let a = app();
        open(&a, "seq 1 100; printf 'prompt> '; cat");
        wait(&a, "the prompt", |a| shows(a, "prompt>"));
        let top = a.rt.editor.borrow().buffer().screen.as_ref().unwrap().top;
        assert_eq!(screen(&a)[0], (top + 1).to_string());
        feed(&a, "<C-\\>");
        {
            let ed = a.rt.editor.borrow();
            assert_eq!(ed.view().scroll.0, top);
            let t = ed.text();
            assert_eq!(t.line(0).to_string(), "1\n");
            let at = ed.selection().primary().cursor(t.slice(..));
            assert_eq!(at, t.len_chars() - 1, "after the prompt");
        }
        feed(&a, "ggxy");
        assert_eq!(
            a.rt.editor.borrow().registers[&'"'],
            vec!["1\n".to_string()]
        );
        // back to typing: at the bottom again
        feed(&a, "ihey<ret>");
        wait(&a, "cat", |a| {
            screen(a).iter().filter(|r| r.contains("hey")).count() == 2
        });
    }

    #[test]
    fn a_shells_window_closes_with_it() {
        let a = app();
        let (views, buffers) = {
            let ed = a.rt.editor.borrow();
            (ed.views.len(), ed.buffers.len())
        };
        feed(&a, ":term<ret>");
        assert_eq!(a.rt.editor.borrow().views.len(), views + 1);
        wait(&a, "a prompt", |a| screen(a).iter().any(|r| !r.is_empty()));
        feed(&a, "exit<ret>");
        wait(&a, "the window to close", |a| {
            a.rt.editor.borrow().views.len() == views
        });
        let ed = a.rt.editor.borrow();
        assert_eq!(ed.buffers.len(), buffers);
        assert_eq!(ed.mode, Mode::Normal);
    }

    #[test]
    fn closing_the_buffer_stops_a_program_that_ignores_hangups() {
        let a = app();
        open(
            &a,
            "trap '' HUP; echo pid=$$=; while :; do sleep 0.05; done",
        );
        wait(&a, "the pid", |a| shows(a, "pid="));
        let row = screen(&a).into_iter().find(|r| r.contains("pid=")).unwrap();
        let pid: i32 = row.split('=').nth(1).unwrap().parse().unwrap();
        // SAFETY: signal 0 only asks whether the process exists.
        let alive = || unsafe { libc_kill(pid, 0) == 0 };
        assert!(alive());
        feed(&a, "<C-\\>:bc<ret>");
        wait(&a, "the program to end", |_| !alive());
    }

    extern "C" {
        #[link_name = "kill"]
        fn libc_kill(pid: i32, sig: i32) -> i32;
    }

    #[test]
    fn paste_is_marked_when_the_program_asks() {
        let a = app();
        open(&a, "printf '\\033[?2004hok\\n'; cat -v");
        wait(&a, "ok", |a| shows(a, "ok"));
        a.paste("one");
        feed(&a, "<ret>");
        wait(&a, "the marks", |a| shows(a, "^[[200~one^[[201~"));
    }

    #[test]
    fn mouse_reports_scrolling_and_selecting() {
        let a = app();
        open(&a, "seq 1 50; echo end; cat");
        wait(&a, "end", |a| shows(a, "end"));
        let view = a.rt.editor.borrow().focus;
        let m = |kind, col, row| {
            a.terminal_mouse(Mouse {
                view,
                col,
                row,
                kind,
                shift: false,
                alt: false,
                ctrl: false,
            })
        };
        let first = screen(&a)[0].parse::<i32>().unwrap();
        assert!(m(MouseKind::Scroll(true), 0, 0));
        assert_eq!(screen(&a)[0].parse::<i32>().unwrap(), first - 3);
        // dragging over the first two rows selects them, in normal mode
        m(MouseKind::Down(0), 0, 0);
        m(MouseKind::Drag(0), 0, 1);
        let ed = a.rt.editor.borrow();
        assert_eq!(ed.mode, Mode::Normal);
        let r = ed.selection().primary();
        let got = ed.text().slice(r.from()..r.to()).to_string();
        assert!(got.starts_with(&format!("{}\n", first - 3)), "{got:?}");
        drop(ed);
        assert!(!m(MouseKind::Drag(0), 0, 2), "the editor's from here on");
    }

    #[test]
    fn output_after_you_stopped_to_read_is_there_at_the_end() {
        let a = app();
        open(&a, "echo one; read x; echo two");
        wait(&a, "one", |a| shows(a, "one"));
        feed(&a, "<ret><C-\\>gg");
        wait(&a, "the exit", |a| text(a).contains("two\n[exited 0]"));
        assert_eq!(a.rt.editor.borrow().selection().primary().from(), 0);
    }

    #[test]
    fn the_keys_overlay_leaves_out_what_you_type_here() {
        let a = app();
        feed(&a, ":show-keys<ret>:ab<esc>");
        assert_eq!(a.key_label().unwrap(), ":ab  esc");
        open(&a, "cat");
        feed(&a, "secret<ret><C-\\>");
        assert_eq!(a.key_label().unwrap(), ":ab  esc  enter  ctrl-\\");
        feed(&a, ":show-keys<ret>");
        assert_eq!(a.key_label(), None);
    }

    #[test]
    fn a_terminal_elsewhere_stays_live() {
        let a = app();
        open(&a, "read x; echo got $x; cat");
        let buf = a.rt.editor.borrow().buffer().id;
        feed(&a, "hi<ret><C-\\><C-w>w");
        assert_ne!(a.rt.editor.borrow().buffer().id, buf);
        wait(&a, "the other window", |a| {
            let ed = a.rt.editor.borrow();
            let s = ed.buffers[&buf].screen.as_ref();
            s.is_some_and(|s| {
                s.rows.iter().any(|r| {
                    let r: String = r.iter().map(|c| c.0.as_str()).collect();
                    r.contains("got hi")
                })
            })
        });
        // its text is for `orbit ctl` and agents, on request
        a.terminals
            .borrow_mut()
            .sync_text(&mut a.rt.editor.borrow_mut());
        let ed = a.rt.editor.borrow();
        assert!(ed.buffers[&buf].text.to_string().contains("got hi"));
    }
}
