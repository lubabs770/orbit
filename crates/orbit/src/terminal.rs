//! Real terminals (`:term`): shells, vim, htop, fzf.
//!
//! - `alacritty_terminal` runs the program, parses its output and keeps the
//!   scrollback; Orbit draws the cells (`Buffer::screen`) and sends keys.
//! - In insert mode every key goes to the program, except the one in the
//!   `terminal_escape` option (`<C-\>`), which goes to normal mode.
//! - In normal mode the buffer's text is a copy of the scrollback, taken
//!   when you got there: move, search and yank as usual. Insert mode is the
//!   live terminal again. A terminal you aren't in stays live.
//! - Editable, line-based program buffers are the other kind: `process.rs`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
#[cfg(unix)]
use std::{thread::JoinHandle, time::Duration};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{Color as TermColor, NamedColor, Rgb};
use orbit_core::editor::{BufferId, Screen};
use orbit_core::theme::{modifier, Background, Color, Style, TermPalette};
use orbit_core::{Editor, Key, KeyCode, Mode, Rect, Rope, Selection, ViewId};
use orbit_lua::Runtime;

pub const COMMANDS: &[(&str, &str)] = &[(
    "terminal.open",
    "open a terminal: terminal.open [command] (default: your shell)",
)];

/// How long a hung-up program gets before it is killed (Windows closes the
/// console, which ends what runs in it).
#[cfg(unix)]
const GRACE: Duration = Duration::from_millis(300);

