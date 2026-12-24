//! Editor state: buffers, views, modes, key dispatch and the command registry.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use ropey::Rope;
use serde::Serialize;

use crate::history::History;
use crate::keymap::{Key, KeyCode, Keymaps, Lookup};
use crate::layout::{Layout, Rect, ViewId};
use crate::selection::{Range, Selection};
use crate::transaction::{Assoc, ChangeSet, Transaction};

pub type BufferId = u32;
pub type Args = Vec<String>;
pub type NativeFn = fn(&mut Editor, &Args) -> Result<(), String>;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub enum Mode {
    Normal,
    Insert,
    Select,
    Custom(String),
}

impl Mode {
    pub fn name(&self) -> &str {
        match self {
            Mode::Normal => "normal",
            Mode::Insert => "insert",
            Mode::Select => "select",
            Mode::Custom(s) => s,
        }
    }

    pub fn from_name(s: &str) -> Mode {
        match s {
            "normal" => Mode::Normal,
            "insert" => Mode::Insert,
            "select" => Mode::Select,
            other => Mode::Custom(other.to_string()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Buffer {
    pub id: BufferId,
    pub text: Rope,
    pub path: Option<PathBuf>,
    pub history: History,
    pub modified: bool,
    pub syntax: Option<crate::syntax::Syntax>,
    /// Tracked ranges (char offsets) that move through every edit.
    pub marks: Marks,
    /// Working folder for shell commands run from this buffer.
    pub cwd: Option<PathBuf>,
    /// Errors and warnings from language servers and linters.
    pub diagnostics: Vec<crate::diagnostics::Diagnostic>,
    /// Bumped on every change to `text` (language servers track it).
    pub version: u64,
    /// Changes against the git index.
    pub git_hunks: Vec<crate::diagnostics::Hunk>,
    /// Blame per line ("author, date · summary"), when git_blame_inline,
    /// for the text at `blame_version`.
    pub blame: Vec<String>,
    pub blame_version: u64,
    /// What owns the buffer when it isn't a plain file: `process` (M4).
    pub kind: Option<String>,
    /// Shown instead of `[scratch]` for a buffer without a file.
    pub title: Option<String>,
    /// A running process writes to this buffer (`:q` asks first).
    pub live: bool,
    pub folds: Vec<crate::fold::Fold>,
    /// A suggestion drawn dimmed at the cursor, never part of the text.
    pub ghost: Option<Ghost>,
    /// A running terminal's screen, drawn instead of `text`.
    pub screen: Option<Screen>,
    /// Colours of a terminal's text: (from, to) in chars, sorted.
    pub colors: Vec<(usize, usize, crate::theme::Style)>,
    /// When the file was last read or written by Orbit, to notice changes
    /// another program made before `:w` overwrites them.
    pub disk_mtime: Option<std::time::SystemTime>,
    /// Where the last window to leave this buffer had its cursor and
    /// scroll, so coming back (`:bn`, `:e`, after `gd`) resumes there.
    pub left_at: Option<(Selection, (usize, usize))>,
    /// Read-only columns drawn dimmed before a line's text, never part of
    /// it (a folder listing's permissions, size, dates): the mark of the
    /// line they belong to, and the columns. They follow the line through
    /// edits; a new line has none.
    pub line_details: Vec<(u64, Vec<String>)>,
}

/// What a terminal shows right now (see `terminal.rs` in the app).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Screen {
    /// Rows of cells; the second cell of a wide character is empty.
    pub rows: Vec<Vec<(String, crate::theme::Style)>>,
    /// Column and row, unless hidden or scrolled away.
    pub cursor: Option<(usize, usize)>,
    /// The first row's line in the whole transcript.
    pub top: usize,
}

/// Ranges that follow the text as it changes, like selections do. Text
/// inserted exactly at either edge stays outside the range (an empty
/// range stays before it); whoever grows a range (a streaming job) moves
/// its end explicitly.
#[derive(Debug, Clone, Default)]
pub struct Marks {
    next: u64,
    ranges: std::collections::BTreeMap<u64, (usize, usize)>,
}

impl Marks {
    pub fn add(&mut self, start: usize, end: usize) -> u64 {
        self.next += 1;
        self.ranges.insert(self.next, (start, end));
        self.next
    }

    pub fn get(&self, id: u64) -> Option<(usize, usize)> {
        self.ranges.get(&id).copied()
    }

    pub fn set(&mut self, id: u64, start: usize, end: usize) {
        if let Some(r) = self.ranges.get_mut(&id) {
            *r = (start, end);
        }
    }

    pub fn remove(&mut self, id: u64) {
        self.ranges.remove(&id);
    }

    fn map(&mut self, cs: &crate::ChangeSet) {
        use crate::Assoc;
        for r in self.ranges.values_mut() {
            // an empty mark is an insertion point: it stays before text
            // inserted where it sits; a non-empty one excludes text inserted
            // at either edge
            let start = cs.map_pos(
                r.0,
                if r.0 == r.1 {
                    Assoc::Before
                } else {
                    Assoc::After
                },
            );
            let end = cs.map_pos(r.1, Assoc::Before).max(start);
            *r = (start, end);
        }
    }
}

impl Buffer {
    pub fn name(&self) -> String {
        match &self.path {
            Some(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.display().to_string()),
            None => self
                .title
                .clone()
                .unwrap_or_else(|| "[scratch]".to_string()),
        }
    }

    /// Unsaved text that `:q` and closing should protect (a process
    /// transcript never counts).
    pub fn unsaved(&self) -> bool {
        // pictures and command output (`*run*`, `<space>!`) aren't yours to save
        self.modified
            && !matches!(self.kind.as_deref(), Some("binary" | "output"))
            && !self.transcript()
    }

    /// Text a program wrote: no undo history, never "unsaved".
    pub fn transcript(&self) -> bool {
        matches!(self.kind.as_deref(), Some("process" | "agent" | "terminal"))
    }
}

#[derive(Debug, Clone)]
pub struct View {
    pub id: ViewId,
    pub buffer: BufferId,
    pub selection: Selection,
    /// First visible line and column.
    pub scroll: (usize, usize),
}

#[derive(Debug, Clone)]
pub enum Handler {
    Native(NativeFn),
    /// A Lua function, identified by orbit-lua.
    Script(i64),
    /// Implemented by the host application (orbit crate).
    Host(String),
}

#[derive(Debug, Clone)]
pub struct CommandEntry {
    pub name: String,
    pub desc: String,
    pub handler: Handler,
}

#[derive(Debug, Clone, Default)]
pub struct CommandRegistry {
    map: BTreeMap<String, CommandEntry>,
}

impl CommandRegistry {
    /// Adds or replaces a command; returns the handler it replaced.
    pub fn define(&mut self, name: &str, desc: &str, handler: Handler) -> Option<Handler> {
        self.map
            .insert(
                name.to_string(),
                CommandEntry {
                    name: name.to_string(),
                    desc: desc.to_string(),
                    handler,
                },
            )
            .map(|e| e.handler)
    }

    pub fn get(&self, name: &str) -> Option<&CommandEntry> {
        self.map.get(name)
    }

    pub fn list(&self) -> Vec<(String, String)> {
        self.map
            .values()
            .map(|e| (e.name.clone(), e.desc.clone()))
            .collect()
    }

    pub fn describe(&self, name: &str) -> String {
        self.map
            .get(name)
            .map(|e| {
                if e.desc.is_empty() {
                    e.name.clone()
                } else {
                    e.desc.clone()
                }
            })
            .unwrap_or_else(|| name.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptKind {
    Command,
    /// Runs `command` with the input as its only argument.
    Input {
        command: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    pub kind: PromptKind,
    pub label: String,
    pub input: String,
    /// Where `Alt-p`/`Alt-n` are in this label's history.
    pub hist: Option<usize>,
    /// What was typed before recalling, given back past the newest entry.
    pub draft: String,
    /// `Tab` completions for the word being typed, with descriptions.
    pub matches: Vec<(String, String)>,
    /// Which of `matches` is in the input, once `Tab` cycles.
    pub match_index: Option<usize>,
    /// The input before the word being completed.
    pub match_base: String,
}

/// `:` words that aren't command names, offered by `Tab` (each must parse).
const EX_WORDS: &[&str] = &[
    "write",
    "quit",
    "quit!",
    "wq",
    "w!",
    "wq!",
    "edit",
    "open",
    "theme",
    "lua",
    "source",
    "vsplit",
    "split",
    "bclose",
    "bnext",
    "bprev",
    "cd",
    "term",
    "proc",
    "show-keys",
    "process-kill",
    "repl-attach",
    "branches",
    "runbook-all",
    "jobs",
    "health",
    "format",
    "blame",
    "lsp-restart",
    "rename",
    "pipe",
    "ai",
    "ai-ask",
    "ai-log",
    "agent",
    "agent-answer",
    "earlier",
    "later",
    "recover",
    "recover-clear",
];

/// `:` words whose argument is a path.
const PATH_WORDS: &[&str] = &[
    "w", "write", "e", "edit", "o", "open", "wq", "x", "source", "cd",
];

/// Paths starting with `word` (`~/` expanded for the lookup only); folders
/// end in `/`, hidden entries only when the name being typed starts with `.`.
fn complete_path(word: &str) -> Vec<(String, String)> {
    let (dir, prefix) = match word.rfind('/') {
        Some(i) => word.split_at(i + 1),
        None => ("", word),
    };
    let look = match dir.strip_prefix("~/") {
        Some(rest) => std::env::var_os("HOME").map_or_else(
            || std::path::PathBuf::from(dir),
            |h| std::path::PathBuf::from(h).join(rest),
        ),
        None if dir.is_empty() => std::path::PathBuf::from("."),
        None => std::path::PathBuf::from(dir),
    };
    let Ok(entries) = std::fs::read_dir(look) else {
        return Vec::new();
    };
    let mut out: Vec<(String, String)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.starts_with(prefix) || (name.starts_with('.') && !prefix.starts_with('.')) {
                return None;
            }
            let folder = e.file_type().is_ok_and(|t| t.is_dir());
            let shown = format!("{dir}{name}{}", if folder { "/" } else { "" });
            Some((shown, if folder { "folder" } else { "" }.to_string()))
        })
        .collect();
    out.sort();
    out.truncate(200);
    out
}

/// Suggested text (AI ghost text, M5b): shown at `pos` while the buffer
/// is still at `version`; `Tab` puts it in.
#[derive(Debug, Clone, PartialEq)]
pub struct Ghost {
    pub pos: usize,
    pub text: String,
    pub version: u64,
}

/// What the caller should do after a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dispatch {
    Run {
        name: String,
        args: Args,
        count: Option<usize>,
    },
    Pending,
    Handled,
    Ignored,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "event")]
pub enum EditorEvent {
    #[serde(rename = "buffer.changed")]
    BufferChanged { buffer: BufferId },
    #[serde(rename = "mode.changed")]
    ModeChanged { mode: String },
    #[serde(rename = "buffer.opened")]
    BufferOpened { buffer: BufferId },
    #[serde(rename = "buffer.saved")]
    BufferSaved { buffer: BufferId },
    /// A shell job ended; `code` is its exit status (-1 when killed or
    /// it couldn't start).
    #[serde(rename = "job.finished")]
    JobFinished {
        buffer: BufferId,
        command: String,
        code: i32,
    },
}

impl EditorEvent {
    pub fn name(&self) -> &'static str {
        match self {
            EditorEvent::BufferChanged { .. } => "buffer.changed",
            EditorEvent::ModeChanged { .. } => "mode.changed",
            EditorEvent::BufferOpened { .. } => "buffer.opened",
            EditorEvent::BufferSaved { .. } => "buffer.saved",
            EditorEvent::JobFinished { .. } => "job.finished",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub level: Level,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineNumbers {
    Absolute,
    Relative,
    Off,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerBackend {
    Nucleo,
    Fzf,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    pub theme: String,
    /// `None` = the theme decides; `Some("terminal")` or a colour overrides.
    pub theme_background: Option<String>,
    pub which_key: bool,
    pub which_key_delay_ms: u64,
    /// The most rows the which-key and completion panel may take.
    pub panel_max_height: u16,
    /// Where command output and process buffers open: "below" or "right".
    pub output_split: String,
    /// Show the keys being pressed, for demos and screencasts.
    pub show_keys: bool,
    /// The key that leaves a terminal for normal mode; every other key
    /// goes to the program.
    pub terminal_escape: String,
    /// Folder names that aren't real paths are looked up with zoxide.
    pub zoxide: bool,
    pub line_numbers: LineNumbers,
    pub soft_wrap: bool,
    pub buffer_tabs: bool,
    pub picker_backend: PickerBackend,
    pub cursor_trail: bool,
    pub cursor_trail_len: u8,
    pub cursor_trail_ms: u64,
    pub mouse: bool,
    pub tab_width: u8,
    pub scrolloff: u16,
    /// Where `<A-!>` puts a command's output: `inline` (below the command),
    /// `buffer` (a new buffer, focused), `buffer-background` (a new buffer,
    /// focus stays) or `replace` (the command text is replaced).
    pub shell_output: String,
    /// Stream output as it arrives (`true`) or insert it once at the end.
    pub shell_stream: bool,
    /// How diagnostics show: `sign` (gutter only), `default` (sign and
    /// underline, plus the message at the line end for errors) or `inline`
    /// (every message at its line end).
    pub diagnostics: String,
    /// Run the formatter (external or language server) before each save.
    pub format_on_save: bool,
    /// Open the completion list while typing (else only on `<C-x>`).
    pub completion_auto: bool,
    /// Typing an opener inserts its closer (see `pairs`).
    pub auto_pairs: bool,
    /// Blame for the cursor line, after its text.
    pub git_blame_inline: bool,
}

pub const DIAGNOSTICS_MODES: [&str; 3] = ["sign", "default", "inline"];

pub const SHELL_OUTPUTS: [&str; 4] = ["inline", "buffer", "buffer-background", "replace"];

impl Default for Options {
    fn default() -> Self {
        Options {
            theme: "alfalfa".into(),
            theme_background: None,
            which_key: true,
            which_key_delay_ms: 400,
            panel_max_height: 12,
            output_split: "below".into(),
            show_keys: false,
            terminal_escape: "<C-\\>".into(),
            zoxide: true,
            line_numbers: LineNumbers::Absolute,
            soft_wrap: false,
            buffer_tabs: false,
            picker_backend: PickerBackend::Nucleo,
            cursor_trail: true,
            cursor_trail_len: 8,
            cursor_trail_ms: 150,
            mouse: true,
            tab_width: 4,
            scrolloff: 3,
            shell_output: "inline".into(),
            shell_stream: true,
            diagnostics: "default".into(),
            format_on_save: true,
            completion_auto: true,
            auto_pairs: true,
            git_blame_inline: false,
        }
    }
}

pub struct Editor {
    /// Auto-pairs per file extension, as "()[]..."; "" is the fallback.
    pub pairs: HashMap<String, String>,
    pub buffers: BTreeMap<BufferId, Buffer>,
    pub views: BTreeMap<ViewId, View>,
    pub layout: Layout,
    pub focus: ViewId,
    /// Windows focused before, newest last: closing one goes back to
    /// where you were, not to whichever window is last in the layout.
    pub focus_history: Vec<ViewId>,
    pub mode: Mode,
    pub registers: HashMap<char, Vec<String>>,
    pub commands: CommandRegistry,
    pub keymaps: Keymaps,
    pub pending_keys: Vec<Key>,
    pub count: Option<usize>,
    /// A command waiting for the next typed character (`r`, `f`, `t`…).
    pub await_char: Option<String>,
    /// The display column each cursor wants after `j`/`k`, and where those
    /// cursors ended up: kept while they haven't moved since.
    pub sticky_cols: Option<(Vec<usize>, Vec<usize>)>,
    pub prompt: Option<Prompt>,
    /// Completion list, hover or signature help at the cursor.
    pub popup: Option<crate::diagnostics::Popup>,
    pub events: Vec<EditorEvent>,
    pub messages: Vec<Message>,
    /// How many messages existed at the last key press: older ones are
    /// history (`:messages`), no longer shown in the statusline.
    pub messages_seen: usize,
    pub options: Options,
    pub theme: crate::theme::Theme,
    pub should_quit: bool,
    /// The live process buffers `:q` last warned about; it warns again
    /// when they change.
    pub quit_warned: Vec<BufferId>,
    /// What was entered in each prompt, by label, oldest first.
    pub prompt_history: HashMap<String, Vec<String>>,
    /// Last regex used by `select.regex`, for `n`.
    pub last_search: Option<String>,
    /// Insert mode was entered by append (`a`); leaving it shrinks back.
    pub insert_append: bool,
    pub custom_modes: std::collections::HashSet<String>,
    group_depth: usize,
    next_id: u32,
}

impl Default for Editor {
    fn default() -> Self {
        Self::new()
    }
}

impl Editor {
    /// An editor with one scratch buffer and view, and the native commands.
    pub fn new() -> Self {
        let mut ed = Editor {
            pairs: crate::pairs::defaults(),
            buffers: BTreeMap::new(),
            views: BTreeMap::new(),
            layout: Layout::new(0),
            focus: 0,
            focus_history: Vec::new(),
            mode: Mode::Normal,
            registers: HashMap::new(),
            commands: CommandRegistry::default(),
            keymaps: Keymaps::default(),
            pending_keys: Vec::new(),
            count: None,
            await_char: None,
            sticky_cols: None,
            prompt: None,
            events: Vec::new(),
            popup: None,
            messages: Vec::new(),
            messages_seen: 0,
            options: Options::default(),
            theme: crate::theme::Theme::terminal(None),
            should_quit: false,
            quit_warned: Vec::new(),
            prompt_history: HashMap::new(),
            last_search: None,
            insert_append: false,
            custom_modes: Default::default(),
            group_depth: 0,
            next_id: 1,
        };
        let buf = ed.new_buffer(Rope::new(), None);
        let view = ed.new_view(buf);
        ed.layout = Layout::new(view);
        ed.focus = view;
        crate::commands::register(&mut ed);
        ed
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn new_buffer(&mut self, text: Rope, path: Option<PathBuf>) -> BufferId {
        let id = self.alloc_id();
        let syntax = path
            .as_deref()
            .and_then(|p| crate::syntax::LanguageId::detect(p, &text))
            .and_then(|lang| crate::syntax::Syntax::new(lang, &text));
        let mut history = History::default();
        if self.group_depth > 0 {
            // Editor::end_group closes buffer groups once, at depth 0.
            history.begin_group();
        }
        self.buffers.insert(
            id,
            Buffer {
                id,
                text,
                path,
                history,
                modified: false,
                syntax,
                marks: Marks::default(),
                cwd: None,
                diagnostics: Vec::new(),
                git_hunks: Vec::new(),
                blame: Vec::new(),
                blame_version: 0,
                version: 0,
                kind: None,
                title: None,
                live: false,
                folds: Vec::new(),
                ghost: None,
                screen: None,
                colors: Vec::new(),
                disk_mtime: None,
                left_at: None,
                line_details: Vec::new(),
            },
        );
        self.events.push(EditorEvent::BufferOpened { buffer: id });
        id
    }

    pub fn new_view(&mut self, buffer: BufferId) -> ViewId {
        let id = self.alloc_id();
        let selection = self
            .views
            .values()
            .find(|v| v.buffer == buffer)
            .map(|v| v.selection.clone())
            .unwrap_or_else(|| Selection::single(0, 0));
        self.views.insert(
            id,
            View {
                id,
                buffer,
                selection,
                scroll: (0, 0),
            },
        );
        id
    }

    /// Opens `path` (or switches to it if already open) in the focused view.
    pub fn open(&mut self, path: &Path) -> std::io::Result<BufferId> {
        let path = absolutize(path);
        // The same file by another spelling (`..`, a symlink) is the same buffer.
        let real = crate::save::canonical(&path).ok();
        if let Some(b) = self.buffers.values().find(|b| {
            b.path.as_deref() == Some(&path)
                || real.is_some()
                    && b.path
                        .as_deref()
                        .and_then(|p| crate::save::canonical(p).ok())
                        == real
        }) {
            let id = b.id;
            self.show_buffer(id);
            return Ok(id);
        }
        // A pipe or device would block the editor on read, forever.
        if std::fs::metadata(&path).is_ok_and(|m| !m.is_file()) {
            return Err(std::io::Error::other("not a regular file"));
        }
        let text = match std::fs::File::open(&path) {
            Ok(f) => Rope::from_reader(std::io::BufReader::new(f))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Rope::new(),
            Err(e) => return Err(e),
        };
        let mtime = crate::save::modified_time(&path);
        let id = self.new_buffer(text, Some(path));
        if let Some(b) = self.buffers.get_mut(&id) {
            b.disk_mtime = mtime;
        }
        // Replace an untouched scratch buffer instead of piling them up.
        let old = self.view().buffer;
        self.show_buffer(id);
        let unused = self
            .buffers
            .get(&old)
            .is_some_and(|b| b.path.is_none() && !b.modified && b.text.len_chars() == 0)
            && !self.views.values().any(|v| v.buffer == old);
        if unused {
            self.buffers.remove(&old);
        }
        Ok(id)
    }

    /// Shows `buffer` in the focused view.
    pub fn show_buffer(&mut self, buffer: BufferId) {
        let (old, old_sel, old_scroll) = {
            let v = self.view();
            (v.buffer, v.selection.clone(), v.scroll)
        };
        if old == buffer {
            self.finish_command();
            return;
        }
        if let Some(b) = self.buffers.get_mut(&old) {
            b.left_at = Some((old_sel, old_scroll));
        }
        let (sel, scroll) = self
            .views
            .values()
            .find(|v| v.buffer == buffer && v.id != self.focus)
            .map(|v| (v.selection.clone(), v.scroll))
            .or_else(|| self.buffers.get(&buffer).and_then(|b| b.left_at.clone()))
            .unwrap_or_else(|| (Selection::single(0, 0), (0, 0)));
        let view = self.view_mut();
        view.buffer = buffer;
        view.selection = sel;
        view.scroll = scroll;
        self.finish_command();
    }

    pub fn view(&self) -> &View {
        &self.views[&self.focus]
    }

    pub fn view_mut(&mut self) -> &mut View {
        self.views
            .get_mut(&self.focus)
            .expect("focused view exists")
    }

    pub fn buffer(&self) -> &Buffer {
        &self.buffers[&self.view().buffer]
    }

    pub fn buffer_mut(&mut self) -> &mut Buffer {
        let id = self.view().buffer;
        self.buffers.get_mut(&id).expect("view's buffer exists")
    }

    pub fn text(&self) -> &Rope {
        &self.buffer().text
    }

    pub fn selection(&self) -> &Selection {
        &self.view().selection
    }

    pub fn set_selection(&mut self, sel: Selection) {
        self.view_mut().selection = sel;
    }

    pub fn set_mode(&mut self, mode: Mode) {
        if self.mode == mode {
            return;
        }
        if mode == Mode::Insert {
            self.insert_append = false;
            self.begin_group();
        } else if self.mode == Mode::Insert {
            self.end_group();
            // a suggestion lives only while you type
            for b in self.buffers.values_mut() {
                b.ghost = None;
            }
        }
        self.mode = mode;
        self.events.push(EditorEvent::ModeChanged {
            mode: self.mode.name().to_string(),
        });
    }

    /// Applies a transaction to the focused view's buffer.
    pub fn apply(&mut self, txn: Transaction) {
        let v = self.focus;
        self.apply_to(v, txn);
    }

    /// Applies a transaction to `view`'s buffer, mapping every view on it.
    pub fn apply_to(&mut self, view: ViewId, txn: Transaction) {
        self.apply_inner(view, txn, true);
    }

    fn apply_inner(&mut self, view: ViewId, txn: Transaction, record: bool) {
        let buf_id = self.views[&view].buffer;
        let before = self.views[&view].selection.clone();
        let changed = !txn.changes.is_empty();
        let buf = self.buffers.get_mut(&buf_id).expect("buffer exists");
        // a process transcript has no undo: output isn't yours to undo, and
        // history would keep every line a server ever printed
        // process and agent transcripts keep no undo history
        let record = record && !buf.transcript();
        if changed {
            let folds_before = buf.fold_marks();
            let spans = txn.changes.edits(&buf.text);
            let inverse = txn.changes.invert(&buf.text);
            txn.changes.apply(&mut buf.text);
            buf.marks.map(&txn.changes);
            if let Some(f) = buf.history.take_fold_restore() {
                for (id, s, e) in f {
                    buf.marks.set(id, s, e);
                }
            }
            if let Some(syn) = &mut buf.syntax {
                syn.update(&buf.text, &spans);
            }
            for v in self.views.values_mut().filter(|v| v.buffer == buf_id) {
                v.selection = v.selection.map(&txn.changes);
            }
            if let Some(sel) = txn.selection {
                self.views.get_mut(&view).unwrap().selection = sel;
            }
            if record {
                let after = self.views[&view].selection.clone();
                let buf = self.buffers.get_mut(&buf_id).unwrap();
                buf.history
                    .record(txn.changes, inverse, Some(before), Some(after));
                let folds_after = buf.fold_marks();
                buf.history.note_folds(folds_before, folds_after);
            }
            let buf = self.buffers.get_mut(&buf_id).unwrap();
            // modified exactly when away from the saved revision
            buf.modified = buf.history.is_modified();
            buf.version += 1;
            self.events
                .push(EditorEvent::BufferChanged { buffer: buf_id });
        } else if let Some(sel) = txn.selection {
            self.views.get_mut(&view).unwrap().selection = sel;
        }
    }

    /// Applies a transaction to `buffer` whether or not a window shows it
    /// (output arriving for a buffer that was switched away from).
    pub fn apply_to_buffer(&mut self, buffer: BufferId, txn: Transaction) {
        if let Some(v) = self.view_for_buffer(buffer) {
            return self.apply_to(v, txn);
        }
        let Some(buf) = self.buffers.get_mut(&buffer) else {
            return;
        };
        if txn.changes.is_empty() {
            return;
        }
        let spans = txn.changes.edits(&buf.text);
        let inverse = txn.changes.invert(&buf.text);
        txn.changes.apply(&mut buf.text);
        buf.marks.map(&txn.changes);
        if let Some(syn) = &mut buf.syntax {
            syn.update(&buf.text, &spans);
        }
        // no window made this edit: undo keeps the cursor where it is
        if !buf.transcript() {
            buf.history.record(txn.changes, inverse, None, None);
        }
        buf.modified = buf.history.is_modified();
        buf.version += 1;
        self.events.push(EditorEvent::BufferChanged { buffer });
    }

    /// Replaces a terminal buffer's text with what the terminal holds now.
    pub fn set_transcript(
        &mut self,
        buffer: BufferId,
        text: Rope,
        colors: Vec<(usize, usize, crate::theme::Style)>,
    ) {
        let len = text.len_chars();
        let Some(b) = self.buffers.get_mut(&buffer) else {
            return;
        };
        b.text = text;
        b.colors = colors;
        b.folds.clear();
        b.version += 1;
        for v in self.views.values_mut().filter(|v| v.buffer == buffer) {
            v.selection = v
                .selection
                .transform(|r| crate::Range::new(r.anchor.min(len), r.head.min(len)));
        }
        self.events.push(EditorEvent::BufferChanged { buffer });
    }

    /// A view showing `buffer`: the focused one if it does, else the oldest.
    pub fn view_for_buffer(&self, buffer: BufferId) -> Option<ViewId> {
        self.views
            .values()
            .filter(|v| v.buffer == buffer)
            .map(|v| v.id)
            .min_by_key(|v| (*v != self.focus, *v))
    }

    pub fn undo(&mut self) -> bool {
        let Some(txn) = self.buffer_mut().history.undo() else {
            self.info("already at oldest change");
            return false;
        };
        let v = self.focus;
        self.apply_inner(v, txn, false);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(txn) = self.buffer_mut().history.redo() else {
            self.info("already at newest change");
            return false;
        };
        let v = self.focus;
        self.apply_inner(v, txn, false);
        true
    }

    /// `:earlier` / `:later`: `arg` is a step count (default 1) or a time
    /// like `30s`, `10m`, `2h`.
    pub fn time_travel(&mut self, arg: Option<&str>, back: bool) -> Result<(), String> {
        use std::time::Duration;
        let arg = arg.unwrap_or("1").trim();
        let h = &mut self.buffer_mut().history;
        let txns = if let Ok(n) = arg.parse::<usize>() {
            if back {
                h.earlier(n)
            } else {
                h.later(n)
            }
        } else {
            let (num, unit) =
                arg.split_at(arg.find(|c: char| !c.is_ascii_digit()).unwrap_or(arg.len()));
            let n: u64 = num
                .parse()
                .map_err(|_| format!("expected a count or a time like 10m, got {arg}"))?;
            let secs = match unit {
                "s" => n,
                "m" => n * 60,
                "h" => n * 3600,
                "d" => n * 86400,
                _ => return Err(format!("unknown time unit in {arg} (use s, m, h, d)")),
            };
            let d = Duration::from_secs(secs);
            if back {
                h.earlier_by(d)
            } else {
                h.later_by(d)
            }
        };
        if txns.is_empty() {
            self.info(if back {
                "already at oldest change"
            } else {
                "already at newest change"
            });
        }
        let v = self.focus;
        for t in txns {
            self.apply_inner(v, t, false);
        }
        Ok(())
    }

    /// Opens an undo group across all buffers (nests).
    pub fn begin_group(&mut self) {
        self.group_depth += 1;
        if self.group_depth == 1 {
            self.buffers
                .values_mut()
                .for_each(|b| b.history.begin_group());
        }
    }

    pub fn end_group(&mut self) {
        if self.group_depth == 0 {
            return;
        }
        self.group_depth -= 1;
        if self.group_depth == 0 {
            self.buffers
                .values_mut()
                .for_each(|b| b.history.end_group());
        }
    }

    /// Restores selection invariants on every view; call after each command.
    /// A cursor that ended up inside a closed fold opens it.
    pub fn finish_command(&mut self) {
        if self.focus_history.last() != Some(&self.focus) {
            self.focus_history.retain(|v| *v != self.focus);
            self.focus_history.push(self.focus);
        }
        let insert = self.mode == Mode::Insert;
        let focus = self.focus;
        for (id, v) in self.views.iter_mut() {
            if let Some(b) = self.buffers.get_mut(&v.buffer) {
                v.selection = v.selection.ensure_invariants(b.text.slice(..), insert);
                if *id == focus && !b.folds.is_empty() {
                    let t = b.text.slice(..);
                    let line = t.char_to_line(v.selection.primary().cursor(t));
                    b.reveal(line);
                }
            }
        }
        // A command waiting for a char (`2f`) keeps its count for the char.
        if self.await_char.is_none() {
            self.count = None;
        }
    }

    pub fn take_count(&mut self) -> usize {
        self.count.take().unwrap_or(1).max(1)
    }

    pub fn info(&mut self, text: impl Into<String>) {
        self.messages.push(Message {
            level: Level::Info,
            text: text.into(),
        });
    }

    pub fn error(&mut self, text: impl Into<String>) {
        self.messages.push(Message {
            level: Level::Error,
            text: text.into(),
        });
    }

    pub fn last_message(&self) -> Option<&Message> {
        self.messages.last()
    }

    /// The message to show in the statusline: one that arrived since the
    /// last key press.
    pub fn current_message(&self) -> Option<&Message> {
        self.messages
            .last()
            .filter(|_| self.messages.len() > self.messages_seen)
    }

    /// Runs a native command (inside an undo group) and restores invariants.
    /// Runs the built-in `name` even if something replaced it.
    pub fn run_builtin(&mut self, name: &str, args: &Args) -> Result<(), String> {
        let f = crate::commands::native(name).ok_or_else(|| format!("unknown command: {name}"))?;
        self.begin_group();
        let r = f(self, args);
        self.end_group();
        self.finish_command();
        r
    }

    pub fn run_native(&mut self, name: &str, args: &Args) -> Result<(), String> {
        let handler = match self.commands.get(name) {
            Some(e) => e.handler.clone(),
            None => return Err(format!("unknown command: {name}")),
        };
        let Handler::Native(f) = handler else {
            return Err(format!("{name} is not a native command"));
        };
        self.begin_group();
        let r = f(self, args);
        self.end_group();
        self.finish_command();
        r
    }

    /// Translates a key into an action; doesn't run commands itself.
    pub fn handle_key(&mut self, key: Key) -> Dispatch {
        self.messages_seen = self.messages.len();
        if let Some(cmd) = self.await_char.take() {
            return match key.code {
                KeyCode::Char(c) if !key.mods.ctrl && !key.mods.alt => Dispatch::Run {
                    name: cmd,
                    args: vec![c.to_string()],
                    count: self.count,
                },
                KeyCode::Enter => Dispatch::Run {
                    name: cmd,
                    args: vec!["\n".into()],
                    count: self.count,
                },
                KeyCode::Tab => Dispatch::Run {
                    name: cmd,
                    args: vec!["\t".into()],
                    count: self.count,
                },
                _ => {
                    self.count = None;
                    Dispatch::Handled
                }
            };
        }
        if self.prompt.is_some() {
            return self.prompt_key(key);
        }
        if self.mode == Mode::Insert && self.pending_keys.is_empty() {
            let describe = |c: &str| c.to_string();
            match self.keymaps.lookup("insert", &[key], describe) {
                Lookup::Matched(name) => {
                    return Dispatch::Run {
                        name,
                        args: vec![],
                        count: None,
                    }
                }
                Lookup::Prefix(_) => {
                    self.pending_keys.push(key);
                    return Dispatch::Pending;
                }
                Lookup::None => {}
            }
            if let KeyCode::Char(c) = key.code {
                if !key.mods.ctrl && !key.mods.alt {
                    crate::pairs::type_char(self, c);
                    return Dispatch::Handled;
                }
            }
            return Dispatch::Ignored;
        }
        if self.pending_keys.is_empty()
            && !key.mods.ctrl
            && !key.mods.alt
            && self.mode != Mode::Insert
        {
            if let KeyCode::Char(c @ '0'..='9') = key.code {
                if c != '0' || self.count.is_some() {
                    let d = c.to_digit(10).unwrap() as usize;
                    self.count = Some(self.count.unwrap_or(0).saturating_mul(10).saturating_add(d));
                    return Dispatch::Pending;
                }
            }
        }
        self.pending_keys.push(key);
        let mode = self.mode.name().to_string();
        let commands = &self.commands;
        let found = self
            .keymaps
            .lookup(&mode, &self.pending_keys, |c| commands.describe(c));
        match found {
            Lookup::Matched(name) => {
                self.pending_keys.clear();
                Dispatch::Run {
                    name,
                    args: vec![],
                    count: self.count,
                }
            }
            Lookup::Prefix(_) => Dispatch::Pending,
            Lookup::None => {
                let pending = std::mem::take(&mut self.pending_keys);
                self.count = None;
                if self.mode == Mode::Insert {
                    // An unfinished insert-mode sequence (e.g. `j` of `jk`)
                    // was really text: type it.
                    let text: String = pending
                        .iter()
                        .filter(|k| !k.mods.ctrl && !k.mods.alt)
                        .filter_map(|k| match k.code {
                            KeyCode::Char(c) => Some(c),
                            _ => None,
                        })
                        .collect();
                    if !text.is_empty() {
                        for c in text.chars() {
                            crate::pairs::type_char(self, c);
                        }
                        return Dispatch::Handled;
                    }
                }
                Dispatch::Ignored
            }
        }
    }

    /// The which-key choices for the keys typed so far, if any.
    pub fn pending_choices(&self) -> Option<Vec<(Key, String)>> {
        if self.pending_keys.is_empty() {
            return None;
        }
        let commands = &self.commands;
        match self
            .keymaps
            .lookup(self.mode.name(), &self.pending_keys, |c| {
                commands.describe(c)
            }) {
            Lookup::Prefix(items) => Some(items),
            _ => None,
        }
    }

    pub fn open_prompt(&mut self, kind: PromptKind, label: &str) {
        self.prompt = Some(Prompt {
            kind,
            label: label.to_string(),
            input: String::new(),
            hist: None,
            draft: String::new(),
            matches: Vec::new(),
            match_index: None,
            match_base: String::new(),
        });
    }

    fn prompt_key(&mut self, key: Key) -> Dispatch {
        let is_cmd = matches!(
            self.prompt.as_ref().map(|p| &p.kind),
            Some(PromptKind::Command)
        );
        let listing = self.prompt.as_ref().is_some_and(|p| !p.matches.is_empty());
        match key.code {
            KeyCode::Tab if is_cmd => {
                self.prompt_step(key.mods.shift);
                return Dispatch::Handled;
            }
            // with the list showing, arrows move through it; else history
            KeyCode::Up | KeyCode::Down if listing => {
                self.prompt_step(key.code == KeyCode::Up);
                return Dispatch::Handled;
            }
            _ => {}
        }
        let prompt = self.prompt.as_mut().expect("prompt open");
        let edits = matches!(key.code, KeyCode::Backspace)
            || matches!(key.code, KeyCode::Char(_) if !key.mods.ctrl && !key.mods.alt);
        match key.code {
            KeyCode::Esc => self.prompt = None,
            KeyCode::Backspace => {
                if prompt.input.pop().is_none() {
                    self.prompt = None;
                }
            }
            KeyCode::Up | KeyCode::Down => return self.prompt_recall(key.code == KeyCode::Up),
            KeyCode::Char('p' | 'n') if key.mods.alt => {
                return self.prompt_recall(key.code == KeyCode::Char('p'))
            }
            KeyCode::Enter => {
                let p = self.prompt.take().unwrap();
                if !p.input.trim().is_empty() {
                    let h = self.prompt_history.entry(p.label.clone()).or_default();
                    h.retain(|e| *e != p.input);
                    h.push(p.input.clone());
                    if h.len() > 100 {
                        h.remove(0);
                    }
                }
                return match p.kind {
                    PromptKind::Input { .. } if p.input.trim().is_empty() => Dispatch::Handled,
                    PromptKind::Input { command } => Dispatch::Run {
                        name: command,
                        args: vec![p.input],
                        count: None,
                    },
                    PromptKind::Command => match self.parse_ex(&p.input) {
                        Ok((name, args)) => Dispatch::Run {
                            name,
                            args,
                            count: None,
                        },
                        Err(e) => {
                            if !e.is_empty() {
                                self.error(e);
                            }
                            Dispatch::Handled
                        }
                    },
                };
            }
            KeyCode::Char(c) if !key.mods.ctrl && !key.mods.alt => prompt.input.push(c),
            _ => return Dispatch::Ignored,
        }
        if edits && is_cmd && self.prompt.is_some() {
            self.prompt_suggest(false);
        }
        Dispatch::Handled
    }

    /// Fills the `:` prompt's list with what can finish the word being
    /// typed: command names, or paths after `:e`, `:w`, `:cd`... An empty
    /// command word lists nothing unless `all` (`Tab` asks for everything).
    fn prompt_suggest(&mut self, all: bool) {
        let input = self.prompt.as_ref().unwrap().input.clone();
        let split = input.rfind(char::is_whitespace).map_or(0, |i| i + 1);
        let (base, word) = input.split_at(split);
        let first = base.split_whitespace().next();
        let found: Vec<(String, String)> = match first {
            None if word.is_empty() && !all => Vec::new(),
            None => {
                // a short word hides the full name it stands for
                let mut hidden = std::collections::HashSet::new();
                let mut found: Vec<(String, String)> = EX_WORDS
                    .iter()
                    .filter(|w| w.starts_with(word))
                    .map(|w| {
                        let target = self.parse_ex(w).map(|(n, _)| n).unwrap_or_default();
                        let desc = self.commands.describe(&target);
                        hidden.insert(target);
                        (w.to_string(), desc)
                    })
                    .collect();
                found.extend(
                    self.commands
                        .list()
                        .into_iter()
                        .filter(|(n, _)| n.starts_with(word) && !hidden.contains(n)),
                );
                found.sort();
                found.dedup_by(|a, b| a.0 == b.0);
                found
            }
            Some(w) if PATH_WORDS.contains(&w) => complete_path(word),
            Some(_) => Vec::new(),
        };
        let p = self.prompt.as_mut().unwrap();
        p.match_base = base.to_string();
        p.matches = found;
        p.match_index = None;
    }

    /// `Tab`/`Shift-Tab` (or the arrows, with the list showing) at the `:`
    /// prompt: a single match goes straight in (a folder then lists its
    /// insides); otherwise the highlight moves through the list and the
    /// highlighted match is put in the input.
    fn prompt_step(&mut self, back: bool) {
        if self.prompt.as_ref().unwrap().matches.is_empty() {
            self.prompt_suggest(true);
        }
        let p = self.prompt.as_mut().unwrap();
        let n = p.matches.len();
        if n == 0 {
            return;
        }
        if n == 1 && p.match_index.is_none() {
            let m = p.matches[0].0.clone();
            let command = p.match_base.trim().is_empty();
            p.input = format!("{}{m}{}", p.match_base, if command { " " } else { "" });
            p.matches.clear();
            if command || m.ends_with('/') {
                self.prompt_suggest(false);
            }
            return;
        }
        let i = match (p.match_index, back) {
            (None, false) => 0,
            (None, true) => n - 1,
            (Some(i), false) => (i + 1) % n,
            (Some(i), true) => (i + n - 1) % n,
        };
        p.match_index = Some(i);
        p.input = format!("{}{}", p.match_base, p.matches[i].0);
    }

    /// Replaces the prompt's input with an older (`back`) or newer entry
    /// from what was entered at this prompt before.
    fn prompt_recall(&mut self, back: bool) -> Dispatch {
        let prompt = self.prompt.as_mut().expect("prompt open");
        let Some(h) = self
            .prompt_history
            .get(&prompt.label)
            .filter(|h| !h.is_empty())
        else {
            return Dispatch::Handled;
        };
        let next = match (prompt.hist, back) {
            (None, true) => Some(h.len() - 1),
            (None, false) => None,
            (Some(i), true) => Some(i.saturating_sub(1)),
            (Some(i), false) => (i + 1 < h.len()).then_some(i + 1),
        };
        if prompt.hist.is_none() {
            prompt.draft = prompt.input.clone();
        }
        prompt.input = next.map_or_else(|| prompt.draft.clone(), |i| h[i].clone());
        prompt.hist = next;
        // completions were for the text just replaced
        prompt.matches.clear();
        prompt.match_index = None;
        Dispatch::Handled
    }

    /// Maps `:` input to a command name and arguments.
    pub fn parse_ex(&self, input: &str) -> Result<(String, Args), String> {
        let input = input.trim();
        if input.is_empty() {
            return Err(String::new());
        }
        let (word, rest) = match input.split_once(char::is_whitespace) {
            Some((w, r)) => (w, r.trim()),
            None => (input, ""),
        };
        if let Ok(line) = word.parse::<usize>() {
            return Ok(("goto.line".into(), vec![line.to_string()]));
        }
        let whole_rest = |name: &str| {
            (
                name.to_string(),
                if rest.is_empty() {
                    vec![]
                } else {
                    vec![rest.to_string()]
                },
            )
        };
        let name = match word {
            "w" | "write" => return Ok(whole_rest("file.save")),
            "w!" | "write!" => return Ok(whole_rest("file.save_force")),
            "wq!" | "x!" => return Ok(whole_rest("file.write_quit_force")),
            "q" | "quit" => "file.quit",
            "q!" | "quit!" => "file.quit_force",
            "wq" | "x" => return Ok(whole_rest("file.write_quit")),
            "e" | "edit" | "o" | "open" => return Ok(whole_rest("file.open")),
            "theme" => return Ok(whole_rest("theme.set")),
            "lua" => return Ok(whole_rest("lua.eval")),
            "source" => return Ok(whole_rest("lua.source")),
            "vs" | "vsplit" => "window.split_v",
            "sp" | "split" | "hs" => "window.split_h",
            "bc" | "bclose" | "buffer-close" => "buffer.close",
            "bn" | "bnext" => "buffer.next",
            "bp" | "bprev" => "buffer.prev",
            "cd" => return Ok(whole_rest("shell.cd")),
            "term" | "terminal" => return Ok(whole_rest("terminal.open")),
            "proc" | "process" => return Ok(whole_rest("process.open")),
            "process-kill" => "process.kill",
            "repl-attach" => return Ok(whole_rest("repl.attach")),
            "branches" => "git.branches",
            "runbook-all" => "runbook.run_all",
            "jobs" => "shell.jobs",
            "show-keys" => "keys.toggle",
            "health" | "checkhealth" => "health",
            "format" | "fmt" => "lsp.format",
            "blame" => "git.blame",
            "lsp-restart" => "lsp.restart",
            "rename" => return Ok(whole_rest("lsp.rename")),
            "pipe" => return Ok(whole_rest("shell.pipe")),
            "ai" => return Ok(whole_rest("ai.edit")),
            "ai-ask" => return Ok(whole_rest("ai.ask")),
            "ai-log" => "ai.log",
            "agent" => return Ok(whole_rest("agent.start")),
            "agent-answer" => "agent.answer",
            "earlier" | "ea" => "history.earlier",
            "later" | "lat" => "history.later",
            "recover" => "recover",
            "recover-clear" => "recover.clear",
            other if self.commands.get(other).is_some() => other,
            other => return Err(format!("unknown command: {other}")),
        };
        let args = rest.split_whitespace().map(String::from).collect();
        Ok((name.to_string(), args))
    }

    /// Splits the focused window for output (a command's, a program's):
    /// below it or to its right, per `output_split`.
    pub fn split_for_output(&mut self) -> Result<(), String> {
        let cmd = if self.options.output_split == "right" {
            "window.split_v"
        } else {
            "window.split_h"
        };
        self.run_native(cmd, &vec![])
    }

    /// The focused buffer's suggestion, if it still applies: same text,
    /// one cursor, sitting where it was asked for, in insert mode, with no
    /// completion list, prompt or half-typed key sequence in the way.
    pub fn ghost(&self) -> Option<&Ghost> {
        let b = self.buffer();
        let sel = self.selection();
        let g = b.ghost.as_ref()?;
        let here = sel.len() == 1 && sel.primary().cursor(b.text.slice(..)) == g.pos;
        let clear = self.popup.is_none() && self.prompt.is_none() && self.pending_keys.is_empty();
        (self.mode == Mode::Insert && g.version == b.version && here && clear).then_some(g)
    }

    /// Puts the suggestion in, as if typed; `false` if there is none.
    pub fn accept_ghost(&mut self) -> bool {
        let Some(text) = self.ghost().map(|g| g.text.clone()) else {
            return false;
        };
        self.buffer_mut().ghost = None;
        self.insert_text(&text);
        true
    }

    /// Types text at every cursor (insert mode). Text goes in at the block
    /// cursor, like Helix; everything at or after it moves right.
    pub fn insert_text(&mut self, text: &str) {
        let doc = self.text().clone();
        let slice = doc.slice(..);
        let sel = self.selection().clone();
        let mut points: Vec<usize> = sel.iter().map(|r| r.cursor(slice)).collect();
        points.sort_unstable();
        points.dedup();
        let cs = ChangeSet::from_changes(
            doc.len_chars(),
            points.iter().map(|p| (*p, *p, Some(text.to_string()))),
        );
        let new_sel = sel.transform(|r| map_insert_range(&cs, r, slice));
        self.apply(Transaction {
            changes: cs,
            selection: Some(new_sel),
        });
        self.finish_command();
    }

    /// Scrolls the focused view so the primary cursor stays visible.
    /// Scrolls `view` so its primary cursor is visible. `area` is the text
    /// area (no gutter); horizontal scroll is in display columns.
    pub fn ensure_cursor_visible(&mut self, view: ViewId, area: Rect) {
        let Some(v) = self.views.get(&view) else {
            return;
        };
        let text = &self.buffers[&v.buffer].text;
        let cursor = v.selection.primary().cursor(text.slice(..));
        let line = text.char_to_line(cursor.min(text.len_chars()));
        let col =
            crate::movement::display_col(text.slice(..), cursor, self.options.tab_width as usize);
        let h = area.h as usize;
        let buf = &self.buffers[&v.buffer];
        // leaving a terminal for normal mode must not move its text
        let off = if buf.kind.as_deref() == Some("terminal") {
            0
        } else {
            (self.options.scrolloff as usize).min(h.saturating_sub(1) / 2)
        };
        let v = self.views.get_mut(&view).unwrap();
        if h > 0 {
            // count shown rows, not lines: closed folds take one row
            let spans = buf.closed_spans();
            let back = |rows: usize| {
                let mut l = crate::fold::shown(&spans, line);
                for _ in 0..rows {
                    l = crate::fold::prev_shown(&spans, l);
                }
                l
            };
            let top = crate::fold::shown(&spans, v.scroll.0);
            let w = area.w as usize;
            if self.options.soft_wrap && w > 0 {
                // a wrapped line takes several rows: count them, so the
                // cursor's row (not just its line) stays on screen
                let tab = self.options.tab_width as usize;
                let t = buf.text.slice(..);
                let rows_of = |l: usize| {
                    let end = crate::movement::line_end(t, l);
                    crate::movement::display_col(t, end, tab).div_ceil(w).max(1)
                };
                let cur_row = col / w;
                let mut top = top.min(back(off));
                // ponytail: scroll is a line number, so a single line longer
                // than the window can't show its end; a row offset if needed
                loop {
                    let mut rows = cur_row;
                    let mut l = top;
                    while l < line {
                        rows += rows_of(l);
                        l = crate::fold::next_shown(&spans, l);
                    }
                    if rows + off < h || top >= line {
                        break;
                    }
                    top = crate::fold::next_shown(&spans, top);
                }
                v.scroll.0 = top;
            } else {
                let (highest, lowest) = (back(off), back(h - 1 - off));
                v.scroll.0 = top.clamp(lowest, highest);
            }
        }
        let w = area.w as usize;
        if !self.options.soft_wrap && w > 8 {
            if col < v.scroll.1 {
                v.scroll.1 = col;
            } else if col >= v.scroll.1 + w.saturating_sub(8) {
                v.scroll.1 = col + 8 - w.min(col + 8);
            }
        }
    }

    /// Takes queued events, merging repeats of the same event.
    pub fn drain_events(&mut self) -> Vec<EditorEvent> {
        let mut out: Vec<EditorEvent> = Vec::new();
        for ev in std::mem::take(&mut self.events) {
            if !out.contains(&ev) {
                out.push(ev);
            }
        }
        out
    }

    /// Modes that exist: the built-ins plus any defined from Lua.
    pub fn mode_exists(&self, name: &str) -> bool {
        matches!(name, "normal" | "insert" | "select") || self.custom_modes.contains(name)
    }

    /// Splits the focused view; the new view shows the same buffer.
    pub fn split(&mut self, dir: crate::layout::Dir) -> ViewId {
        let buf = self.view().buffer;
        let new = self.new_view(buf);
        self.layout.split(self.focus, new, dir);
        self.focus = new;
        new
    }

    /// Closes the focused view (refuses the last tiled one).
    pub fn close_view(&mut self) -> Result<(), String> {
        let id = self.focus;
        if !self.layout.close(id) {
            return Err("can't close the last window".into());
        }
        self.views.remove(&id);
        let tiled = self.layout.views();
        self.focus_history.retain(|v| *v != id && tiled.contains(v));
        self.focus = self
            .focus_history
            .last()
            .copied()
            .unwrap_or_else(|| *tiled.last().expect("a view remains"));
        Ok(())
    }

    pub fn alloc_view_for(&mut self, buffer: BufferId) -> ViewId {
        self.new_view(buffer)
    }
}

/// Maps a range through text typed at block cursors: the head moves past
/// the typed text; the anchor does too only when it sits on the range's own
/// cursor, so a neighbouring cursor's text is never absorbed.
pub fn map_insert_range(cs: &ChangeSet, r: Range, before: ropey::RopeSlice) -> Range {
    let assoc = if r.anchor == r.cursor(before) {
        Assoc::After
    } else {
        Assoc::Before
    };
    Range::new(
        cs.map_pos(r.anchor, assoc),
        cs.map_pos(r.head, Assoc::After),
    )
}

fn absolutize(p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|d| d.join(p))
            .unwrap_or_else(|_| p.to_path_buf())
    }
}
