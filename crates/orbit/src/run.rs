//! The terminal main loop: one thread owns the editor; input and socket
//! threads only send messages to it.

use std::io::{stdout, Write};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use orbit_tui::input::{to_key, to_mouse};
use orbit_tui::ratatui::backend::CrosstermBackend;
use orbit_tui::ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
    EnableFocusChange, EnableMouseCapture, Event,
};
use orbit_tui::ratatui::crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use orbit_tui::ratatui::crossterm::{cursor, execute};
use orbit_tui::ratatui::Terminal;
use orbit_tui::render::DrawInfo;
use orbit_tui::{draw, Frame, Trail};

use crate::app::{App, AppOptions};
use crate::rpc::{default_endpoint, Server};

enum AppEvent {
    Input(Event),
    Socket,
}

/// Puts the terminal back. Safe to call more than once and from a panic.
pub fn restore_terminal() {
    let _ = execute!(
        stdout(),
        DisableMouseCapture,
        DisableBracketedPaste,
        DisableFocusChange,
        LeaveAlternateScreen,
        cursor::Show
    );
    let _ = disable_raw_mode();
}

pub fn run(files: &[PathBuf], clean: bool) -> Result<(), String> {
    enable_raw_mode().map_err(|e| format!("cannot use this terminal: {e}"))?;
    // From here on, any panic puts the terminal back first.
    crate::recovery::install_panic_hook(restore_terminal);
    // Ask for the palette before any thread reads input.
    let palette = orbit_tui::palette::query(Duration::from_millis(150));
    let app = App::new(AppOptions {
        clean,
        config_dir: crate::app::default_config_dir(),
        runtime_dir: crate::app::default_runtime_dir(),
        palette,
    })
    .inspect_err(|_| restore_terminal())?;
    crate::recovery::watch_editor(Rc::downgrade(&app.rt.editor));
    app.open_files(files);
    let recovered = crate::recovery::list(&crate::recovery::recovery_dir()).len();
    if recovered > 0 {
        app.rt
            .editor
            .borrow_mut()
            .info(format!("found {recovered} unsaved buffer(s) from a crash: :recover to open, :recover-clear to discard"));
    }

    let mouse = app.rt.editor.borrow().options.mouse;
    let setup = execute!(
        stdout(),
        EnterAlternateScreen,
        EnableBracketedPaste,
        EnableFocusChange,
        cursor::Hide
    )
    .and_then(|_| {
        if mouse {
            execute!(stdout(), EnableMouseCapture)
        } else {
            Ok(())
        }
    });
    if let Err(e) = setup {
        restore_terminal();
        return Err(e.to_string());
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| main_loop(&app)));
    restore_terminal();
    match result {
        Ok(r) => r,
        Err(panic) => {
            // The editor borrow held by the panicking command is released now.
            crate::recovery::save_after_unwind(&app.rt.editor);
            std::panic::resume_unwind(panic)
        }
    }
}

