//! The application: the editor, Lua, host commands and pickers, without
//! any terminal. `run.rs` drives it from a real terminal.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use orbit_core::editor::Handler;
use orbit_core::theme::{TermPalette, Theme};
use orbit_core::{Editor, Key, KeyCode, Selection};
use orbit_lua::Runtime;
use orbit_tui::input::MouseAction;
use orbit_tui::PickerView;

use crate::picker::{list_files, Picker, PickerKind};

pub struct AppOptions {
    /// Skip the user's config.
    pub clean: bool,
    pub config_dir: Option<PathBuf>,
    pub runtime_dir: PathBuf,
    pub palette: Option<TermPalette>,
}

/// State the host commands share with the app.
pub struct Host {
    pub picker: Option<Picker>,
    pub palette: Option<TermPalette>,
    pub theme_dirs: Vec<PathBuf>,
    /// Theme to restore when the theme picker is cancelled.
    theme_before: Option<Theme>,
}

pub struct App {
    pub rt: Rc<Runtime>,
    pub host: Rc<RefCell<Host>>,
    pub shell: Rc<RefCell<crate::shell::Shell>>,
    pub lsp: Rc<RefCell<crate::lsp::Lsp>>,
    pub git: Rc<RefCell<crate::git::Git>>,
    pub procs: Rc<RefCell<crate::process::Procs>>,
    pub terminals: Rc<RefCell<crate::terminal::Terminals>>,
    pub adapters: Rc<RefCell<crate::adapter::Adapters>>,
    pub agents: Rc<RefCell<crate::agent::Agents>>,
    /// When to ask for ghost text, after typing stops (`orbit.ai.ghost`).
    ghost_due: std::cell::Cell<Option<std::time::Instant>>,
    keys: RefCell<crate::keylog::KeyLog>,
    /// The theme and background last loaded, to notice Lua changing them.
    theme_applied: RefCell<(String, Option<String>)>,
}

const HOST_COMMANDS: &[(&str, &str)] = &[
    ("picker.files", "pick a file"),
    ("picker.buffers", "pick a buffer"),
    (
        "picker.themes",
        "theme preview (try themes in this session; set one in init.lua to keep it)",
    ),
    ("theme.set", "set the theme: theme.set <name>"),
    ("lua.eval", "run Lua: lua.eval <code>"),
    ("lua.source", "run a Lua file: lua.source <path>"),
    ("messages", "show all messages in a buffer"),
    (
        "preview.show",
        "preview a file or folder in a window: preview.show <path>",
    ),
    ("preview.close", "close the preview window"),
    ("clipboard.yank", "copy selections to the system clipboard"),
    (
        "clipboard.paste_after",
        "paste the system clipboard after selections",
    ),
    (
        "clipboard.paste_before",
        "paste the system clipboard before selections",
    ),
    ("recover", "open buffers saved by a crash"),
    ("recover.clear", "discard buffers saved by a crash"),
];

/// `$XDG_CONFIG_HOME/orbit`, `~/.config/orbit` (macOS too), `%APPDATA%\orbit`.
pub fn default_config_dir() -> Option<PathBuf> {
    if let Some(x) = std::env::var_os("XDG_CONFIG_HOME").filter(|x| !x.is_empty()) {
        return Some(PathBuf::from(x).join("orbit"));
    }
    if cfg!(windows) {
        return std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("orbit"));
    }
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config/orbit"))
}

