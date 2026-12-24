//! Draws the editor into a ratatui buffer.

use std::time::Instant;

use orbit_core::editor::LineNumbers;
use orbit_core::layout::Placed;
use orbit_core::theme::{self, Background, Theme};
use orbit_core::{Editor, ViewId};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use std::collections::HashMap;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::trail::{Trail, GLYPHS};

/// A picker as shown on screen; the app owns the real one.
pub struct PickerView {
    pub title: String,
    pub query: String,
    /// Ranked items, best first.
    pub items: Vec<String>,
    pub selected: usize,
    pub total: usize,
}

/// Statusline text plus an optional theme scope.
pub type Segment = (String, Option<String>);

pub struct Frame<'a> {
    pub editor: &'a Editor,
    /// Statusline (left, right): text plus an optional theme scope.
    pub statusline: (Vec<Segment>, Vec<Segment>),
    pub which_key: Option<Vec<(String, String)>>,
    pub picker: Option<&'a PickerView>,
    pub trail: Option<&'a Trail>,
    pub now: Instant,
}

/// Where each view's text went, for mouse hit-testing and the trail.
#[derive(Debug, Clone, Default)]
pub struct DrawInfo {
    /// (view, text area without the gutter, scroll)
    pub views: Vec<(ViewId, Rect, (usize, usize))>,
    /// Screen cell of the focused view's primary cursor.
    pub cursor: Option<(u16, u16)>,
    /// Where the windows are: above the which-key panel and statusline.
    pub windows: Rect,
}