fn main_loop(app: &App) -> Result<(), String> {
    let (tx, rx) = mpsc::channel::<AppEvent>();

    let endpoint = default_endpoint();
    {
        // shell jobs wake the loop like the socket does
        let job_tx = std::sync::Mutex::new(tx.clone());
        app.shell.borrow_mut().jobs.set_wake(Arc::new(move || {
            if let Ok(t) = job_tx.lock() {
                let _ = t.send(AppEvent::Socket);
            }
        }));
    }
    {
        let proc_tx = std::sync::Mutex::new(tx.clone());
        app.procs.borrow_mut().set_wake(Arc::new(move || {
            if let Ok(t) = proc_tx.lock() {
                let _ = t.send(AppEvent::Socket);
            }
        }));
    }
    {
        let agent_tx = std::sync::Mutex::new(tx.clone());
        app.agents.borrow_mut().set_wake(Arc::new(move || {
            if let Ok(t) = agent_tx.lock() {
                let _ = t.send(AppEvent::Socket);
            }
        }));
    }
    {
        let git_tx = std::sync::Mutex::new(tx.clone());
        app.git.borrow_mut().set_wake(Arc::new(move || {
            if let Ok(t) = git_tx.lock() {
                let _ = t.send(AppEvent::Socket);
            }
        }));
    }
    {
        let lsp_tx = std::sync::Mutex::new(tx.clone());
        app.lsp.borrow_mut().set_wake(Arc::new(move || {
            if let Ok(t) = lsp_tx.lock() {
                let _ = t.send(AppEvent::Socket);
            }
        }));
    }
    let wake_tx = std::sync::Mutex::new(tx.clone());
    let mut server = match Server::start(
        &endpoint,
        Arc::new(move || {
            if let Ok(t) = wake_tx.lock() {
                let _ = t.send(AppEvent::Socket);
            }
        }),
    ) {
        Ok(s) => {
            // Children (shells, agents) find this instance through
            // ORBIT_SOCKET; only set once something is really listening.
            std::env::set_var("ORBIT_SOCKET", &endpoint);
            Some(s)
        }
        Err(e) => {
            app.rt
                .editor
                .borrow_mut()
                .error(format!("state socket unavailable: {e}"));
            None
        }
    };

    let input_tx = tx;
    std::thread::spawn(move || loop {
        match event::read() {
            Ok(ev) => {
                if input_tx.send(AppEvent::Input(ev)).is_err() {
                    return;
                }
            }
            Err(_) => return,
        }
    });

    let mut terminal = Terminal::new(CrosstermBackend::new(stdout())).map_err(|e| e.to_string())?;
    let (len, ms) = {
        let o = &app.rt.editor.borrow().options;
        (o.cursor_trail_len, o.cursor_trail_ms)
    };
    let mut trail = Trail::new(len, Duration::from_millis(ms));
    let mut info = DrawInfo::default();
    let mut last_cursor: Option<(u16, u16)> = None;
    let mut pending_since: Option<Instant> = None;
    let mut dirty = true;

    loop {
        if dirty {
            let now = Instant::now();
            let picker = app.picker_view();
            let which_key = {
                let ed = app.rt.editor.borrow();
                let delay = Duration::from_millis(ed.options.which_key_delay_ms);
                let matches = ed
                    .prompt
                    .as_ref()
                    .map(|p| p.matches.clone())
                    .unwrap_or_default();
                match (ed.options.which_key, pending_since, ed.pending_choices()) {
                    // `Tab` at the `:` prompt: what it can complete to
                    _ if !matches.is_empty() => Some(matches),
                    (true, Some(t), Some(choices)) if now.duration_since(t) >= delay => Some(
                        choices
                            .into_iter()
                            .map(|(k, d)| (k.to_string(), d))
                            .collect(),
                    ),
                    _ => None,
                }
            };
            let focus = app.rt.editor.borrow().focus;
            let (l, r) = app.rt.statusline(focus);
            let seg = |v: Vec<orbit_lua::Span>| v.into_iter().map(|s| (s.text, s.style)).collect();
            let statusline = (seg(l), seg(r));
            let ed = app.rt.editor.borrow();
            let frame = Frame {
                editor: &ed,
                statusline,
                which_key,
                picker: picker.as_ref(),
                trail: Some(&trail),
                now,
            };
            terminal
                .draw(|f| {
                    let area = f.area();
                    info = draw(f.buffer_mut(), area, &frame);
                })
                .map_err(|e| e.to_string())?;
            drop(ed);
            if let (Some(prev), Some(cur)) = (last_cursor, info.cursor) {
                if prev != cur {
                    trail.on_cursor_move(prev, cur, now);
                }
            }
            last_cursor = info.cursor.or(last_cursor);
            dirty = false;
        }

        let animating = trail.active(Instant::now());
        let waiting_which_key = pending_since.is_some() && app.rt.editor.borrow().options.which_key;
        let tick = app.next_tick();
        let msg = if let (Some(due), false) = (tick, animating || waiting_which_key) {
            match rx.recv_timeout(due.saturating_duration_since(Instant::now())) {
                Ok(m) => Some(m),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    app.tick(Instant::now());
                    None
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
            }
        } else if animating || waiting_which_key {
            match rx.recv_timeout(Duration::from_millis(16)) {
                Ok(m) => Some(m),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    dirty = true;
                    None
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
            }
        } else {
            match rx.recv() {
                Ok(m) => Some(m),
                Err(_) => return Ok(()),
            }
        };

        let mut scrolled = false;
        if let Some(msg) = msg {
            dirty = true;
            if let AppEvent::Input(Event::Mouse(m)) = &msg {
                scrolled = matches!(
                    m.kind,
                    event::MouseEventKind::ScrollUp | event::MouseEventKind::ScrollDown
                );
            }
            match msg {
                AppEvent::Input(Event::Key(k)) => {
                    if let Some(key) = to_key(k) {
                        app.handle_key(key);
                        // output held back during insert mode goes in on <esc>
                        app.poll();
                    }
                }
                AppEvent::Input(Event::Mouse(m)) => {
                    if let Some(action) = to_mouse(m, &info.views) {
                        app.mouse(action);
                    }
                }
                AppEvent::Input(Event::Paste(s)) => app.paste(&s),
                AppEvent::Input(Event::FocusGained) => {
                    // files may have changed in git meanwhile
                    app.git.borrow_mut().refresh_all(&app.rt);
                    app.poll();
                }
                AppEvent::Input(_) => {} // resize, focus lost: just redraw
                AppEvent::Socket => {
                    app.poll();
                }
            }
        }
        if let Some(s) = server.as_mut() {
            s.poll(&app.rt);
        }
        app.tick(Instant::now());

        let mut ed = app.rt.editor.borrow_mut();
        if ed.should_quit {
            return Ok(());
        }
        pending_since = match (ed.pending_keys.is_empty(), pending_since) {
            (true, _) => None,
            (false, Some(t)) => Some(t),
            (false, None) => Some(Instant::now()),
        };
        let focus = ed.focus;
        // a mouse scroll moves the view, not the cursor
        if let Some((_, r, _)) = info
            .views
            .iter()
            .find(|(v, _, _)| *v == focus)
            .filter(|_| !scrolled)
        {
            let area = orbit_core::Rect {
                x: r.x,
                y: r.y,
                w: r.width,
                h: r.height,
            };
            ed.ensure_cursor_visible(focus, area);
        }
        drop(ed);
        let _ = stdout().flush();
    }
}