/// `$ORBIT_RUNTIME`, else `runtime/` next to the binary or in
/// `../share/orbit/`, else the source tree (development builds).
pub fn default_runtime_dir() -> PathBuf {
    if let Some(r) = std::env::var_os("ORBIT_RUNTIME") {
        return PathBuf::from(r);
    }
    if let Some(exe_dir) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
    {
        for c in [
            exe_dir.join("runtime"),
            exe_dir.join("../share/orbit/runtime"),
        ] {
            if c.join("lua/init.lua").is_file() {
                return c;
            }
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../runtime")
}

impl App {
    pub fn new(opts: AppOptions) -> Result<App, String> {
        let mut ed = Editor::new();
        for (name, desc) in HOST_COMMANDS
            .iter()
            .chain(crate::shell::COMMANDS)
            .chain(crate::lsp::COMMANDS)
            .chain(crate::git::COMMANDS)
            .chain(crate::process::COMMANDS)
            .chain(crate::terminal::COMMANDS)
            .chain(crate::adapter::COMMANDS)
            .chain(crate::agent::COMMANDS)
        {
            ed.commands
                .define(name, desc, Handler::Host(name.to_string()));
        }
        // --clean leaves your zoxide database alone too
        ed.options.zoxide = !opts.clean;
        // every animation frame crosses the network: off unless init.lua
        // turns it back on
        ed.options.cursor_trail = !crate::clipboard::over_ssh();
        let rt = Runtime::new(Rc::new(RefCell::new(ed))).map_err(|e| e.to_string())?;
        let mut theme_dirs = Vec::new();
        if let (false, Some(c)) = (opts.clean, &opts.config_dir) {
            theme_dirs.push(c.join("themes"));
        }
        theme_dirs.push(opts.runtime_dir.join("themes"));
        let host = Rc::new(RefCell::new(Host {
            picker: None,
            palette: opts.palette,
            theme_dirs,
            theme_before: None,
        }));
        let shell = Rc::new(RefCell::new(crate::shell::Shell::default()));
        let lsp = Rc::new(RefCell::new(crate::lsp::Lsp::default()));
        let git = Rc::new(RefCell::new(crate::git::Git::default()));
        let procs = Rc::new(RefCell::new(crate::process::Procs::default()));
        let terminals = crate::terminal::Terminals::new(opts.palette);
        let terminals = Rc::new(RefCell::new(terminals));
        crate::git::lua_api(&rt).map_err(|e| e.to_string())?;
        crate::process::lua_api(&rt, &procs).map_err(|e| e.to_string())?;
        {
            // the statusline's AI spinner asks this
            let shell = shell.clone();
            let f = rt
                .lua
                .create_function(move |_, ()| Ok(crate::shell::ai_pending(&shell.borrow())))
                .map_err(|e| e.to_string())?;
            let orbit: mlua::Table = rt.lua.globals().get("orbit").map_err(|e| e.to_string())?;
            orbit.set("ai_pending", f).map_err(|e| e.to_string())?;
        }
        let adapters = Rc::new(RefCell::new(crate::adapter::Adapters::default()));
        let agents = Rc::new(RefCell::new(crate::agent::Agents::default()));
        crate::adapter::lua_api(&rt, &adapters).map_err(|e| e.to_string())?;
        {
            let (host, shell, lsp, git) = (host.clone(), shell.clone(), lsp.clone(), git.clone());
            let (procs, adapters, agents) = (procs.clone(), adapters.clone(), agents.clone());
            let terminals = terminals.clone();
            rt.set_host(Rc::new(move |rt, name, args| {
                crate::shell::run(rt, &shell, name, args)
                    .or_else(|| crate::agent::run(rt, &agents, name, args))
                    .or_else(|| crate::adapter::run(rt, &adapters, name, args))
                    .or_else(|| crate::process::run(rt, &procs, name, args))
                    .or_else(|| crate::terminal::run(rt, &terminals, name, args))
                    .or_else(|| crate::git::run(rt, &git, name))
                    .or_else(|| crate::lsp::run(rt, &lsp, &host, &shell, name, args))
                    .unwrap_or_else(|| run_host(rt, &host, name, args))
            }));
        }
        // Errors in Lua are reported as messages; Orbit still starts.
        let _ = rt.load_runtime(&opts.runtime_dir.join("lua"));
        if let (false, Some(c)) = (opts.clean, &opts.config_dir) {
            let _ = rt.add_lua_path(&c.join("lua"));
            let init = c.join("init.lua");
            if init.is_file() {
                let _ = rt.exec_file(&init);
            }
        }
        // checked once everything is loaded: init.lua may bind a key
        // before defining its command or mode
        {
            let mut ed = rt.editor.borrow_mut();
            let bad: Vec<String> = ed
                .keymaps
                .bindings()
                .into_iter()
                .filter_map(|(mode, keys, cmd)| {
                    if !ed.mode_exists(&mode) {
                        Some(format!("keymap: {keys} is bound in unknown mode {mode:?}"))
                    } else if ed.commands.get(&cmd).is_none() {
                        Some(format!(
                            "keymap: {keys} ({mode}) runs unknown command {cmd:?}"
                        ))
                    } else {
                        None
                    }
                })
                .collect();
            for b in bad {
                ed.error(b);
            }
        }
        let app = App {
            rt,
            host,
            shell,
            lsp,
            git,
            procs,
            terminals,
            adapters,
            agents,
            ghost_due: Default::default(),
            keys: Default::default(),
            theme_applied: Default::default(),
        };
        let theme = app.rt.editor.borrow().options.theme.clone();
        if let Err(e) = app.set_theme(&theme) {
            app.rt.editor.borrow_mut().error(e);
        }
        Ok(app)
    }

    pub fn set_theme(&self, name: &str) -> Result<(), String> {
        let h = self.host.borrow();
        let mut t = Theme::load(name, &h.theme_dirs, h.palette)?;
        let mut ed = self.rt.editor.borrow_mut();
        let bg = ed.options.theme_background.clone();
        if let Some(bg) = bg.as_deref().and_then(orbit_core::theme::parse_background) {
            t = t.with_background(bg);
        }
        ed.theme = t;
        ed.options.theme = name.to_string();
        *self.theme_applied.borrow_mut() = (name.to_string(), bg);
        Ok(())
    }

    /// `theme` or `theme_background` set from Lua after startup.
    fn follow_theme_options(&self) {
        let (name, bg) = {
            let ed = self.rt.editor.borrow();
            (
                ed.options.theme.clone(),
                ed.options.theme_background.clone(),
            )
        };
        let applied = self.theme_applied.borrow().clone();
        if (name.clone(), bg) == applied || self.host.borrow().picker.is_some() {
            return;
        }
        if let Err(e) = self.set_theme(&name) {
            let mut ed = self.rt.editor.borrow_mut();
            ed.options.theme = applied.0;
            ed.error(e);
        }
    }

    pub fn open_files(&self, files: &[PathBuf]) {
        for f in files {
            // folders, pictures and other files that aren't text go the
            // same way as `:e`; a new file is made by the editor
            if f.exists() {
                let r =
                    crate::adapter::open_path(&self.rt, &self.adapters, &f.display().to_string());
                if let Err(e) = r {
                    self.rt.editor.borrow_mut().error(e);
                }
                continue;
            }
            let r = self.rt.editor.borrow_mut().open(f);
            if let Err(e) = r {
                self.rt
                    .editor
                    .borrow_mut()
                    .error(format!("{}: {e}", f.display()));
            }
        }
        self.rt.fire_events();
    }

    pub fn handle_key(&self, key: Key) {
        self.log_key(&key);
        let before = self.rt.editor.borrow().prompt.is_some();
        self.route_key(key);
        if !before && key == Key::char(':') && self.rt.editor.borrow().prompt.is_some() {
            self.keys.borrow_mut().join_next();
        }
        self.sync_terminals();
    }

    /// Esc or q in a preview window closes it.
    fn preview_key(&self, key: &Key) -> bool {
        let mut ed = self.rt.editor.borrow_mut();
        let close = (*key == Key::code(KeyCode::Esc) || *key == Key::char('q'))
            && ed.mode == orbit_core::Mode::Normal
            && ed.pending_keys.is_empty()
            && ed.prompt.is_none()
            && ed.buffer().kind.as_deref() == Some("preview");
        if close {
            close_preview(&mut ed);
        }
        close
    }

    /// Notes a key for the overlay, before it changes what's on screen.
    fn log_key(&self, key: &Key) {
        use crate::keylog::As;
        let ed = self.rt.editor.borrow();
        if !ed.options.show_keys {
            return;
        }
        let kind = ed.buffer().kind.as_deref();
        let how = if self.host.borrow().picker.is_some() || ed.prompt.is_some() {
            As::Text
        } else if ed.mode != orbit_core::Mode::Insert {
            As::Command
        } else if matches!(kind, Some("terminal" | "process")) {
            As::Private // `sudo` may be asking
        } else {
            As::Text
        };
        let now = std::time::Instant::now();
        self.keys.borrow_mut().push(key, how, now);
    }

    /// The keys overlay's text, when it's on and there is some.
    pub fn key_label(&self) -> Option<String> {
        let on = self.rt.editor.borrow().options.show_keys;
        on.then(|| self.keys.borrow().label()).flatten()
    }

    /// Terminals' screens and text follow the mode and the focus.
    pub fn sync_terminals(&self) {
        self.terminals
            .borrow_mut()
            .sync(&mut self.rt.editor.borrow_mut());
    }

    fn route_key(&self, key: Key) {
        if self.host.borrow().picker.is_some() {
            self.picker_key(key);
            return;
        }
        let typing = self.terminals.borrow().typing(&self.rt.editor.borrow());
        if let Some(buf) = typing {
            if crate::terminal::is_escape(&self.rt.editor.borrow(), &key) {
                self.go(None, orbit_core::Mode::Normal);
            } else {
                self.terminals.borrow_mut().key(buf, &key);
            }
            return;
        }
        if self.popup_key(&key) {
            return;
        }
        let proc_cmd =
            crate::process::key_command(&self.procs.borrow(), &self.rt.editor.borrow(), &key)
                .or_else(|| {
                    crate::agent::key_command(&self.agents.borrow(), &self.rt.editor.borrow(), &key)
                });
        if self.preview_key(&key) || crate::adapter::key(&self.rt, &self.adapters, &key) {
            return;
        }
        if let Some(cmd) = proc_cmd {
            crate::lsp::close_completion(&self.rt, &self.lsp);
            if let Err(e) = self.rt.dispatch(cmd, &vec![], None) {
                self.rt.editor.borrow_mut().error(e);
            }
            return;
        }
        let was_open = self.lsp.borrow().completion.is_some();
        let was_insert = self.rt.editor.borrow().mode == orbit_core::Mode::Insert;
        let plain_tab =
            key.code == KeyCode::Tab && !key.mods.ctrl && !key.mods.alt && !key.mods.shift;
        if was_insert
            && plain_tab
            && self
                .rt
                .as_command(|| self.rt.editor.borrow_mut().accept_ghost())
        {
            return;
        }
        let version = self.rt.editor.borrow().buffer().version;
        let _ = self.rt.handle_key(key);
        {
            // a suggestion that no longer applies (the cursor moved, or
            // insert mode ended) is dropped, so it can't come back
            let mut ed = self.rt.editor.borrow_mut();
            if ed.ghost().is_none() && ed.buffer().ghost.is_some() && ed.popup.is_none() {
                ed.buffer_mut().ghost = None;
            }
            if ed.mode != orbit_core::Mode::Insert {
                drop(ed);
                crate::shell::cancel_ghost(&self.shell);
            }
        }
        if !was_insert {
            // the key that entered insert mode typed nothing
            return;
        }
        self.ghost_due.set(None);
        let ed = self.rt.editor.borrow();
        if ed.mode == orbit_core::Mode::Insert && ed.buffer().version != version {
            let (on, ms) = self
                .rt
                .eval_json("{on = orbit.ai ~= nil and orbit.ai.ghost == true, ms = orbit.ai and orbit.ai.ghost_delay_ms or 300}")
                .map(|v| (v["on"] == true, v["ms"].as_u64().unwrap_or(300)))
                .unwrap_or((false, 300));
            if on {
                let due = std::time::Instant::now() + std::time::Duration::from_millis(ms);
                self.ghost_due.set(Some(due));
            }
        }
        drop(ed);
        self.after_key(&key, was_open);
    }

    /// Changes the mode, after focusing `view` if given.
    fn go(&self, view: Option<orbit_core::ViewId>, mode: orbit_core::Mode) {
        self.rt.as_command(|| {
            let mut ed = self.rt.editor.borrow_mut();
            if let Some(v) = view.filter(|v| *v != ed.focus) {
                // what you were typing elsewhere ends here
                ed.set_mode(orbit_core::Mode::Normal);
                ed.focus = v;
            }
            ed.set_mode(mode);
        });
    }

    /// A mouse event over a live terminal; `false` if it wasn't.
    pub fn terminal_mouse(&self, m: crate::terminal::Mouse) -> bool {
        use crate::terminal::MouseResult;
        if self.host.borrow().picker.is_some() || self.rt.editor.borrow().prompt.is_some() {
            return false;
        }
        let r = self
            .terminals
            .borrow_mut()
            .mouse(&self.rt.editor.borrow(), &m);
        match r {
            None => return false,
            Some(MouseResult::Done) => {}
            Some(MouseResult::Focus) => self.go(Some(m.view), orbit_core::Mode::Insert),
            Some(MouseResult::Select { line, col }) => {
                self.go(Some(m.view), orbit_core::Mode::Normal);
                self.sync_terminals(); // the text to select in
                let top = self.rt.editor.borrow().view().scroll.0;
                self.mouse(MouseAction::Click {
                    view: m.view,
                    line,
                    col,
                });
                self.mouse(MouseAction::Drag {
                    view: m.view,
                    line: top + m.row as usize,
                    col: m.col as usize,
                });
            }
        }
        self.sync_terminals();
        true
    }

    /// When the run loop should call [`App::tick`] (ghost
    /// text is due, the keys overlay goes away).
    pub fn next_tick(&self) -> Option<std::time::Instant> {
        let keys = self.keys.borrow().until();
        [self.ghost_due.get(), keys].into_iter().flatten().min()
    }

    /// Asks for ghost text once typing has paused long enough.
    pub fn tick(&self, now: std::time::Instant) {
        self.keys.borrow_mut().expire(now);
        self.follow_theme_options();
        if self.ghost_due.get().is_some_and(|d| now >= d) {
            self.ghost_due.set(None);
            let _ = crate::shell::ai_ghost(&self.rt, &self.shell, false);
        }
    }

    /// Keys the completion list or a hover take; `true` if consumed.
    fn popup_key(&self, key: &Key) -> bool {
        let kind = match &self.rt.editor.borrow().popup {
            Some(p) => p.kind.clone(),
            None => return false,
        };
        let (rt, lsp) = (&self.rt, &self.lsp);
        let ctrl = key.mods.ctrl;
        match kind.as_str() {
            "completion" => {
                let moved = lsp.borrow().completion.as_ref().map(|c| c.moved);
                let Some(moved) = moved else { return false };
                match key.code {
                    KeyCode::Down => crate::lsp::move_completion(rt, lsp, 1),
                    KeyCode::Char('n') if ctrl => crate::lsp::move_completion(rt, lsp, 1),
                    KeyCode::Up => crate::lsp::move_completion(rt, lsp, -1),
                    KeyCode::Char('p') if ctrl => crate::lsp::move_completion(rt, lsp, -1),
                    KeyCode::Tab if key.mods.shift => crate::lsp::move_completion(rt, lsp, -1),
                    KeyCode::Tab => crate::lsp::accept_completion(rt, lsp),
                    KeyCode::Char('y') if ctrl => crate::lsp::accept_completion(rt, lsp),
                    // Enter is a newline unless you picked an item
                    KeyCode::Enter if moved => crate::lsp::accept_completion(rt, lsp),
                    // closes the list and, as usual, leaves insert mode (so a
                    // `:wq` typed next isn't typed into the file)
                    KeyCode::Esc => {
                        crate::lsp::close_completion(rt, lsp);
                        return false;
                    }
                    _ => return false,
                }
                true
            }
            "hover" => {
                self.rt.editor.borrow_mut().popup = None;
                key.code == KeyCode::Esc
            }
            _ => false,
        }
    }

    /// Completion as you type, and signature help, after a key in insert mode.
    fn after_key(&self, key: &Key, was_open: bool) {
        let (rt, lsp) = (&self.rt, &self.lsp);
        let (insert, auto) = {
            let ed = rt.editor.borrow();
            (
                ed.mode == orbit_core::Mode::Insert,
                ed.options.completion_auto,
            )
        };
        if !insert {
            crate::lsp::close_completion(rt, lsp);
            let mut ed = rt.editor.borrow_mut();
            if ed.popup.as_ref().is_some_and(|p| p.kind == "signature") {
                ed.popup = None;
            }
            return;
        }
        // opened by this very key (<C-x>): leave it open
        let open = was_open && lsp.borrow().completion.is_some();
        if !was_open && lsp.borrow().completion.is_some() && key.mods.ctrl {
            return;
        }
        match key.code {
            KeyCode::Char(c) if !key.mods.ctrl && !key.mods.alt => {
                let word = c.is_alphanumeric() || c == '_';
                let trigger = crate::lsp::trigger_chars(rt, lsp, false).contains(&c);
                if open && word {
                    crate::lsp::refilter(rt, lsp);
                } else if trigger && auto {
                    crate::lsp::request_completion(rt, lsp, Some(c));
                } else if word && auto {
                    crate::lsp::request_completion(rt, lsp, None);
                } else {
                    crate::lsp::close_completion(rt, lsp);
                }
                if crate::lsp::trigger_chars(rt, lsp, true).contains(&c) {
                    let _ = rt.dispatch("lsp.signature", &vec![], None);
                } else if c == ')' {
                    let mut ed = rt.editor.borrow_mut();
                    if ed.popup.as_ref().is_some_and(|p| p.kind == "signature") {
                        ed.popup = None;
                    }
                }
            }
            KeyCode::Backspace if open => crate::lsp::refilter(rt, lsp),
            _ if open => crate::lsp::close_completion(rt, lsp),
            _ => {}
        }
    }

    /// Everything that arrives from outside: job output, language servers.
    pub fn poll(&self) -> bool {
        let p = self
            .procs
            .borrow_mut()
            .poll(&mut self.rt.editor.borrow_mut());
        if p {
            self.rt.fire_events();
        }
        let t = self
            .terminals
            .borrow_mut()
            .poll(&mut self.rt.editor.borrow_mut());
        if t {
            self.rt.fire_events();
        }
        self.sync_terminals();
        let g = self
            .agents
            .borrow_mut()
            .poll(&mut self.rt.editor.borrow_mut());
        if g {
            self.rt.fire_events();
        }
        let a = self.poll_jobs() || p || g || t;
        let b = self.poll_lsp();
        self.git.borrow_mut().sync(&self.rt);
        let c = self.git.borrow_mut().poll(&self.rt);
        a || b || c
    }

    /// Syncs documents to language servers and handles their messages.
    pub fn poll_lsp(&self) -> bool {
        self.lsp.borrow_mut().sync(&self.rt);
        let start = std::time::Instant::now();
        let deferred = std::mem::take(&mut self.lsp.borrow_mut().deferred);
        let mut any = !deferred.is_empty();
        for h in deferred {
            crate::lsp::apply_handled(&self.rt, &self.lsp, &self.host, h);
        }
        while start.elapsed() < std::time::Duration::from_millis(10) {
            let msg = self.lsp.borrow_mut().try_recv();
            let Some(msg) = msg else { break };
            any = true;
            let handled = self
                .lsp
                .borrow_mut()
                .handle(msg, &mut self.rt.editor.borrow_mut());
            if let Some(h) = handled {
                crate::lsp::apply_handled(&self.rt, &self.lsp, &self.host, h);
            }
        }
        if any {
            self.rt.fire_events();
        }
        any
    }

    /// Waits until `f` holds, polling (tests).
    pub fn wait_until(&self, timeout: std::time::Duration, f: impl Fn(&App) -> bool) -> bool {
        let end = std::time::Instant::now() + timeout;
        while std::time::Instant::now() < end {
            self.poll();
            if f(self) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        false
    }

    /// Pasted text goes in at every cursor as one undo step.
    pub fn paste(&self, text: &str) {
        let one_line: String = text.chars().filter(|c| *c != '\n' && *c != '\r').collect();
        if self.host.borrow().picker.is_some() {
            for c in one_line.chars() {
                self.picker_key(Key::char(c));
            }
            return;
        }
        if let Some(p) = self.rt.editor.borrow_mut().prompt.as_mut() {
            p.input.push_str(&one_line);
            return;
        }
        let typing = self.terminals.borrow().typing(&self.rt.editor.borrow());
        if let Some(buf) = typing {
            self.terminals.borrow_mut().paste(buf, text);
            self.sync_terminals();
            return;
        }
        // Terminals send CR for line breaks in a paste; the buffer wants LF.
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        self.rt
            .as_command(|| self.rt.editor.borrow_mut().insert_text(&text));
    }

    pub fn mouse(&self, action: MouseAction) {
        // a click elsewhere leaves the terminal you were typing in
        if let MouseAction::Click { view, .. } = action {
            let typing = self.terminals.borrow().typing(&self.rt.editor.borrow());
            if typing.is_some() {
                self.go(Some(view), orbit_core::Mode::Normal);
            }
        }
        self.mouse_action(action);
        self.sync_terminals();
    }

    fn mouse_action(&self, action: MouseAction) {
        let mut ed = self.rt.editor.borrow_mut();
        match action {
            MouseAction::Click { view, line, col } | MouseAction::Drag { view, line, col } => {
                let Some(v) = ed.views.get(&view) else { return };
                let text = ed.buffers[&v.buffer].text.clone();
                let pos = orbit_core::movement::char_at_col(
                    text.slice(..),
                    line,
                    col,
                    ed.options.tab_width as usize,
                );
                ed.focus = view;
                let sel = match action {
                    MouseAction::Drag { .. } => {
                        let p = ed.views[&view].selection.primary();
                        Selection::single(p.anchor, pos)
                    }
                    _ => Selection::point(pos),
                };
                ed.set_selection(sel);
                ed.finish_command();
            }
            MouseAction::Scroll { view, delta } => {
                let Some(v) = ed.views.get(&view) else { return };
                let lines = orbit_core::movement::line_count(ed.buffers[&v.buffer].text.slice(..));
                let v = ed.views.get_mut(&view).unwrap();
                v.scroll.0 = (v.scroll.0 as isize + delta)
                    .clamp(0, lines.saturating_sub(1) as isize)
                    as usize;
            }
        }
    }

    pub fn picker_view(&self) -> Option<PickerView> {
        let h = self.host.borrow();
        let p = h.picker.as_ref()?;
        Some(PickerView {
            title: p.title.clone(),
            query: p.query.clone(),
            items: p
                .matches
                .iter()
                .take(500)
                .map(|i| p.items[*i].clone())
                .collect(),
            selected: p.selected.min(499),
            total: p.items.len(),
        })
    }

    fn picker_key(&self, key: Key) {
        let backend = self.rt.editor.borrow().options.picker_backend.clone();
        let ctrl = key.mods.ctrl;
        let mut h = self.host.borrow_mut();
        let Some(p) = h.picker.as_mut() else { return };
        let mut changed_query = false;
        match key.code {
            KeyCode::Esc => {
                let before = h.theme_before.take();
                h.picker = None;
                drop(h);
                if let Some(t) = before {
                    let mut ed = self.rt.editor.borrow_mut();
                    ed.options.theme = t.name.clone();
                    ed.theme = t;
                }
                return;
            }
            KeyCode::Enter => {
                let p = h.picker.take().unwrap();
                h.theme_before = None;
                drop(h);
                self.accept(p);
                return;
            }
            KeyCode::Up => p.move_selection(-1),
            KeyCode::Tab if key.mods.shift => p.move_selection(-1),
            KeyCode::Down | KeyCode::Tab => p.move_selection(1),
            KeyCode::Char('p') if ctrl => p.move_selection(-1),
            KeyCode::Char('n') if ctrl => p.move_selection(1),
            KeyCode::Backspace => {
                p.query.pop();
                changed_query = true;
            }
            KeyCode::Char(c) if !ctrl && !key.mods.alt => {
                p.query.push(c);
                changed_query = true;
            }
            _ => {}
        }
        let msg = if changed_query {
            p.refilter(&backend)
        } else {
            None
        };
        let preview = (p.kind == PickerKind::Themes)
            .then(|| p.current().map(|i| p.items[i].clone()))
            .flatten();
        drop(h);
        if let Some(m) = msg {
            self.rt.editor.borrow_mut().info(m);
        }
        if let Some(name) = preview {
            let _ = self.set_theme(&name);
        }
    }

    fn accept(&self, p: Picker) {
        let Some(i) = p.current() else { return };
        match &p.kind {
            PickerKind::Files => {
                let _ = self
                    .rt
                    .dispatch("file.open", &vec![p.items[i].clone()], None);
            }
            PickerKind::Buffers(ids) => {
                let id = ids[i];
                self.rt
                    .as_command(|| self.rt.editor.borrow_mut().show_buffer(id));
            }
            PickerKind::Themes => {
                if let Err(e) = self.set_theme(&p.items[i]) {
                    self.rt.editor.borrow_mut().error(e);
                }
            }
            PickerKind::Locations(targets) => {
                let (path, pos, utf8) = &targets[i];
                crate::lsp::jump_to_path(&self.rt, path, pos, *utf8);
            }
            PickerKind::Actions(server, actions) => {
                crate::lsp::run_action(&self.rt, &self.lsp, *server, &actions[i], true);
            }
        }
    }
}

fn run_host(
    rt: &Runtime,
    host: &Rc<RefCell<Host>>,
    name: &str,
    args: &orbit_core::Args,
) -> Result<(), String> {
    let arg = args.join(" ");
    match name {
        "lua.eval" => {
            if arg.is_empty() {
                return Err("usage: :lua <code>".into());
            }
            rt.exec(&arg, "=:lua")
        }
        "lua.source" => {
            if arg.is_empty() {
                return Err("usage: :source <file>".into());
            }
            rt.exec_file(Path::new(&arg))
        }
        "theme.set" if !arg.is_empty() => {
            let h = host.borrow();
            let t = Theme::load(&arg, &h.theme_dirs, h.palette)?;
            let mut ed = rt.editor.borrow_mut();
            ed.theme = t;
            ed.options.theme = arg;
            Ok(())
        }
        "theme.set" | "picker.themes" => {
            let mut h = host.borrow_mut();
            let names = Theme::available(&h.theme_dirs);
            let mut p = Picker::new(PickerKind::Themes, "themes", names);
            let current = rt.editor.borrow().options.theme.clone();
            if let Some(i) = p.items.iter().position(|n| *n == current) {
                p.selected = i;
            }
            h.theme_before = Some(rt.editor.borrow().theme.clone());
            h.picker = Some(p);
            Ok(())
        }
        "picker.files" => {
            let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
            let (files, truncated) =
                list_files(&cwd, 50_000, std::time::Duration::from_millis(400));
            if truncated {
                rt.editor.borrow_mut().info(format!(
                    "showing the first {} files (folder is large)",
                    files.len()
                ));
            }
            host.borrow_mut().picker = Some(Picker::new(PickerKind::Files, "files", files));
            Ok(())
        }
        "picker.buffers" => {
            let ed = rt.editor.borrow();
            let (ids, names): (Vec<_>, Vec<_>) = ed
                .buffers
                .values()
                .map(|b| {
                    let name = b
                        .path
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| b.name());
                    (
                        b.id,
                        format!("{}{}", name, if b.modified { " [+]" } else { "" }),
                    )
                })
                .unzip();
            drop(ed);
            host.borrow_mut().picker =
                Some(Picker::new(PickerKind::Buffers(ids), "buffers", names));
            Ok(())
        }
        "preview.show" => {
            let path = crate::adapter::absolute(arg.trim());
            let text = orbit_core::Rope::from_str(&preview_text(&path));
            let mut ed = rt.editor.borrow_mut();
            close_preview(&mut ed); // one at a time
            let lang = if path.is_file() {
                orbit_core::syntax::LanguageId::detect(&path, &text)
            } else {
                None
            };
            let id = ed.new_buffer(orbit_core::Rope::new(), None);
            let b = ed.buffers.get_mut(&id).expect("just made");
            b.syntax = lang.and_then(|l| orbit_core::syntax::Syntax::new(l, &text));
            b.text = text;
            b.kind = Some("preview".into());
            b.title = Some(path.display().to_string());
            b.cwd = path.parent().map(Path::to_path_buf);
            let view = ed.alloc_view_for(id);
            let parent = ed.focus;
            ed.layout.open_float(
                parent,
                orbit_core::layout::FloatRect::centered(80, 80),
                view,
            );
            ed.focus = view;
            Ok(())
        }
        "preview.close" => {
            close_preview(&mut rt.editor.borrow_mut());
            Ok(())
        }
        "messages" => {
            let mut ed = rt.editor.borrow_mut();
            let text: String = ed
                .messages
                .iter()
                .map(|m| format!("{}\n", m.text))
                .collect();
            // one *messages* buffer, refreshed each time
            let found = ed
                .buffers
                .values()
                .find(|b| b.title.as_deref() == Some("*messages*"))
                .map(|b| b.id);
            let id = found.unwrap_or_else(|| ed.new_buffer(orbit_core::Rope::new(), None));
            let b = ed.buffers.get_mut(&id).expect("exists");
            b.text = orbit_core::Rope::from_str(&text);
            b.title = Some("*messages*".into());
            // not unsaved work: :q doesn't ask about it
            b.kind = Some("output".into());
            b.history = Default::default();
            b.modified = false;
            b.folds.clear();
            b.version += 1;
            ed.show_buffer(id);
            let len = ed.text().len_chars();
            ed.set_selection(Selection::single(
                len.saturating_sub(1),
                len.saturating_sub(1),
            ));
            Ok(())
        }
        "clipboard.yank" => {
            let text = {
                let ed = rt.editor.borrow();
                let t = ed.text().slice(..);
                ed.selection()
                    .iter()
                    .map(|r| t.slice(r.from()..r.to()).to_string())
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            // OSC 52 only from the real terminal loop, never from tests
            let how = crate::clipboard::copy(&text, std::env::var_os("ORBIT_SOCKET").is_some())?;
            rt.editor
                .borrow_mut()
                .info(format!("copied {} chars ({how})", text.chars().count()));
            Ok(())
        }
        "clipboard.paste_after" | "clipboard.paste_before" => {
            let text = crate::clipboard::paste()?;
            rt.editor.borrow_mut().registers.insert('"', vec![text]);
            let cmd = if name.ends_with("after") {
                "edit.paste_after"
            } else {
                "edit.paste_before"
            };
            rt.dispatch(cmd, &vec![], None)
        }
        "recover" => {
            let dir = crate::recovery::recovery_dir();
            let n = crate::recovery::recover(&mut rt.editor.borrow_mut(), &dir);
            rt.editor.borrow_mut().info(format!(
                "recovered {n} buffer(s); :recover-clear removes the saved copies"
            ));
            Ok(())
        }
        "recover.clear" => {
            crate::recovery::clear(&crate::recovery::recovery_dir()).map_err(|e| e.to_string())?;
            rt.editor.borrow_mut().info("recovery files removed");
            Ok(())
        }
        other => Err(format!("{other}: not available")),
    }
}

/// Closes preview windows and drops their buffers, keeping the focus
/// where it was unless it was on one.
fn close_preview(ed: &mut Editor) {
    let previews: Vec<_> = ed
        .views
        .iter()
        .filter(|(_, v)| {
            ed.buffers.get(&v.buffer).and_then(|b| b.kind.as_deref()) == Some("preview")
        })
        .map(|(id, v)| (*id, v.buffer))
        .collect();
    let keep = ed.focus;
    for (view, buf) in previews {
        ed.focus = view;
        let _ = ed.close_view();
        ed.buffers.remove(&buf);
    }
    if ed.views.contains_key(&keep) {
        ed.focus = keep;
    }
}

/// What a preview window shows: a text file's start, a folder's names,
/// or what a picture or other binary is.
fn preview_text(path: &Path) -> String {
    const LINES: usize = 500;
    if path.is_dir() {
        let mut names: Vec<(bool, String)> = std::fs::read_dir(path)
            .map(|d| {
                d.flatten()
                    .map(|e| {
                        (
                            !e.path().is_dir(),
                            e.file_name().to_string_lossy().into_owned(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        if names.is_empty() {
            return "(empty folder)\n".into();
        }
        return names
            .into_iter()
            .map(|(file, n)| {
                if file {
                    format!("{n}\n")
                } else {
                    format!("{n}/\n")
                }
            })
            .collect();
    }
    if let Some(t) = crate::picture::describe(path) {
        return t;
    }
    use std::io::Read;
    let mut head = Vec::new();
    match std::fs::File::open(path) {
        Ok(f) => {
            let _ = f.take(256 * 1024).read_to_end(&mut head);
        }
        Err(e) => return format!("{}: {e}\n", path.display()),
    }
    let text = match std::str::from_utf8(&head) {
        Ok(t) => t,
        // cut mid-character at the 256 KB mark
        Err(e) if e.valid_up_to() + 4 >= head.len() => {
            std::str::from_utf8(&head[..e.valid_up_to()]).unwrap_or("")
        }
        Err(_) => {
            return crate::picture::describe_anyway(path)
                .unwrap_or_else(|| format!("{}: not text\n", path.display()))
        }
    };
    let mut out: String = text.split_inclusive('\n').take(LINES).collect();
    if out.len() < text.len() {
        out.push_str("\n… (the rest isn't shown; <ret> in the folder opens it)\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbit_core::testing::state;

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

    #[test]
    fn paste_inserts_at_all_cursors_one_undo() {
        let app = app();
        app.paste("ab\ncd\n");
        feed(&app, "ggC");
        app.paste("X");
        assert_eq!(app.rt.editor.borrow().text().to_string(), "Xab\nXcd\n");
        feed(&app, "u");
        assert_eq!(app.rt.editor.borrow().text().to_string(), "ab\ncd\n");
    }

    #[test]
    fn paste_goes_to_prompt_and_picker() {
        let app = app();
        feed(&app, ":open ");
        app.paste("/tmp/x\n");
        assert_eq!(
            app.rt.editor.borrow().prompt.as_ref().unwrap().input,
            "open /tmp/x"
        );
        assert!(!app.rt.editor.borrow().buffer().modified);
        feed(&app, "<esc><space>t");
        app.paste("gruv");
        assert_eq!(app.host.borrow().picker.as_ref().unwrap().query, "gruv");
        assert_eq!(app.rt.editor.borrow().theme.name, "gruvbox");
    }

    #[test]
    fn click_sets_cursor() {
        let app = app();
        app.paste("a\tbc\n👍x\n");
        let view = app.rt.editor.borrow().focus;
        // tab spans columns 1..4 (tab width 4), so column 5 is `c`
        app.mouse(MouseAction::Click {
            view,
            line: 0,
            col: 5,
        });
        assert_eq!(
            state(&app.rt.editor.borrow()).lines().next().unwrap(),
            "a\tb#[c|]#"
        );
        // 👍 is two columns wide: column 1 is still the emoji, 2 is x
        app.mouse(MouseAction::Click {
            view,
            line: 1,
            col: 2,
        });
        assert!(state(&app.rt.editor.borrow()).contains("👍#[x|]#"));
    }

    #[test]
    fn default_keymap_and_theme_load() {
        let app = app();
        assert_eq!(app.rt.editor.borrow().theme.name, "alfalfa");
        feed(&app, "<space>t");
        assert!(
            app.host.borrow().picker.is_some(),
            "space t opens the theme picker"
        );
        feed(&app, "onedark<ret>");
        assert_eq!(app.rt.editor.borrow().theme.name, "onedark");
    }

    #[test]
    fn theme_picker_escape_restores() {
        let app = app();
        feed(&app, ":theme<ret>");
        feed(&app, "gruv");
        assert_eq!(app.rt.editor.borrow().theme.name, "gruvbox", "live preview");
        feed(&app, "<esc>");
        assert_eq!(app.rt.editor.borrow().theme.name, "alfalfa");
        assert_eq!(
            app.rt.editor.borrow().options.theme,
            "alfalfa",
            "the option too"
        );
    }

    #[test]
    fn theme_options_set_from_lua_take_effect() {
        use orbit_core::theme::Background;
        let app = app();
        app.rt
            .exec(r##"orbit.option.set("theme", "gruvbox") orbit.option.set("theme_background", "#ff0000")"##, "t")
            .unwrap();
        app.tick(std::time::Instant::now());
        let ed = app.rt.editor.borrow();
        assert_eq!(ed.theme.name, "gruvbox");
        assert_eq!(
            ed.theme.background,
            Background::Color(orbit_core::theme::Color::Rgb(255, 0, 0))
        );
        drop(ed);
        assert!(app
            .rt
            .exec(r#"orbit.option.set("theme_background", "notacolour")"#, "t")
            .is_err());
        app.rt
            .exec(r#"orbit.option.set("theme", "no-such-theme")"#, "t")
            .unwrap();
        app.tick(std::time::Instant::now());
        assert_eq!(
            app.rt.editor.borrow().options.theme,
            "gruvbox",
            "a bad name is put back"
        );
    }

    #[test]
    fn shift_tab_moves_back_up_the_picker() {
        let app = app();
        feed(&app, "<space>t");
        let sel = || app.host.borrow().picker.as_ref().unwrap().selected;
        let start = sel();
        feed(&app, "<tab><tab>");
        assert_eq!(sel(), start + 2);
        feed(&app, "<S-tab>");
        assert_eq!(sel(), start + 1);
    }

    #[test]
    fn lua_eval_from_prompt() {
        let app = app();
        feed(&app, ":lua orbit.message('hi from lua')<ret>");
        assert_eq!(
            app.rt.editor.borrow().last_message().unwrap().text,
            "hi from lua"
        );
    }
}