fn color(c: theme::Color) -> Color {
    match c {
        theme::Color::Reset => Color::Reset,
        theme::Color::Indexed(i) => Color::Indexed(i),
        theme::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

/// Theme style → ratatui style. The modifier bits match ratatui's order.
pub fn style(s: theme::Style) -> Style {
    let mut st = Style::default().add_modifier(Modifier::from_bits_truncate(s.modifiers));
    if let Some(c) = s.fg {
        st = st.fg(color(c));
    }
    if let Some(c) = s.bg {
        st = st.bg(color(c));
    }
    if let Some(c) = s.underline {
        st = st.underline_color(color(c));
    }
    st
}

fn put(buf: &mut Buffer, x: u16, y: u16, sym: &str, st: Style) {
    // Raw control characters (ESC, CR, BEL...) from file contents or names
    // would be sent to the terminal as escape sequences: show a placeholder.
    // A zero-width character (U+200B, a BOM, direction marks) takes one
    // column in the editor but none on screen: show it, or everything after
    // it on the line is drawn one column off.
    let sym = if sym.chars().any(char::is_control) {
        "\u{fffd}"
    } else if !sym.is_empty() && sym.width() == 0 {
        "\u{2591}"
    } else {
        sym
    };
    if let Some(c) = buf.cell_mut((x, y)) {
        c.set_symbol(sym).set_style(st);
    }
}

/// Writes text from `x`, clipped to `max_x`; returns the next column.
fn text(buf: &mut Buffer, mut x: u16, y: u16, max_x: u16, s: &str, st: Style) -> u16 {
    for g in s.graphemes(true) {
        let w = g.width() as u16;
        if x + w.max(1) > max_x {
            break;
        }
        put(buf, x, y, g, st);
        for i in 1..w {
            put(buf, x + i, y, "", st);
        }
        x += w.max(1);
    }
    x
}

fn fill(buf: &mut Buffer, r: Rect, st: Style) {
    for y in r.y..r.y + r.height {
        for x in r.x..r.x + r.width {
            put(buf, x, y, " ", st);
        }
    }
}

pub fn draw(buf: &mut Buffer, area: Rect, f: &Frame) -> DrawInfo {
    let ed = f.editor;
    let th = &ed.theme;
    let base = match th.background {
        Background::Terminal => Style::default().bg(Color::Reset),
        Background::Color(c) => Style::default().bg(color(c)),
    }
    .patch(style(th.get("ui.text")));
    fill(buf, area, base);
    if area.height == 0 || area.width == 0 {
        return DrawInfo::default();
    }

    // bottom: statusline or prompt
    let status_y = area.y + area.height - 1;
    draw_status(buf, Rect::new(area.x, status_y, area.width, 1), f, base);

    // which-key panel above it
    let mut edit_h = area.height - 1;
    if let Some(items) = f.which_key.as_ref().filter(|i| !i.is_empty()) {
        let longest = items
            .iter()
            .map(|(k, d)| k.width() + d.width() + 4)
            .max()
            .unwrap_or(10) as u16;
        let cap = ed.options.panel_max_height.max(2);
        // Columns as wide as the longest entry, unless that hides entries
        // past the height cap: then more, narrower columns (descriptions
        // cut short) so every key shows.
        let fit_rows = cap.min(edit_h.saturating_sub(1)).saturating_sub(1).max(1);
        let mut cols = (area.width / longest.max(1)).max(1);
        let need = (items.len() as u16).div_ceil(fit_rows);
        // (the `:` list scrolls to its highlight instead)
        let completing = ed.prompt.as_ref().is_some_and(|p| !p.matches.is_empty());
        if need > cols && !completing {
            cols = need.min(area.width / 16).max(cols);
        }
        let colw = (area.width / cols).max(1);
        let rows = (items.len() as u16).div_ceil(cols);
        let h = (rows + 1).min(cap).min(edit_h.saturating_sub(1));
        edit_h -= h;
        let panel = Rect::new(area.x, area.y + edit_h, area.width, h);
        let pst = base.patch(style(th.get("ui.popup")));
        fill(buf, panel, pst);
        // a bar like the statusline on top
        let bar = base.patch(style(th.get("ui.statusline")));
        fill(buf, Rect::new(panel.x, panel.y, panel.width, 1), bar);
        // the `:` prompt's highlighted match, scrolled into view
        let picked = ed.prompt.as_ref().and_then(|p| p.match_index);
        let shown = h.saturating_sub(1);
        let skip = picked.map_or(0, |i| (i as u16 / cols + 1).saturating_sub(shown));
        let key = pst.patch(style(th.get("ui.help.key")));
        let sel = pst.patch(style(
            th.try_get("ui.menu.selected")
                .unwrap_or(th.get("ui.selection")),
        ));
        for (i, (k, d)) in items.iter().enumerate() {
            let (c, r) = (i as u16 % cols, i as u16 / cols);
            if r < skip {
                continue;
            }
            let r = r - skip;
            if r >= shown {
                break;
            }
            let x = panel.x + 1 + c * colw;
            let y = panel.y + 1 + r;
            let right = (x + colw).min(panel.x + panel.width);
            let (kst, dst) = if picked == Some(i) {
                fill(buf, Rect::new(x, y, right - x, 1), sel);
                (sel, sel)
            } else {
                (key, pst)
            };
            let nx = text(buf, x, y, panel.x + panel.width, k, kst);
            text(buf, nx + 2, y, right, d, dst);
        }
    }

    // `buffer_tabs`: a row of buffer names on top, the current one marked
    let mut top = area.y;
    if ed.options.buffer_tabs && edit_h > 2 {
        draw_tabs(buf, Rect::new(area.x, area.y, area.width, 1), ed, base);
        top += 1;
        edit_h -= 1;
    }
    let edit = Rect::new(area.x, top, area.width, edit_h);
    let core_rect = orbit_core::Rect {
        x: edit.x,
        y: edit.y,
        w: edit.width,
        h: edit.height,
    };
    let mut info = DrawInfo {
        windows: edit,
        ..Default::default()
    };
    let placed: Vec<Placed> = ed.layout.compute(core_rect);
    let sep = base.patch(style(th.get("ui.window")));
    let tiled: Vec<_> = placed.iter().filter(|p| !p.floating).collect();
    let bar = base.patch(style(th.get("ui.statusline")));
    draw_dividers(buf, edit, &tiled, sep, bar);
    for p in &placed {
        let r = Rect::new(p.rect.x, p.rect.y, p.rect.w, p.rect.h);
        let inner = if p.floating {
            let st = base.patch(style(th.get("ui.popup")));
            fill(buf, r, st);
            draw_border(buf, r, base.patch(style(th.get("ui.popup.border"))));
            Rect::new(
                r.x + 1,
                r.y + 1,
                r.width.saturating_sub(2),
                r.height.saturating_sub(2),
            )
        } else {
            r
        };
        draw_view(buf, inner, ed, p.view, base, &mut info);
    }

    if let (Some(p), Some(cur)) = (&ed.popup, info.cursor) {
        draw_popup(buf, edit, cur, p, th, base);
    }

    if let Some(pk) = f.picker {
        draw_picker(buf, edit, pk, th, base);
    }

    if let (Some(trail), true) = (f.trail, ed.options.cursor_trail) {
        let st = base.patch(style(th.get("ui.trail")));
        for ((x, y), level) in trail.cells(f.now) {
            if x < edit.x + edit.width && y < edit.y + edit.height {
                put(buf, x, y, GLYPHS[level as usize], st);
            }
        }
    }
    info
}

/// A line between side-by-side windows, and an empty statusline between stacked ones.
fn draw_dividers(buf: &mut Buffer, edit: Rect, tiled: &[&Placed], line: Style, bar: Style) {
    let mut cells = std::collections::HashSet::new();
    for p in tiled {
        let (right, bottom) = (p.rect.x + p.rect.w, p.rect.y + p.rect.h);
        let beside = right < edit.x + edit.width;
        let below = bottom < edit.y + edit.height;
        if beside {
            cells.extend((p.rect.y..bottom).map(|y| (right, y)));
        }
        if below {
            cells.extend((p.rect.x..right).map(|x| (x, bottom)));
        }
        if beside && below {
            cells.insert((right, bottom));
        }
    }
    let has = |x: Option<u16>, y: Option<u16>| x.zip(y).is_some_and(|c| cells.contains(&c));
    for &(x, y) in &cells {
        let up = has(Some(x), y.checked_sub(1));
        let down = has(Some(x), Some(y + 1));
        let left = has(x.checked_sub(1), Some(y));
        let right = has(Some(x + 1), Some(y));
        // a line that passes the end of a bar stays whole; a bar runs over one that ends on it
        if !(left || right) || (up && down && !(left && right)) {
            put(buf, x, y, "│", line);
        } else {
            put(buf, x, y, " ", bar);
        }
    }
}

/// The keys overlay: bottom right, one column in, above the statusline (and
/// the which-key panel), and out of the way of the text you're on.
pub fn draw_keys(buf: &mut Buffer, info: &DrawInfo, ed: &Editor, keys: &str) {
    let area = info.windows;
    let label = format!(" {keys} ");
    let w = label.width() as u16;
    if area.height < 2 || w + 2 > area.width {
        return;
    }
    let x = area.x + area.width - 1 - w;
    // a terminal's cursor isn't in `info.cursor` (it leaves no trail)
    let in_terminal = || {
        let (_, r, _) = info.views.iter().find(|(v, ..)| *v == ed.focus)?;
        let (_, y) = ed.buffer().screen.as_ref()?.cursor?;
        Some(r.y + y as u16)
    };
    let row = info.cursor.map(|(_, y)| y).or_else(in_terminal);
    let last = area.y + area.height - 1;
    let y = if row == Some(last) { last - 1 } else { last };
    // a background that stands out from the text and the statusline below
    let th = &ed.theme;
    let bar = style(th.get("ui.statusline"));
    let own = match th.background {
        Background::Terminal => None,
        Background::Color(c) => Some(color(c)),
    };
    let st = ["ui.popup", "ui.menu", "ui.selection"]
        .iter()
        .map(|s| style(th.get(s)))
        .find(|s| s.bg.is_some() && s.bg != bar.bg && s.bg != own)
        .unwrap_or(bar.add_modifier(Modifier::REVERSED));
    let st = style(th.get("ui.text")).patch(st);
    text(buf, x, y, x + w, &label, st);
}

/// Underline in the diagnostic's colour (Helix: `diagnostic.error`, else
/// the `error` scope's foreground).
fn diag_style(th: &Theme, sev: orbit_core::diagnostics::Severity) -> Style {
    let scope = format!("diagnostic.{}", sev.scope());
    let d = th.try_get(&scope).unwrap_or_default();
    let color_of = d.underline.or(d.fg).or(th.get(sev.scope()).fg);
    let mut st = Style::default().add_modifier(Modifier::UNDERLINED);
    if let Some(c) = color_of {
        st = st.underline_color(color(c));
    }
    st
}

/// The popup below the cursor (or above it), kept inside `edit`.
/// The `buffer_tabs` row: every buffer in `:bn` order, scrolled so the
/// current one shows.
fn draw_tabs(buf: &mut Buffer, r: Rect, ed: &orbit_core::Editor, base: Style) {
    let th = &ed.theme;
    let bg = base.patch(style(
        th.try_get("ui.bufferline.background")
            .unwrap_or(th.get("ui.statusline")),
    ));
    let tab = base.patch(style(
        th.try_get("ui.bufferline")
            .unwrap_or(th.get("ui.statusline")),
    ));
    let active = base.patch(style(
        th.try_get("ui.bufferline.active")
            .unwrap_or(th.get("ui.statusline")),
    ));
    let active = if th.try_get("ui.bufferline.active").is_none() {
        active.add_modifier(Modifier::REVERSED)
    } else {
        active
    };
    fill(buf, r, bg);
    let cur = ed.view().buffer;
    let labels: Vec<(String, bool)> = ed
        .buffers
        .values()
        .map(|b| {
            let name = b.title.clone().unwrap_or_else(|| b.name());
            let name = name
                .rsplit(['/', '\\'])
                .find(|s| !s.is_empty())
                .unwrap_or(&name)
                .to_string();
            let dirty = if b.unsaved() { " [+]" } else { "" };
            (format!(" {name}{dirty} "), b.id == cur)
        })
        .collect();
    // drop tabs from the left until the current one fits
    let width = |l: &[(String, bool)]| l.iter().map(|(t, _)| t.width() as u16).sum::<u16>();
    let at = labels.iter().position(|(_, a)| *a).unwrap_or(0);
    let mut skip = 0;
    while skip < at && width(&labels[skip..=at]) > r.width {
        skip += 1;
    }
    let mut x = r.x;
    for (t, a) in &labels[skip..] {
        if x >= r.x + r.width {
            break;
        }
        x = text(buf, x, r.y, r.x + r.width, t, if *a { active } else { tab });
    }
}

/// A buffer's `line_details` laid out as columns before the text.
struct Details<'a> {
    rows: HashMap<usize, &'a [String]>,
    /// Width of each column shown, after `skip` dropped from the left.
    widths: Vec<u16>,
    skip: usize,
    width: u16,
}

impl<'a> Details<'a> {
    /// Columns are dropped from the left until the text keeps at least
    /// `MIN_TEXT` columns (a narrow window keeps the names readable).
    fn layout(b: &'a orbit_core::editor::Buffer, room: u16) -> Details<'a> {
        const MIN_TEXT: u16 = 20;
        let t = b.text.slice(..);
        let mut rows = HashMap::new();
        for (mark, cols) in &b.line_details {
            // a line deleted or retyped has no details any more
            let Some((s, e)) = b.marks.get(*mark) else {
                continue;
            };
            if e <= s || s > t.len_chars() {
                continue;
            }
            let line = t.char_to_line(s);
            if t.line_to_char(line) == s {
                rows.insert(line, cols.as_slice());
            }
        }
        let n = rows.values().map(|c| c.len()).max().unwrap_or(0);
        let mut widths = vec![0u16; n];
        for cols in rows.values() {
            for (i, c) in cols.iter().enumerate() {
                widths[i] = widths[i].max(c.width() as u16);
            }
        }
        let total = |skip: usize| widths[skip..].iter().map(|w| w + 2).sum::<u16>();
        let mut skip = 0;
        while skip < n && total(skip) + MIN_TEXT > room {
            skip += 1;
        }
        let width = total(skip);
        Details {
            rows,
            widths: widths[skip..].to_vec(),
            skip,
            width,
        }
    }

    fn draw(&self, buf: &mut Buffer, x: u16, y: u16, line: usize, st: Style) {
        let Some(cols) = self.rows.get(&line) else {
            return;
        };
        let mut x = x;
        for (i, w) in self.widths.iter().enumerate() {
            if let Some(c) = cols.get(self.skip + i) {
                text(buf, x, y, x + w, c, st);
            }
            x += w + 2;
        }
    }
}

/// `line` broken at spaces into rows of at most `width` columns; a word
/// longer than a row is broken inside.
fn wrap(line: &str, width: usize) -> Vec<String> {
    let mut rows = vec![String::new()];
    for word in line.split(' ') {
        let row = rows.last_mut().unwrap();
        let room = width.saturating_sub(row.width());
        if !row.is_empty() && word.width() < room {
            row.push(' ');
            row.push_str(word);
            continue;
        }
        if !row.is_empty() {
            rows.push(String::new());
        }
        for g in word.graphemes(true) {
            let row = rows.last_mut().unwrap();
            if row.width() + g.width() > width && !row.is_empty() {
                rows.push(g.to_string());
            } else {
                row.push_str(g);
            }
        }
    }
    rows
}

fn draw_popup(
    buf: &mut Buffer,
    edit: Rect,
    (cx, cy): (u16, u16),
    p: &orbit_core::diagnostics::Popup,
    th: &Theme,
    base: Style,
) {
    if p.lines.is_empty() || edit.width < 4 || edit.height < 3 {
        return;
    }
    let st = base.patch(style(th.get("ui.popup")));
    let sel = st.patch(style(
        th.try_get("ui.menu.selected")
            .unwrap_or(th.get("ui.selection")),
    ));
    let menu = p.selected.is_some();
    let max_h: u16 = if menu { 10 } else { 20 };
    let w = (p.lines.iter().map(|l| l.width()).max().unwrap_or(1) as u16 + 2)
        .min(edit.width.saturating_sub(2).max(4))
        .min(if menu { 60 } else { 80 });
    // messages and docs wrap to the popup instead of being cut off; a
    // menu keeps one row per item
    let wrapped: Vec<String>;
    let lines: &[String] = if menu {
        &p.lines
    } else {
        wrapped = p
            .lines
            .iter()
            .flat_map(|l| wrap(l, w.saturating_sub(2).max(1) as usize))
            .collect();
        &wrapped
    };
    let below = edit.y + edit.height - cy.saturating_add(1);
    let above_room = cy.saturating_sub(edit.y);
    let up = if p.above {
        above_room >= 2
    } else {
        below < 3 && above_room > below
    };
    let room = if up { above_room } else { below };
    let h = (lines.len() as u16).min(max_h).min(room);
    if h == 0 {
        return;
    }
    let y = if up { cy - h } else { cy + 1 };
    let x = cx.min(edit.x + edit.width - w);
    let first = p.selected.map_or(0, |s| s.saturating_sub(h as usize - 1));
    for (i, line) in lines.iter().skip(first).take(h as usize).enumerate() {
        let row = y + i as u16;
        let rs = if p.selected == Some(first + i) {
            sel
        } else {
            st
        };
        fill(buf, Rect::new(x, row, w, 1), rs);
        text(buf, x + 1, row, x + w - 1, line, rs);
    }
}

fn draw_border(buf: &mut Buffer, r: Rect, st: Style) {
    if r.width < 2 || r.height < 2 {
        return;
    }
    let (x1, y1) = (r.x + r.width - 1, r.y + r.height - 1);
    for x in r.x + 1..x1 {
        put(buf, x, r.y, "─", st);
        put(buf, x, y1, "─", st);
    }
    for y in r.y + 1..y1 {
        put(buf, r.x, y, "│", st);
        put(buf, x1, y, "│", st);
    }
    put(buf, r.x, r.y, "╭", st);
    put(buf, x1, r.y, "╮", st);
    put(buf, r.x, y1, "╰", st);
    put(buf, x1, y1, "╯", st);
}

fn draw_status(buf: &mut Buffer, r: Rect, f: &Frame, base: Style) {
    let th = &f.editor.theme;
    let st = base.patch(style(th.get("ui.statusline")));
    fill(buf, r, st);
    let max = r.x + r.width;
    if let Some(p) = &f.editor.prompt {
        let x = text(buf, r.x, r.y, max, &p.label, st);
        let x = text(buf, x, r.y, max, &p.input, st);
        put(
            buf,
            x.min(max.saturating_sub(1)),
            r.y,
            " ",
            st.add_modifier(Modifier::REVERSED),
        );
        return;
    }
    let mut x = r.x;
    for (t, scope) in &f.statusline.0 {
        let s = scope
            .as_deref()
            .map_or(st, |sc| st.patch(style(th.get(sc))));
        x = text(buf, x, r.y, max, t, s);
    }
    // a message, if any, after the left segments; it never covers the
    // right-hand ones (line:column)
    let right_w: u16 = f.statusline.1.iter().map(|(t, _)| t.width() as u16).sum();
    if let Some(m) = f.editor.current_message() {
        let scope = if m.level == orbit_core::editor::Level::Error {
            "error"
        } else {
            "info"
        };
        let first = m.text.lines().next().unwrap_or("");
        let room = max.saturating_sub(right_w + 1).max(x + 2);
        x = text(buf, x + 2, r.y, room, first, st.patch(style(th.get(scope))));
    }
    let mut rx = max.saturating_sub(right_w).max(x + 1);
    for (t, scope) in &f.statusline.1 {
        let s = scope
            .as_deref()
            .map_or(st, |sc| st.patch(style(th.get(sc))));
        rx = text(buf, rx, r.y, max, t, s);
    }
}

fn draw_picker(buf: &mut Buffer, edit: Rect, pk: &PickerView, th: &Theme, base: Style) {
    if edit.width < 8 || edit.height < 4 {
        return; // too small to show anything useful
    }
    let w = (edit.width * 6 / 10).max(20).min(edit.width);
    let h = (edit.height * 6 / 10).max(6).min(edit.height);
    let r = Rect::new(
        edit.x + (edit.width - w) / 2,
        edit.y + (edit.height - h) / 2,
        w,
        h,
    );
    let st = base.patch(style(th.get("ui.popup")));
    fill(buf, r, st);
    draw_border(buf, r, base.patch(style(th.get("ui.popup.border"))));
    let max = r.x + r.width - 1;
    let title = format!(" {} ", pk.title);
    text(
        buf,
        r.x + 2,
        r.y,
        max,
        &title,
        st.add_modifier(Modifier::BOLD),
    );
    let x = text(buf, r.x + 1, r.y + 1, max, "> ", st);
    let x = text(buf, x, r.y + 1, max, &pk.query, st);
    put(
        buf,
        x.min(max - 1),
        r.y + 1,
        " ",
        st.add_modifier(Modifier::REVERSED),
    );
    let count = format!("{}/{}", pk.items.len(), pk.total);
    text(
        buf,
        max.saturating_sub(count.width() as u16 + 1),
        r.y + 1,
        max,
        &count,
        st.patch(style(th.get("ui.linenr"))),
    );
    let rows = r.height.saturating_sub(3) as usize;
    let first = pk.selected.saturating_sub(rows.saturating_sub(1));
    let sel = st
        .patch(style(th.get("ui.selection")))
        .add_modifier(Modifier::BOLD);
    for (i, item) in pk.items.iter().enumerate().skip(first).take(rows) {
        let y = r.y + 2 + (i - first) as u16;
        let s = if i == pk.selected { sel } else { st };
        if i == pk.selected {
            fill(buf, Rect::new(r.x + 1, y, r.width.saturating_sub(2), 1), s);
        }
        text(buf, r.x + 2, y, max, item, s);
    }
}

/// A running terminal: its cells as they are, no gutter.
fn draw_screen(
    buf: &mut Buffer,
    r: Rect,
    ed: &Editor,
    id: ViewId,
    s: &orbit_core::editor::Screen,
    base: Style,
) {
    let typing = id == ed.focus && ed.mode == orbit_core::Mode::Insert;
    let cursor = s.cursor.filter(|_| typing);
    let th = &ed.theme;
    let cur_st = style(
        th.try_get("ui.cursor.primary")
            .unwrap_or(th.get("ui.cursor").with(theme::modifier::REVERSED)),
    );
    for (y, row) in s.rows.iter().take(r.height as usize).enumerate() {
        for (x, (sym, st)) in row.iter().take(r.width as usize).enumerate() {
            let mut st = base.patch(style(*st));
            if cursor == Some((x, y)) {
                st = st.patch(cur_st);
            }
            // a wide character cut by the window's edge
            let sym = if x + sym.width() > r.width as usize {
                " "
            } else {
                sym
            };
            put(buf, r.x + x as u16, r.y + y as u16, sym, st);
        }
    }
}

fn draw_view(buf: &mut Buffer, r: Rect, ed: &Editor, id: ViewId, base: Style, info: &mut DrawInfo) {
    let Some(v) = ed.views.get(&id) else { return };
    let b = &ed.buffers[&v.buffer];
    let th = &ed.theme;
    let t = b.text.slice(..);
    let total_lines = orbit_core::movement::line_count(t).max(1);
    let opts = &ed.options;
    if let Some(s) = &b.screen {
        draw_screen(buf, r, ed, id, s, base);
        info.views.push((id, r, (s.top, 0)));
        return;
    }
    let gutter_w: u16 = match opts.line_numbers {
        // a terminal's text stays where its screen was
        _ if b.kind.as_deref() == Some("terminal") => 0,
        // the sign column plus the git column
        LineNumbers::Off => 2,
        _ => total_lines.to_string().len() as u16 + 2,
    };
    if r.width <= gutter_w || r.height == 0 {
        return;
    }
    let details = Details::layout(b, r.width - gutter_w);
    let tx = r.x + gutter_w + details.width;
    let tw = r.width - gutter_w - details.width;
    info.views
        .push((id, Rect::new(tx, r.y, tw, r.height), v.scroll));

    let focused = id == ed.focus;
    // AI ghost text: its line, how many chars after the cursor it goes
    // before (closing brackets), and its lines with those chars after the
    // last one, tabs expanded
    let ghost = ed.ghost().filter(|_| focused).map(|g| {
        let pos = g.pos.min(t.len_chars());
        let line = t.char_to_line(pos);
        let rest: String = t
            .slice(pos..t.line_to_char(line) + t.line(line).len_chars())
            .chars()
            .filter(|c| *c != '\n' && *c != '\r')
            .collect();
        let tab = " ".repeat(opts.tab_width.max(1) as usize);
        let mut lines: Vec<String> = g
            .text
            .split('\n')
            .map(|l| l.trim_end_matches('\r').replace('\t', &tab))
            .collect();
        lines.last_mut().expect("split gives one").push_str(&rest);
        (line, rest.chars().count(), lines)
    });
    let cursor_line = t.char_to_line(v.selection.primary().cursor(t).min(t.len_chars()));
    let ranges: Vec<(usize, usize, usize, bool)> = v
        .selection
        .iter()
        .enumerate()
        .map(|(i, rg)| {
            (
                rg.from(),
                rg.to(),
                rg.cursor(t),
                i == v.selection.primary_index(),
            )
        })
        .collect();
    // Helix theme keys, most specific first: per mode, then primary
    let first = |keys: &[String]| keys.iter().find_map(|k| th.styles.get(k.as_str()).copied());
    let m = match ed.mode {
        orbit_core::Mode::Insert => "insert",
        orbit_core::Mode::Select => "select",
        _ => "normal",
    };
    let sel_st = style(th.get("ui.selection"));
    let prim_sel_st =
        style(first(&["ui.selection.primary".into()]).unwrap_or(th.get("ui.selection")));
    let cur_style = first(&[format!("ui.cursor.{m}"), "ui.cursor".into()]);
    let cur_st =
        style(cur_style.unwrap_or(theme::Style::default().with(theme::modifier::REVERSED)));
    let prim_st = style(
        first(&[format!("ui.cursor.primary.{m}"), "ui.cursor.primary".into()]).unwrap_or_else(
            || {
                cur_style
                    .unwrap_or_default()
                    .with(theme::modifier::REVERSED)
            },
        ),
    );
    // the gutter is its own strip (`ui.gutter`), numbers and marks on it
    let gut = base.patch(style(th.get("ui.gutter")));
    fill(buf, Rect::new(r.x, r.y, gutter_w, r.height), gut);
    let lnr = gut.patch(style(th.get("ui.linenr")));
    let lnr_sel = gut.patch(style(th.get("ui.linenr.selected")));

    // highlights for the visible lines
    let folds = b.closed_spans();
    // never start inside a closed fold
    let first_line = orbit_core::fold::shown(&folds, v.scroll.0.min(total_lines.saturating_sub(1)));
    // past closed folds, the screen holds more lines than rows
    let mut last_line = first_line;
    for _ in 0..r.height {
        last_line = orbit_core::fold::next_shown(&folds, last_line);
    }
    let last_line = last_line.min(t.len_lines());
    let byte_range = t.line_to_byte(first_line)..t.line_to_byte(last_line);
    // ponytail: linear scan of spans per drawn cell; an interval index if
    // a huge visible region ever feels slow
    let spans = b
        .syntax
        .as_ref()
        .map(|s| s.highlights(&b.text, byte_range))
        .unwrap_or_default();

    // diagnostics: the line number in the severity's colour (a letter in
    // the gutter without numbers), underlines, and messages after the line
    // (per the `diagnostics` option)
    let diag_mode = opts.diagnostics.as_str();
    let worst = b.worst_per_line(first_line..last_line.max(first_line + 1));
    let first_char = t.line_to_char(first_line);
    let last_char = t.line_to_char(last_line);
    let under: Vec<(usize, usize, Style)> = if diag_mode == "sign" {
        Vec::new()
    } else {
        b.diagnostic_ranges()
            .into_iter()
            .filter(|(a, z, _)| *z >= first_char && *a <= last_char)
            .map(|(a, z, d)| (a, z.max(a + 1), diag_style(th, d.severity)))
            .collect()
    };
    // git changes: a bar in the gutter's last column
    let hunks = b.hunk_lines();
    let tab = opts.tab_width.max(1) as usize;
    let mut row = 0u16;
    let mut line = first_line;
    while row < r.height && line < total_lines.max(1) {
        let y = r.y + row;
        // gutter
        let line_diag = worst.iter().find(|(l, _)| *l == line).map(|(_, d)| *d);
        if opts.line_numbers != LineNumbers::Off && gutter_w > 0 {
            let n = match opts.line_numbers {
                LineNumbers::Relative if line != cursor_line => line.abs_diff(cursor_line),
                _ => line + 1,
            };
            let s = format!("{n:>w$} ", w = gutter_w as usize - 2);
            let st = if line == cursor_line && focused {
                lnr_sel
            } else {
                lnr
            };
            // no sign glyph: ▲ and ● are drawn two cells wide by some
            // terminals and spill over the number
            let st = match line_diag {
                Some(d) => st
                    .patch(style(th.get(d.severity.scope())))
                    .add_modifier(Modifier::BOLD),
                None => st,
            };
            text(buf, r.x + 1, y, tx, &s, st);
        }
        details.draw(
            buf,
            r.x + gutter_w,
            y,
            line,
            base.patch(style(th.get("ui.linenr").patch(th.get("ui.virtual")))),
        );
        if let Some((_, _, h)) = hunks.iter().find(|(f, l, _)| *f <= line && line <= *l) {
            let mark = match h.kind {
                orbit_core::diagnostics::HunkKind::Removed => "▔",
                _ => "▎",
            };
            let st = gut.patch(style(th.get(h.kind.scope())));
            put(buf, r.x + gutter_w - 1, y, mark, st);
        }
        if let (Some(d), LineNumbers::Off) = (line_diag, opts.line_numbers) {
            let st = gut.patch(style(th.get(d.severity.scope())));
            let letter = match d.severity {
                orbit_core::diagnostics::Severity::Error => "E",
                orbit_core::diagnostics::Severity::Warning => "W",
                orbit_core::diagnostics::Severity::Info => "I",
                orbit_core::diagnostics::Severity::Hint => "H",
            };
            put(buf, r.x, y, letter, st);
        }
        if line >= t.len_lines() {
            break;
        }
        let line_start = t.line_to_char(line);
        let line_end_char = orbit_core::movement::line_end(t, line);
        let mut x: usize = 0; // display column within the line
        let mut c = line_start;
        let mut byte = t.char_to_byte(c);
        let line_str: String = t.slice(line_start..line_end_char).to_string();
        let draw_at = |x: usize, row_here: u16| -> Option<(u16, u16)> {
            let col = if opts.soft_wrap {
                x % tw as usize
            } else {
                x.checked_sub(v.scroll.1)?
            };
            if col >= tw as usize {
                return None;
            }
            Some((tx + col as u16, r.y + row_here))
        };
        let style_at = |c: usize, byte: usize| -> Style {
            let mut st = base;
            let next = b.colors.partition_point(|(from, ..)| *from <= c);
            if let Some((_, _, s)) = b.colors[..next].last().filter(|(_, to, _)| c < *to) {
                st = st.patch(style(*s));
            }
            if let Some((_, name)) = spans
                .iter()
                .rev()
                .find(|(rg, _)| rg.start <= byte && byte < rg.end)
            {
                st = st.patch(style(th.get(name)));
            }
            if let Some((_, _, u)) = under.iter().find(|(a, z, _)| *a <= c && c < *z) {
                st = st.patch(*u);
            }
            for (from, to, cur, prim) in &ranges {
                if *cur == c && focused {
                    return st.patch(if *prim { prim_st } else { cur_st });
                }
                if *cur == c {
                    return st.patch(cur_st);
                }
                if c >= *from && c < *to {
                    st = st.patch(if *prim { prim_sel_st } else { sel_st });
                }
            }
            st
        };
        for g in line_str.graphemes(true) {
            let n_chars = g.chars().count();
            let w = orbit_core::graphemes::grapheme_width(g, x, tab);
            if opts.soft_wrap && x > 0 && x / tw as usize != (x + w - 1) / tw as usize {
                // wrap before a grapheme that would straddle the edge
                x = x.div_ceil(tw as usize) * tw as usize;
            }
            let row_here = row
                + if opts.soft_wrap {
                    (x / tw as usize) as u16
                } else {
                    0
                };
            if row_here >= r.height {
                break;
            }
            if let Some((sx, sy)) = draw_at(x, row_here) {
                // styled only when drawn: a long line's hidden part costs
                // nothing (style_at scans the highlight spans)
                let st = style_at(c, byte);
                if g == "\t" {
                    for i in 0..w {
                        if let Some((px, py)) = draw_at(x + i, row_here) {
                            put(buf, px, py, " ", st);
                        }
                    }
                } else if sx as usize + w <= (tx + tw) as usize {
                    put(buf, sx, sy, g, st);
                    for i in 1..w as u16 {
                        put(buf, sx + i, sy, "", st);
                    }
                }
                if focused && ranges.iter().any(|(_, _, cur, p)| *cur == c && *p) {
                    info.cursor = Some((sx, sy));
                }
            }
            x += w;
            c += n_chars;
            byte += g.len();
            if !opts.soft_wrap && x > v.scroll.1 + tw as usize {
                break; // the rest of the line is off the right edge
            }
        }
        // a cursor on the line ending (or at EOF) shows as a cell after the text
        let eol = line_end_char;
        let eol_st = style_at(eol, t.char_to_byte(eol.min(t.len_chars())));
        if ranges
            .iter()
            .any(|(from, to, cur, _)| *cur == eol || (eol >= *from && eol < *to))
        {
            let row_e = row
                + if opts.soft_wrap {
                    (x / tw as usize) as u16
                } else {
                    0
                };
            if row_e < r.height {
                if let Some((sx, sy)) = draw_at(x, row_e) {
                    put(buf, sx, sy, " ", eol_st);
                    if focused && ranges.iter().any(|(_, _, cur, p)| *cur == eol && *p) {
                        info.cursor = Some((sx, sy));
                    }
                }
            }
        }
        // a suggestion: its first line after this one's text, the rest
        // on rows of their own below
        let ghost_here = ghost
            .as_ref()
            .filter(|(l, ..)| *l == line)
            .map(|(_, back, g)| (*back, g));
        let mut ghost_rows = 0;
        if let Some((back, lines)) = ghost_here {
            // drawn from the cursor, over the closers it goes before
            let x = x - back;
            let st = base.patch(style(
                th.try_get("ui.virtual.ghost").unwrap_or(th.get("comment")),
            ));
            let row_g = row
                + if opts.soft_wrap {
                    (x / tw as usize) as u16
                } else {
                    0
                };
            let col = if opts.soft_wrap {
                Some(x % tw as usize)
            } else {
                x.checked_sub(v.scroll.1)
            };
            if let (Some(c), true) = (col.filter(|c| *c < tw as usize), row_g < r.height) {
                text(buf, tx + c as u16, r.y + row_g, tx + tw, &lines[0], st);
            }
            ghost_rows = (row_g - row) as usize + lines.len();
            for (i, l) in lines.iter().enumerate().skip(1) {
                let y = row_g + i as u16;
                if y >= r.height {
                    break;
                }
                let skip: String = l
                    .chars()
                    .skip(if opts.soft_wrap { 0 } else { v.scroll.1 })
                    .collect();
                text(buf, tx, r.y + y, tx + tw, &skip, st);
            }
        }
        // the message after the line (unless a suggestion is there)
        if let Some(d) = line_diag.filter(|_| ghost_here.is_none()).filter(|d| {
            diag_mode == "inline"
                || (diag_mode == "default"
                    && d.severity == orbit_core::diagnostics::Severity::Error)
        }) {
            let col = x + 2;
            let row_m = row
                + if opts.soft_wrap {
                    (x / tw as usize) as u16
                } else {
                    0
                };
            let on_screen = if opts.soft_wrap {
                Some(col % tw as usize)
            } else {
                col.checked_sub(v.scroll.1)
            };
            if let (Some(c), true) = (on_screen, row_m < r.height) {
                if c < tw as usize {
                    let msg = d.message.lines().next().unwrap_or("");
                    let st = base.patch(style(th.get(d.severity.scope())));
                    text(buf, tx + c as u16, r.y + row_m, tx + tw, msg, st);
                }
            }
        } else if opts.git_blame_inline && line == cursor_line && focused && ghost_here.is_none() {
            let current = b.blame_version == b.version;
            if let Some(blame) = b.blame.get(line).filter(|s| current && !s.is_empty()) {
                if let Some(c) = (x + 3).checked_sub(v.scroll.1).filter(|c| *c < tw as usize) {
                    let st = base.patch(style(th.get("comment")));
                    text(buf, tx + c as u16, r.y + row, tx + tw, blame, st);
                }
            }
        }
        let used = (if opts.soft_wrap {
            (x.max(1) - 1) / tw as usize + 1
        } else {
            1
        })
        .max(ghost_rows);
        // a closed fold: its first line, a count, then the line after it
        if let Some(last) = orbit_core::fold::span_from(&folds, line) {
            let note = format!("  ⋯ {} lines", last - line);
            let col = if opts.soft_wrap {
                Some(x % tw as usize)
            } else {
                x.checked_sub(v.scroll.1)
            };
            let row_n = row + used as u16 - 1;
            // (not over a suggestion's last line)
            if let Some(c) = col.filter(|c| *c < tw as usize && ghost_here.is_none()) {
                let st = base.patch(style(th.get("comment")));
                text(buf, tx + c as u16, r.y + row_n, tx + tw, &note, st);
            }
            line = last;
        }
        row += used as u16;
        line += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbit_core::testing::editor;

    fn render(ed: &Editor, w: u16, h: u16, which_key: Option<Vec<(String, String)>>) -> Buffer {
        let area = Rect::new(0, 0, w, h);
        let mut buf = Buffer::empty(area);
        let f = Frame {
            editor: ed,
            statusline: (
                vec![(" NOR ".into(), Some("ui.statusline.mode".into()))],
                vec![("1:1 ".into(), None)],
            ),
            which_key,
            picker: None,
            trail: None,
            now: Instant::now(),
        };
        draw(&mut buf, area, &f);
        buf
    }

    fn rows(buf: &Buffer) -> Vec<String> {
        let w = buf.area.width as usize;
        buf.content
            .chunks(w)
            .map(|row| row.iter().map(|c| c.symbol()).collect::<String>())
            .collect()
    }

    #[test]
    fn renders_text_gutter_statusline() {
        let ed = editor("#[h|]#ello\nworld");
        let r = rows(&render(&ed, 20, 4, None));
        assert_eq!(r[0].trim_end(), " 1 hello");
        assert_eq!(r[1].trim_end(), " 2 world");
        assert!(r[3].starts_with(" NOR "), "{:?}", r[3]);
        assert!(r[3].ends_with("1:1 "), "{:?}", r[3]);
    }

    #[test]
    fn a_closed_fold_shows_one_line_and_a_count() {
        let mut ed = editor("#[a|]#\nb\nc\nd\ne");
        let id = ed.buffer().id;
        ed.buffers.get_mut(&id).unwrap().add_fold(1, 3, true);
        let r = rows(&render(&ed, 20, 5, None));
        assert_eq!(r[0].trim_end(), " 1 a");
        assert_eq!(r[1].trim_end(), " 2 b  ⋯ 2 lines");
        assert_eq!(r[2].trim_end(), " 5 e");
    }

    #[test]
    fn ghost_text_shows_after_the_line_and_below_it() {
        let mut ed = editor("fn a() {#[\n|]#}");
        ed.mode = orbit_core::Mode::Insert;
        let id = ed.buffer().id;
        let version = ed.buffer().version;
        ed.buffers.get_mut(&id).unwrap().ghost = Some(orbit_core::editor::Ghost {
            pos: 8,
            text: " x();\n  y();".into(),
            version,
        });
        let r = rows(&render(&ed, 30, 5, None));
        assert_eq!(r[0].trim_end(), " 1 fn a() { x();");
        assert_eq!(r[1].trim_end(), "     y();");
        assert_eq!(
            r[2].trim_end(),
            " 2 }",
            "the suggestion is never part of the text"
        );
        // stale after an edit: gone
        ed.insert_text("z");
        let r = rows(&render(&ed, 30, 5, None));
        assert_eq!(r[0].trim_end(), " 1 fn a() {z");
    }

    #[test]
    fn ghost_text_expands_tabs_and_goes_before_closers() {
        let mut ed = editor("f(#[)|]#\n");
        ed.mode = orbit_core::Mode::Insert;
        let id = ed.buffer().id;
        let version = ed.buffer().version;
        ed.buffers.get_mut(&id).unwrap().ghost = Some(orbit_core::editor::Ghost {
            pos: 2,
            text: "a,\r\n\tb".into(),
            version,
        });
        let r = rows(&render(&ed, 30, 5, None));
        assert_eq!(r[0].trim_end(), " 1 f(a,");
        assert_eq!(
            r[1].trim_end(),
            "       b)",
            "tab expanded, closer after the last line"
        );
    }

    #[test]
    fn renders_two_splits() {
        let mut ed = editor("#[a|]#bc");
        ed.run_native("window.split_v", &vec![]).unwrap();
        let r = rows(&render(&ed, 21, 3, None));
        assert_eq!(r[0].matches("abc").count(), 2, "{:?}", r[0]);
        assert!(r[0].contains('│'), "{:?}", r[0]);
    }

    #[test]
    fn stacked_windows_are_divided_by_an_empty_statusline() {
        let draw_splits = |splits: [&str; 2]| {
            let mut ed = editor("#[a|]#bc");
            for s in splits {
                ed.run_native(s, &vec![]).unwrap();
            }
            let buf = render(&ed, 21, 8, None);
            let bar = style(ed.theme.get("ui.statusline")).add_modifier;
            assert!(!bar.is_empty());
            // per row above the statusline: the cells that look like it
            let bars: Vec<usize> = (0..7)
                .map(|y| {
                    (0..21)
                        .filter(|&x| {
                            let c = buf.cell((x, y)).unwrap();
                            c.symbol() == " " && c.modifier == bar
                        })
                        .count()
                })
                .filter(|&n| n > 2)
                .collect();
            let lines = rows(&buf).iter().filter(|r| r.contains('│')).count();
            (bars, lines)
        };
        // the vertical line runs past the end of the bar
        assert_eq!(
            draw_splits(["window.split_v", "window.split_h"]),
            (vec![11], 7)
        );
        // the bar runs over the end of the vertical line
        assert_eq!(
            draw_splits(["window.split_h", "window.split_v"]),
            (vec![21], 4)
        );
    }

    #[test]
    fn keys_overlay_sits_above_the_statusline_off_the_cursor_line() {
        let ed = editor("one\ntwo\n#[t|]#hree");
        let show = |h: u16| {
            let area = Rect::new(0, 0, 30, h);
            let mut buf = Buffer::empty(area);
            let f = Frame {
                editor: &ed,
                statusline: (vec![], vec![]),
                which_key: None,
                picker: None,
                trail: None,
                now: Instant::now(),
            };
            let info = draw(&mut buf, area, &f);
            draw_keys(&mut buf, &info, &ed, "space  f");
            let st: Vec<_> = (0..h)
                .map(|y| {
                    let s = buf.cell((22, y)).unwrap().style();
                    (s.bg, s.add_modifier)
                })
                .collect();
            (rows(&buf), st)
        };
        let (r, st) = show(6);
        assert_eq!(&r[4][19..], " space  f  ", "{r:?}");
        assert_ne!(st[4], st[5], "not the statusline's colours");
        // the cursor is on the last row: one higher
        let (r, _) = show(4);
        assert!(
            r[1].contains("space  f") && !r[2].contains("space"),
            "{r:?}"
        );
    }

    #[test]
    fn renders_float_over_split() {
        let mut ed = editor("#[a|]#bc\nline2\nline3\nline4\nline5");
        ed.run_native("float.open_scratch", &vec![]).unwrap();
        let r = rows(&render(&ed, 40, 12, None));
        let joined = r.join("\n");
        assert!(joined.contains('╭') && joined.contains('╯'), "{joined}");
        assert!(r[0].contains("abc"));
    }

    #[test]
    fn which_key_panel_full_width_above_statusline() {
        let ed = editor("#[a|]#");
        let items = vec![
            ("f".to_string(), "files".to_string()),
            ("b".to_string(), "buffers".to_string()),
        ];
        let mut ed = ed;
        ed.pending_keys = orbit_core::Key::parse_seq("<space>").unwrap();
        let buf = render(&ed, 30, 8, Some(items));
        let r = rows(&buf);
        // panel: an empty bar like the statusline, then the items, right
        // above the statusline
        assert_eq!(r[5].trim(), "", "{:?}", r[5]);
        assert_eq!(
            buf.cell((29, 5)).unwrap().style(),
            buf.cell((29, 7)).unwrap().style()
        );
        assert!(
            r[6].contains("f  files") && r[6].contains("b  buffers"),
            "{:?}",
            r[6]
        );
        assert!(r[7].starts_with(" NOR "));
    }

    #[test]
    fn which_key_shows_every_key_within_the_height_cap() {
        let mut ed = editor("#[a|]#");
        ed.pending_keys = orbit_core::Key::parse_seq("<space>").unwrap();
        let items: Vec<(String, String)> = (b'a'..=b'x')
            .map(|c| {
                (
                    (c as char).to_string(),
                    "a fairly long description of it".into(),
                )
            })
            .collect();
        let buf = render(&ed, 120, 40, Some(items));
        let all = rows(&buf).join("\n");
        for c in b'a'..=b'x' {
            assert!(
                all.contains(&format!(" {}  a fairly", c as char)),
                "{} missing:\n{all}",
                c as char
            );
        }
    }

    #[test]
    fn completion_panel_is_capped_and_scrolls_to_the_highlight() {
        let mut ed = editor("#[a|]#");
        ed.options.panel_max_height = 4;
        let items: Vec<(String, String)> = (0..20)
            .map(|i| (format!("item{i:02}"), "x".repeat(20)))
            .collect();
        ed.open_prompt(orbit_core::editor::PromptKind::Command, ":");
        let p = ed.prompt.as_mut().unwrap();
        p.matches = items.clone();
        p.match_index = Some(9);
        let buf = render(&ed, 40, 20, Some(items));
        let r = rows(&buf);
        // bar + 3 rows, right above the prompt line
        assert_eq!(r[15].trim(), "", "{r:?}");
        assert!(r[16].contains("item07"), "{r:?}");
        assert!(r[18].contains("item09"), "{r:?}");
        assert!(!r[14].contains("item"), "{r:?}");
        // the highlighted row stands out
        let sel = buf.cell((2, 18)).unwrap().style();
        assert_ne!(sel, buf.cell((2, 17)).unwrap().style());
    }

    #[test]
    fn terminal_background_never_painted() {
        let ed = editor("#[a|]#bc\n// hi");
        assert_eq!(ed.theme.background, Background::Terminal);
        let buf = render(&ed, 20, 4, None);
        let painted: Vec<_> = buf
            .content
            .iter()
            .enumerate()
            .filter(|(_, c)| c.bg != Color::Reset)
            .map(|(i, _)| (i % 20, i / 20))
            .collect();
        // only the cursor cell may carry a background (and only via the theme)
        assert!(painted.len() <= 1, "{painted:?}");
    }

    #[test]
    fn primary_selection_and_mode_cursor_use_their_own_theme_keys() {
        let mut ed = editor("#[abc|]#");
        ed.theme = theme::Theme::from_toml(
            "t",
            "\"ui.selection\" = { bg = \"#111111\" }\n\"ui.selection.primary\" = { bg = \"#222222\" }\n\"ui.cursor.normal\" = { bg = \"#333333\" }",
        )
        .unwrap();
        let buf = render(&ed, 20, 3, None);
        let gutter = (0..20)
            .find(|x| buf.cell((*x, 0)).unwrap().symbol() == "a")
            .unwrap();
        assert_eq!(
            buf.cell((gutter, 0)).unwrap().bg,
            Color::Rgb(0x22, 0x22, 0x22)
        );
        assert_eq!(
            buf.cell((gutter + 2, 0)).unwrap().bg,
            Color::Rgb(0x33, 0x33, 0x33)
        );
    }

    #[test]
    fn popup_text_wraps_instead_of_being_cut() {
        assert_eq!(wrap("aa bb cc", 5), vec!["aa bb", "cc"]);
        assert_eq!(wrap("abcdefgh", 3), vec!["abc", "def", "gh"]);
        assert_eq!(wrap("", 3), vec![""]);
    }

    #[test]
    fn buffer_tabs_show_every_buffer_on_top() {
        let mut ed = orbit_core::testing::editor("#[a|]#aa\n");
        ed.options.buffer_tabs = true;
        let b = ed.new_buffer(orbit_core::Rope::from_str("bbb\n"), None);
        ed.buffers.get_mut(&b).unwrap().title = Some("second".into());
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 6));
        let f = Frame {
            editor: &ed,
            statusline: (vec![], vec![]),
            which_key: None,
            picker: None,
            trail: None,
            now: std::time::Instant::now(),
        };
        let area = buf.area;
        let info = draw(&mut buf, area, &f);
        let row = |y: u16| {
            (0..40)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect::<String>()
        };
        assert!(row(0).contains("second"), "{}", row(0));
        assert!(
            row(1).contains("aaa"),
            "text starts below the tabs: {}",
            row(1)
        );
        assert_eq!(info.windows.y, 1);
    }

    #[test]
    fn zero_width_chars_get_a_visible_cell() {
        let ed = editor("#[a|]#b\u{200B}cd");
        let r = rows(&render(&ed, 20, 3, None));
        assert!(r[0].contains("ab\u{2591}cd"), "{:?}", r[0]);
    }

    #[test]
    fn wide_chars_do_not_shift_columns() {
        let ed = editor("#[👍|]#x");
        let r = rows(&render(&ed, 12, 3, None));
        let buf = render(&ed, 12, 3, None);
        // gutter is 3 columns (" 1 "), 👍 takes 2, so x is at column 5
        assert_eq!(buf.cell((5, 0)).unwrap().symbol(), "x", "{:?}", r[0]);
    }

    #[test]
    fn control_characters_never_reach_the_terminal() {
        let ed = editor("#[a|]#\x1b]52;c;aGk=\x07b\rc");
        let buf = render(&ed, 30, 4, None);
        assert!(buf
            .content
            .iter()
            .all(|c| !c.symbol().chars().any(char::is_control)));
        assert!(rows(&buf)[0].contains('\u{fffd}'), "{:?}", rows(&buf));
    }

    #[test]
    fn diagnostics_sign_underline_and_message() {
        use orbit_core::diagnostics::{Report, Severity};
        let mut ed = editor("let x = 1;\nfoo();");
        let id = ed.buffer().id;
        ed.buffers.get_mut(&id).unwrap().set_diagnostics(
            "t",
            vec![Report {
                from: 11,
                to: 14,
                severity: Severity::Error,
                message: "no foo".into(),
            }],
        );
        let buf = render(&ed, 30, 4, None);
        let r = rows(&buf);
        // the number takes the error's colour; no glyph next to it
        assert!(r[1].starts_with(" 2 foo();  no foo"), "{:?}", r[1]);
        let red = style(ed.theme.get("error")).fg;
        assert_eq!(buf.cell((1, 1)).unwrap().fg, red.unwrap_or(Color::Reset));
        assert_ne!(buf.cell((1, 0)).unwrap().fg, buf.cell((1, 1)).unwrap().fg);
        // without numbers, a letter marks the line
        ed.options.line_numbers = LineNumbers::Off;
        assert!(rows(&render(&ed, 30, 4, None))[1].starts_with("E foo();"));
        ed.options.line_numbers = LineNumbers::Absolute;
        ed.options.diagnostics = "sign".into();
        let r = rows(&render(&ed, 30, 4, None));
        assert!(!r[1].contains("no foo"));
    }

    #[test]
    fn git_markers_in_the_gutter() {
        let mut ed = editor("a\nb\nc\n");
        ed.buffer_mut().set_hunks(vec![
            (
                1,
                1,
                orbit_core::diagnostics::HunkKind::Changed,
                "B\n".into(),
            ),
            (
                2,
                0,
                orbit_core::diagnostics::HunkKind::Removed,
                "gone\n".into(),
            ),
        ]);
        let r = rows(&render(&ed, 20, 5, None));
        assert!(r[1].starts_with(" 2▎b"), "{:?}", r[1]);
        assert!(r[2].starts_with(" 3▔c"), "{:?}", r[2]);
    }

    #[test]
    fn popup_draws_below_the_cursor() {
        let mut ed = editor("ab");
        ed.popup = Some(orbit_core::diagnostics::Popup {
            lines: vec!["alpha".into(), "beta".into()],
            selected: Some(1),
            ..Default::default()
        });
        let r = rows(&render(&ed, 20, 5, None));
        assert!(r[1].contains("alpha") && r[2].contains("beta"), "{r:?}");
    }

    #[test]
    fn tiny_terminals_do_not_panic() {
        let ed = editor("#[a|]#bc\ndef");
        let pk = PickerView {
            title: "files".into(),
            query: "q".into(),
            items: vec!["x".into()],
            selected: 0,
            total: 1,
        };
        for (w, h) in [(1, 1), (1, 5), (2, 2), (5, 1), (0, 0), (3, 3)] {
            let area = Rect::new(0, 0, w, h);
            let mut buf = Buffer::empty(area);
            let f = Frame {
                editor: &ed,
                statusline: (vec![(" NOR ".into(), None)], vec![("1:1".into(), None)]),
                which_key: Some(vec![("f".into(), "files".into())]),
                picker: Some(&pk),
                trail: None,
                now: Instant::now(),
            };
            draw(&mut buf, area, &f);
        }
    }

    #[test]
    fn colored_theme_paints_background() {
        let mut ed = editor("#[a|]#");
        ed.theme = Theme::from_toml("t", "\"ui.background\" = { bg = \"#101010\" }").unwrap();
        let buf = render(&ed, 10, 3, None);
        assert_eq!(buf.cell((9, 0)).unwrap().bg, Color::Rgb(16, 16, 16));
    }
}