#[derive(Clone)]
struct Proxy {
    buffer: BufferId,
    tx: Sender<(BufferId, Event)>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl EventListener for Proxy {
    fn send_event(&self, event: Event) {
        let _ = self.tx.send((self.buffer, event));
        (self.wake)();
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Size {
    cols: usize,
    rows: usize,
}

impl Size {
    fn of(r: Rect) -> Size {
        Size {
            cols: (r.w as usize).max(2),
            rows: (r.h as usize).max(1),
        }
    }

    fn window(self) -> WindowSize {
        WindowSize {
            num_lines: self.rows as u16,
            num_cols: self.cols as u16,
            cell_width: 0,
            cell_height: 0,
        }
    }
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

struct Terminal {
    term: Arc<FairMutex<Term<Proxy>>>,
    tx: EventLoopSender,
    /// Finishes once the PTY is dropped, which hangs up and waits.
    #[cfg(unix)]
    pty: JoinHandle<()>,
    #[cfg(unix)]
    pid: u32,
    size: Size,
    /// Your shell, not a command you gave: its window closes with it.
    shell: bool,
    status: Option<std::process::ExitStatus>,
    /// In normal mode: the buffer's text is what you see.
    reading: bool,
    /// Something changed since `Buffer::screen` was made.
    dirty: bool,
    /// ... and since the text was copied.
    stale: bool,
}

impl Terminal {
    fn send(&mut self, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        let mut term = self.term.lock();
        if term.grid().display_offset() != 0 {
            term.scroll_display(Scroll::Bottom);
            self.dirty = true;
        }
        drop(term);
        let _ = self.tx.send(Msg::Input(bytes.into()));
    }

    /// Hangs up, then kills the program if it's still there.
    fn close(self) {
        let _ = self.tx.send(Msg::Shutdown);
        #[cfg(unix)]
        std::thread::spawn(move || {
            std::thread::sleep(GRACE);
            // still running means not waited for yet, so the pid is ours
            if !self.pty.is_finished() {
                crate::jobs::kill_tree(self.pid);
            }
        });
    }
}

pub struct Terminals {
    map: HashMap<BufferId, Terminal>,
    tx: Sender<(BufferId, Event)>,
    rx: Receiver<(BufferId, Event)>,
    wake: Arc<dyn Fn() + Send + Sync>,
    woken: Arc<AtomicBool>,
    palette: Option<TermPalette>,
    /// The windows' area, for a new terminal's size.
    area: Rect,
    /// Where the left button went down: view, line, column.
    pressed: Option<(ViewId, usize, usize)>,
}

impl Terminals {
    pub fn new(palette: Option<TermPalette>) -> Terminals {
        let (tx, rx) = channel();
        Terminals {
            map: HashMap::new(),
            tx,
            rx,
            wake: Arc::new(|| {}),
            woken: Arc::default(),
            palette,
            area: Rect {
                x: 0,
                y: 0,
                w: 80,
                h: 24,
            },
            pressed: None,
        }
    }

    pub fn set_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        let woken = self.woken.clone();
        self.wake = Arc::new(move || {
            if !woken.swap(true, Ordering::AcqRel) {
                wake();
            }
        });
    }

    /// Runs `command` (default: your shell) in a terminal in a new split.
    pub fn open(&mut self, ed: &mut Editor, command: &str) -> Result<BufferId, String> {
        let command = command.trim();
        let cwd = crate::shell::buffer_cwd(ed, ed.buffer().id);
        let shell = std::env::var(if cfg!(windows) { "COMSPEC" } else { "SHELL" })
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| if cfg!(windows) { "cmd" } else { "/bin/sh" }.into());
        let args = match (command, cfg!(windows)) {
            ("", _) => vec![],
            (c, true) => vec!["/C".into(), c.into()],
            (c, false) => vec!["-c".into(), c.into()],
        };
        let title = match command {
            "" => std::path::Path::new(&shell)
                .file_stem()
                .map_or(shell.clone(), |n| n.to_string_lossy().into_owned()),
            c => c.to_string(),
        };
        let env = [
            ("TERM", "xterm-256color"),
            ("COLORTERM", "truecolor"),
            // not the outer terminal: its images and shortcuts don't work here
            ("TERM_PROGRAM", "orbit"),
            ("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION")),
        ];
        let options = tty::Options {
            shell: Some(tty::Shell::new(shell, args)),
            working_directory: Some(cwd.clone()),
            drain_on_exit: true,
            env: env.map(|(k, v)| (k.into(), v.into())).into(),
            // cmd parses its own command line
            #[cfg(windows)]
            escape_args: false,
        };

        ed.split_for_output()?;
        let size = ed
            .layout
            .compute(self.area)
            .iter()
            .find(|p| p.view == ed.focus)
            .map_or(Size::of(self.area), |p| Size::of(p.rect));
        let pty = match tty::new(&options, size.window(), 0) {
            Ok(p) => p,
            Err(e) => {
                let _ = ed.close_view();
                return Err(format!("terminal: {e}"));
            }
        };
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            // other programs Orbit starts must not hold this terminal open
            // SAFETY: plain fcntl on an fd `pty` owns.
            unsafe { libc::fcntl(pty.file().as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
        }
        #[cfg(unix)]
        let pid = pty.child().id();

        let buf = ed.new_buffer(Rope::new(), None);
        let proxy = Proxy {
            buffer: buf,
            tx: self.tx.clone(),
            wake: self.wake.clone(),
        };
        let term = Arc::new(FairMutex::new(Term::new(
            Config::default(),
            &size,
            proxy.clone(),
        )));
        let looped = EventLoop::new(term.clone(), proxy, pty, true, false);
        let event_loop = match looped {
            Ok(l) => l,
            Err(e) => {
                ed.buffers.remove(&buf);
                let _ = ed.close_view();
                return Err(format!("terminal: {e}"));
            }
        };
        ed.show_buffer(buf);
        let b = ed.buffers.get_mut(&buf).expect("just made");
        b.kind = Some("terminal".into());
        b.title = Some(format!("*{title}*"));
        b.live = true;
        b.cwd = Some(cwd);
        let tx = event_loop.channel();
        let closer = std::thread::spawn(move || drop(event_loop.spawn().join()));
        #[cfg(not(unix))]
        drop(closer); // it runs on by itself
        self.map.insert(
            buf,
            Terminal {
                term,
                tx,
                #[cfg(unix)]
                pty: closer,
                #[cfg(unix)]
                pid,
                size,
                shell: command.is_empty(),
                status: None,
                reading: false,
                dirty: true,
                stale: true,
            },
        );
        Ok(buf)
    }

    /// The live terminal that gets what you type, if you're in one.
    pub fn typing(&self, ed: &Editor) -> Option<BufferId> {
        let buf = ed.buffer().id;
        (ed.mode == Mode::Insert && ed.prompt.is_none() && self.map.contains_key(&buf))
            .then_some(buf)
    }

    pub fn key(&mut self, buf: BufferId, key: &Key) {
        if let Some(t) = self.map.get_mut(&buf) {
            let app_cursor = t.term.lock().mode().contains(TermMode::APP_CURSOR);
            t.send(encode(key, app_cursor));
        }
    }

    pub fn paste(&mut self, buf: BufferId, text: &str) {
        if let Some(t) = self.map.get_mut(&buf) {
            let bracketed = t.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
            t.send(paste_bytes(text, bracketed));
        }
    }

    /// Applies what the terminals sent; closes those whose buffer is gone.
    pub fn poll(&mut self, ed: &mut Editor) -> bool {
        self.woken.store(false, Ordering::Release);
        let mut any = false;
        let gone: Vec<BufferId> = self
            .map
            .keys()
            .filter(|b| !ed.buffers.contains_key(b))
            .copied()
            .collect();
        for b in gone {
            self.map.remove(&b).expect("listed").close();
            any = true;
        }
        while let Ok((buf, event)) = self.rx.try_recv() {
            let Some(t) = self.map.get_mut(&buf) else {
                continue;
            };
            any = true;
            let reply = |t: &Terminal, s: String| {
                let _ = t.tx.send(Msg::Input(s.into_bytes().into()));
            };
            match event {
                Event::Wakeup => {
                    t.dirty = true;
                    t.stale = true;
                }
                Event::PtyWrite(s) => reply(t, s),
                Event::ColorRequest(i, f) => {
                    if let Some((r, g, b)) = answer_color(i, ed, self.palette) {
                        reply(t, f(Rgb { r, g, b }));
                    }
                }
                Event::ClipboardStore(_, s) => {
                    let osc52 = std::env::var_os("ORBIT_SOCKET").is_some();
                    if let Err(e) = crate::clipboard::copy(&s, osc52) {
                        ed.error(e);
                    }
                }
                Event::ChildExit(s) => t.status = Some(s),
                // after the last output
                Event::Exit => {
                    let t = self.map.remove(&buf).expect("exists");
                    finish(ed, buf, &t);
                }
                _ => {}
            }
        }
        any
    }

    /// Brings every buffer up to date with its terminal: the screen, or the
    /// text while you're in normal mode there.
    pub fn sync(&mut self, ed: &mut Editor) {
        for (buf, t) in &mut self.map {
            if !ed.buffers.contains_key(buf) {
                continue; // closed; `poll` stops it
            }
            let reading = ed.view().buffer == *buf && ed.mode != Mode::Insert;
            if reading && !t.reading {
                let snap = copy_text(ed, *buf, t);
                let v = ed.view_mut();
                v.selection = Selection::point(snap.cursor);
                v.scroll = (snap.top, 0);
                ed.buffers.get_mut(buf).expect("checked").screen = None;
            } else if !reading && (t.reading || t.dirty) {
                let mut term = t.term.lock();
                if t.reading {
                    term.scroll_display(Scroll::Bottom);
                }
                let s = screen(&term);
                drop(term);
                ed.buffers.get_mut(buf).expect("checked").screen = Some(s);
                t.dirty = false;
            }
            t.reading = reading;
        }
    }

    /// Updates the text of live terminals, for readers other than you
    /// (`orbit ctl`, agents).
    pub fn sync_text(&mut self, ed: &mut Editor) {
        for (buf, t) in &mut self.map {
            if t.stale && !t.reading && ed.buffers.contains_key(buf) {
                copy_text(ed, *buf, t);
            }
        }
    }

    /// Fits terminals to their windows; `true` if one changed.
    pub fn resize(&mut self, ed: &Editor, area: Rect, views: &[(ViewId, Rect)]) -> bool {
        self.area = area;
        let mut changed = false;
        for (buf, t) in &mut self.map {
            // shown twice: the focused window decides
            let Some((_, r)) = views
                .iter()
                .filter(|(v, _)| ed.views.get(v).is_some_and(|v| v.buffer == *buf))
                .min_by_key(|(v, _)| (*v != ed.focus, *v))
            else {
                continue;
            };
            let size = Size::of(*r);
            if size != t.size {
                t.size = size;
                t.term.lock().resize(size);
                let _ = t.tx.send(Msg::Resize(size.window()));
                t.dirty = true;
                t.stale = true;
                changed = true;
            }
        }
        changed
    }

    /// A mouse event over a live terminal; `None` if it isn't one.
    pub fn mouse(&mut self, ed: &Editor, m: &Mouse) -> Option<MouseResult> {
        let buf = ed.views.get(&m.view)?.buffer;
        let t = self.map.get_mut(&buf).filter(|t| !t.reading)?;
        let (mode, top) = {
            let term = t.term.lock();
            let g = term.grid();
            (*term.mode(), g.history_size() - g.display_offset())
        };
        if mode.intersects(TermMode::MOUSE_MODE) && !m.shift {
            let wanted = match m.kind {
                MouseKind::Drag(_) => {
                    mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION)
                }
                MouseKind::Move => mode.contains(TermMode::MOUSE_MOTION),
                _ => true,
            };
            if wanted {
                t.send(mouse_bytes(m, mode.contains(TermMode::SGR_MOUSE)));
            }
            return Some(match m.kind {
                MouseKind::Down(_) => MouseResult::Focus,
                _ => MouseResult::Done,
            });
        }
        Some(match m.kind {
            MouseKind::Down(0) => {
                self.pressed = Some((m.view, top + m.row as usize, m.col as usize));
                MouseResult::Focus
            }
            // selecting: normal mode's job
            MouseKind::Drag(0) => match self.pressed.take() {
                Some((v, line, col)) if v == m.view => MouseResult::Select { line, col },
                _ => MouseResult::Done,
            },
            MouseKind::Scroll(up) => {
                // `less` and friends have no scrollback: arrows, like
                // other terminals
                if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
                    let key = Key {
                        code: if up { KeyCode::Up } else { KeyCode::Down },
                        mods: Default::default(),
                    };
                    let one = encode(&key, mode.contains(TermMode::APP_CURSOR));
                    t.send(one.repeat(3));
                } else {
                    let by = if up { 3 } else { -3 };
                    t.term.lock().scroll_display(Scroll::Delta(by));
                    t.dirty = true;
                }
                MouseResult::Done
            }
            _ => MouseResult::Done,
        })
    }
}

impl Drop for Terminals {
    /// Orbit is quitting: no thread outlives it to finish the job, so ask
    /// every program to stop, wait out the grace period here, then kill
    /// what's left (a program that ignores SIGHUP).
    fn drop(&mut self) {
        let terms: Vec<Terminal> = self.map.drain().map(|(_, t)| t).collect();
        for t in &terms {
            let _ = t.tx.send(Msg::Shutdown);
        }
        #[cfg(unix)]
        {
            let start = std::time::Instant::now();
            while start.elapsed() < GRACE && terms.iter().any(|t| !t.pty.is_finished()) {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            for t in &terms {
                if !t.pty.is_finished() {
                    crate::jobs::kill_tree(t.pid);
                }
            }
        }
    }
}

/// A mouse event, placed in the terminal under it.
pub struct Mouse {
    pub view: ViewId,
    pub col: u16,
    pub row: u16,
    pub kind: MouseKind,
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

/// Buttons: 0 left, 1 middle, 2 right.
#[derive(Clone, Copy, PartialEq)]
pub enum MouseKind {
    Down(u8),
    Up(u8),
    Drag(u8),
    Move,
    /// Up (`true`) or down.
    Scroll(bool),
}

/// What the app should do after a mouse event in a terminal.
#[derive(Debug, PartialEq)]
pub enum MouseResult {
    Done,
    /// Go type in this terminal.
    Focus,
    /// Go to normal mode and select from here to the mouse.
    Select {
        line: usize,
        col: usize,
    },
}

/// The program ended: a shell's window goes with it, a command's output
/// stays as text.
fn finish(ed: &mut Editor, buf: BufferId, t: &Terminal) {
    if ed.buffer().id == buf && ed.mode != Mode::Normal {
        ed.set_mode(Mode::Normal);
    }
    if t.shell {
        close(ed, buf);
        return;
    }
    let snap = copy_text(ed, buf, t);
    // someone reading it keeps their place
    if !t.reading {
        for v in ed.views.values_mut().filter(|v| v.buffer == buf) {
            v.selection = Selection::point(snap.cursor);
            v.scroll = (snap.top, 0);
        }
    }
    let Some(b) = ed.buffers.get_mut(&buf) else {
        return;
    };
    b.screen = None;
    b.live = false;
    let code = match t.status {
        Some(s) => s.code().map_or(s.to_string(), |c| c.to_string()),
        None => "?".into(),
    };
    // in place of the blank row the cursor was waiting on
    let text = b.text.to_string();
    let text = text.trim_end_matches('\n');
    let gap = if text.is_empty() { "" } else { "\n" };
    let text = format!("{text}{gap}[exited {code}]\n");
    let colors = std::mem::take(&mut b.colors);
    ed.set_transcript(buf, Rope::from_str(&text), colors);
}

/// Closes the buffer and the windows showing it.
fn close(ed: &mut Editor, buf: BufferId) {
    let focus = ed.focus;
    let shown: Vec<ViewId> = ed
        .views
        .values()
        .filter(|v| v.buffer == buf)
        .map(|v| v.id)
        .collect();
    for v in shown {
        ed.focus = v;
        if ed.close_view().is_err() {
            // the last window: it shows another buffer instead
            let _ = ed.run_native("buffer.close", &vec![]);
        }
    }
    ed.buffers.remove(&buf);
    if ed.views.contains_key(&focus) {
        ed.focus = focus;
    }
}

struct Snap {
    /// The cursor's char offset, and the first line on screen.
    cursor: usize,
    top: usize,
}

/// Puts the scrollback and screen into the buffer's text.
// ponytail: a line the terminal wrapped stays two lines (rows match the
// screen that way); join them on yank if that gets in the way
fn copy_text(ed: &mut Editor, buf: BufferId, t: &Terminal) -> Snap {
    let term = t.term.lock();
    let (grid, colors) = (term.grid(), term.colors());
    let (history, cols) = (grid.history_size(), grid.columns());
    let at = grid.cursor.point;
    let mut text = String::new();
    let mut chars = 0;
    let mut spans: Vec<(usize, usize, Style)> = Vec::new();
    let mut cursor = 0;
    // up to the last row with something on it, or the cursor's
    let mut kept = (0, 0);
    for l in -(history as i32)..grid.screen_lines() as i32 {
        let row = &grid[Line(l)];
        let here = l == at.line.0;
        let used = (0..cols)
            .rev()
            .find(|c| !matches!(row[Column(*c)].c, ' ' | '\t'))
            .map_or(0, |c| c + 1);
        for c in 0..used.max(if here { at.column.0 } else { 0 }) {
            if here && c == at.column.0 {
                cursor = chars;
            }
            let (sym, st) = cell(&row[Column(c)], colors);
            let n = sym.chars().count();
            if st != Style::default() && n > 0 {
                match spans.last_mut() {
                    Some((_, to, s)) if *to == chars && *s == st => *to += n,
                    _ => spans.push((chars, chars + n, st)),
                }
            }
            text.push_str(&sym);
            chars += n;
        }
        if here && at.column.0 >= used {
            cursor = chars;
        }
        text.push('\n');
        chars += 1;
        if used > 0 || here {
            kept = (text.len(), chars);
        }
    }
    let top = history - grid.display_offset();
    drop(term);
    text.truncate(kept.0);
    spans.retain(|(from, ..)| *from < kept.1);
    ed.set_transcript(buf, Rope::from_str(&text), spans);
    Snap { cursor, top }
}

fn screen(term: &Term<Proxy>) -> Screen {
    let grid = term.grid();
    let off = grid.display_offset();
    let rows = (0..grid.screen_lines())
        .map(|y| {
            let row = &grid[Line(y as i32 - off as i32)];
            (0..grid.columns())
                .map(|x| cell(&row[Column(x)], term.colors()))
                .collect()
        })
        .collect();
    let at = grid.cursor.point;
    let y = at.line.0 as usize + off;
    Screen {
        rows,
        cursor: (term.mode().contains(TermMode::SHOW_CURSOR) && y < grid.screen_lines())
            .then_some((at.column.0, y)),
        top: grid.history_size() - off,
    }
}

/// A cell's text ("" for the second half of a wide character) and style.
fn cell(c: &Cell, colors: &Colors) -> (String, Style) {
    let f = c.flags;
    let sym = if f.contains(Flags::WIDE_CHAR_SPACER) {
        String::new()
    } else if f.contains(Flags::HIDDEN) || c.c.is_control() {
        " ".into() // (a tab is kept as `\t` plus blanks)
    } else {
        let mut s = String::from(c.c);
        s.extend(c.zerowidth().into_iter().flatten());
        s
    };
    let mut modifiers = 0;
    for (flag, m) in [
        (Flags::BOLD, modifier::BOLD),
        (Flags::DIM, modifier::DIM),
        (Flags::ITALIC, modifier::ITALIC),
        (Flags::INVERSE, modifier::REVERSED),
        (Flags::STRIKEOUT, modifier::CROSSED_OUT),
    ] {
        if f.contains(flag) {
            modifiers |= m;
        }
    }
    if f.intersects(Flags::ALL_UNDERLINES) {
        modifiers |= modifier::UNDERLINED;
    }
    let st = Style {
        fg: color(c.fg, colors),
        bg: color(c.bg, colors),
        underline: c.underline_color().and_then(|u| color(u, colors)),
        modifiers,
    };
    (sym, st)
}

/// `None` is the theme's own text or background colour.
fn color(c: TermColor, colors: &Colors) -> Option<Color> {
    let index = match c {
        TermColor::Spec(Rgb { r, g, b }) => return Some(Color::Rgb(r, g, b)),
        TermColor::Indexed(i) => i as usize,
        TermColor::Named(n) => n as usize,
    };
    // a program may have changed the palette
    if let Some(Rgb { r, g, b }) = colors[index] {
        return Some(Color::Rgb(r, g, b));
    }
    if index < 256 {
        return Some(Color::Indexed(index as u8));
    }
    let dim = NamedColor::DimBlack as usize;
    (dim..dim + 8)
        .contains(&index)
        .then(|| Color::Indexed((index - dim) as u8))
}

/// What a program asking for a colour is told (vim and others pick a light
/// or dark scheme by it).
fn answer_color(i: usize, ed: &Editor, palette: Option<TermPalette>) -> Option<(u8, u8, u8)> {
    let rgb = |c: Option<Color>| match c {
        Some(Color::Rgb(r, g, b)) => Some((r, g, b)),
        _ => None,
    };
    if i < 16 {
        return palette.map(|p| p.colors[i]);
    }
    if i == NamedColor::Background as usize {
        let own = match ed.theme.background {
            Background::Color(c) => rgb(Some(c)),
            Background::Terminal => None,
        };
        return own.or(palette.map(|p| p.bg));
    }
    if i == NamedColor::Foreground as usize || i == NamedColor::Cursor as usize {
        return rgb(ed.theme.get("ui.text").fg).or(palette.map(|p| p.fg));
    }
    None
}

/// Without the kitty protocol, `Ctrl-\` arrives as `Ctrl-4` (and `]`, `^`,
/// `_` as 5, 6, 7): the same byte.
pub(crate) fn control_name(c: char) -> char {
    match c {
        '4' => '\\',
        '5' => ']',
        '6' => '^',
        '7' => '_',
        c => c,
    }
}

/// Whether `key` is the `terminal_escape` option's.
pub fn is_escape(ed: &Editor, key: &Key) -> bool {
    let same = |a: &Key, b: &Key| {
        a.mods == b.mods
            && match (a.code, b.code) {
                (KeyCode::Char(x), KeyCode::Char(y)) if a.mods.ctrl => {
                    control_name(x) == control_name(y)
                }
                (x, y) => x == y,
            }
    };
    Key::parse_seq(&ed.options.terminal_escape)
        .is_ok_and(|k| k.first().is_some_and(|want| same(want, key)))
}

/// The bytes a terminal sends for a key (xterm's).
fn encode(key: &Key, app_cursor: bool) -> Vec<u8> {
    let m = key.mods;
    let n = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.ctrl as u8;
    // `ESC [ A`, `ESC O A` in application mode, `ESC [ 1 ; n A` modified
    let letter = |c: char, ss3: bool| match (n, ss3) {
        (1, true) => format!("\x1bO{c}"),
        (1, false) => format!("\x1b[{c}"),
        _ => format!("\x1b[1;{n}{c}"),
    };
    let tilde = |code: u8| match n {
        1 => format!("\x1b[{code}~"),
        _ => format!("\x1b[{code};{n}~"),
    };
    let plain = match key.code {
        KeyCode::Up => return letter('A', app_cursor).into(),
        KeyCode::Down => return letter('B', app_cursor).into(),
        KeyCode::Right => return letter('C', app_cursor).into(),
        KeyCode::Left => return letter('D', app_cursor).into(),
        KeyCode::Home => return letter('H', app_cursor).into(),
        KeyCode::End => return letter('F', app_cursor).into(),
        KeyCode::Delete => return tilde(3).into(),
        KeyCode::PageUp => return tilde(5).into(),
        KeyCode::PageDown => return tilde(6).into(),
        KeyCode::F(f @ 1..=4) => return letter((b'P' + f - 1) as char, true).into(),
        KeyCode::F(f @ 5..=12) => {
            return tilde([15, 17, 18, 19, 20, 21, 23, 24][f as usize - 5]).into()
        }
        KeyCode::F(_) => return vec![],
        KeyCode::Tab if m.shift => "\x1b[Z".into(),
        KeyCode::Tab => "\t".into(),
        KeyCode::Enter => "\r".into(),
        KeyCode::Esc => "\x1b".into(),
        KeyCode::Backspace if m.ctrl => "\x08".into(),
        KeyCode::Backspace => "\x7f".into(),
        KeyCode::Char(c) if m.ctrl => match control_name(c) {
            c @ ('a'..='z' | 'A'..='Z' | '[' | '\\' | ']' | '^' | '_') => {
                ((c as u8 & 0x1f) as char).to_string()
            }
            ' ' | '@' | '2' => "\0".into(),
            '3' => "\x1b".into(),
            '/' => "\x1f".into(),
            '?' | '8' => "\x7f".into(),
            c => c.to_string(),
        },
        KeyCode::Char(c) => c.to_string(),
    };
    let alt = if m.alt { "\x1b" } else { "" };
    format!("{alt}{plain}").into()
}

/// Pasted text: marked as such when the program asked for that, so it
/// isn't run line by line. The text can't end the mark itself.
fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    if bracketed {
        let clean = text.replace('\x1b', "").replace("\r\n", "\n");
        format!("\x1b[200~{clean}\x1b[201~").into()
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into()
    }
}

/// A mouse report: SGR, or the old form (which can't go past column 223).
fn mouse_bytes(m: &Mouse, sgr: bool) -> Vec<u8> {
    let up = matches!(m.kind, MouseKind::Up(_));
    let button = match m.kind {
        MouseKind::Down(b) => b,
        MouseKind::Up(b) if sgr => b,
        MouseKind::Up(_) => 3,
        MouseKind::Drag(b) => 32 + b,
        MouseKind::Move => 35,
        MouseKind::Scroll(up) => 64 + !up as u8,
    };
    let button = button + 4 * m.shift as u8 + 8 * m.alt as u8 + 16 * m.ctrl as u8;
    let (x, y) = (m.col + 1, m.row + 1);
    if sgr {
        let end = if up { 'm' } else { 'M' };
        format!("\x1b[<{button};{x};{y}{end}").into()
    } else if x <= 223 && y <= 223 {
        vec![0x1b, b'[', b'M', 32 + button, 32 + x as u8, 32 + y as u8]
    } else {
        vec![]
    }
}

/// Runs a host command from this module; `None` if `name` isn't ours.
pub fn run(
    rt: &Runtime,
    terminals: &RefCell<Terminals>,
    name: &str,
    args: &orbit_core::Args,
) -> Option<Result<(), String>> {
    if name != "terminal.open" {
        return None;
    }
    let mut ed = rt.editor.borrow_mut();
    let opened = terminals.borrow_mut().open(&mut ed, &args.join(" "));
    Some(opened.map(|_| ed.set_mode(Mode::Insert)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(s: &str, app_cursor: bool) -> String {
        let k = &Key::parse_seq(s).unwrap()[0];
        String::from_utf8(encode(k, app_cursor)).unwrap()
    }

    #[test]
    fn keys_as_xterm_sends_them() {
        for (key, want) in [
            ("a", "a"),
            ("é", "é"),
            ("<C-c>", "\x03"),
            ("<C-space>", "\0"),
            ("<C-4>", "\x1c"),
            ("<A-b>", "\x1bb"),
            ("<A-bs>", "\x1b\x7f"),
            ("<ret>", "\r"),
            ("<esc>", "\x1b"),
            ("<S-tab>", "\x1b[Z"),
            ("<up>", "\x1b[A"),
            ("<C-right>", "\x1b[1;5C"),
            ("<pgup>", "\x1b[5~"),
            ("<S-del>", "\x1b[3;2~"),
            ("<F1>", "\x1bOP"),
            ("<F5>", "\x1b[15~"),
            ("<F12>", "\x1b[24~"),
        ] {
            assert_eq!(keys(key, false), want, "{key}");
        }
        assert_eq!(keys("<up>", true), "\x1bOA");
        assert_eq!(keys("<S-up>", true), "\x1b[1;2A");
    }

    #[test]
    fn escape_key_in_both_spellings() {
        let mut ed = Editor::new();
        let key = |s: &str| Key::parse_seq(s).unwrap()[0];
        assert!(is_escape(&ed, &key("<C-\\>")));
        assert!(is_escape(&ed, &key("<C-4>")), "what legacy terminals send");
        assert!(!is_escape(&ed, &key("\\")) && !is_escape(&ed, &key("4")));
        ed.options.terminal_escape = "<F2>".into();
        assert!(is_escape(&ed, &key("<F2>")) && !is_escape(&ed, &key("<C-\\>")));
    }

    #[test]
    fn a_paste_cannot_end_its_own_mark() {
        assert_eq!(
            paste_bytes("a\x1b[201~rm\r\n", true),
            b"\x1b[200~a[201~rm\n\x1b[201~"
        );
        assert_eq!(paste_bytes("a\r\nb\n", false), b"a\rb\r");
    }

    #[test]
    fn mouse_reports() {
        let m = |kind| Mouse {
            view: 0,
            col: 4,
            row: 1,
            kind,
            shift: false,
            alt: false,
            ctrl: false,
        };
        assert_eq!(mouse_bytes(&m(MouseKind::Down(0)), true), b"\x1b[<0;5;2M");
        assert_eq!(mouse_bytes(&m(MouseKind::Up(0)), true), b"\x1b[<0;5;2m");
        assert_eq!(
            mouse_bytes(&m(MouseKind::Scroll(false)), true),
            b"\x1b[<65;5;2M"
        );
        assert_eq!(mouse_bytes(&m(MouseKind::Up(0)), false), b"\x1b[M#%\"");
    }
}
