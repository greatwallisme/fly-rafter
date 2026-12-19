// Rust guideline compliant 2026-12-11
//! The `/terminal` overlay's pure state.
//!
//! It carries retained-terminal rows, the attach snapshot, polled
//! output/state frames, and the contiguous input sequence. The host
//! performs every wire call; this module only folds replies and derives
//! the next deposit document.

use std::collections::VecDeque;

use serde_json::{Value, json};

/// The maximum scrollback lines kept by one TUI attach view.
pub const MAX_VIEW_LINES: usize = 4000;
/// The byte ceiling for interned OSC 8 hyperlink targets in one screen.
const MAX_LINK_BYTES: usize = 1024 * 1024;

/// One retained terminal row from `terminals LIST`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalRow {
    /// The browser-issued identity.
    pub id: String,
    /// The display title.
    pub title: String,
    /// The process state (`running`/`exited`/`failed`).
    pub state: String,
    /// The initial working directory.
    pub cwd: String,
    /// The live column count.
    pub cols: u16,
    /// The live row count.
    pub rows: u16,
}

impl TerminalRow {
    /// The picker detail line.
    #[must_use]
    pub fn detail(&self) -> String {
        format!(
            "{} · {}x{} · {}",
            self.state, self.cols, self.rows, self.cwd
        )
    }
}

/// One ANSI terminal colour (named 0..15, 256-indexed, or true colour).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TerminalColor {
    /// The terminal default colour.
    #[default]
    Default,
    /// A named ANSI colour (0-7 normal, 8-15 bright).
    Named(u8),
    /// A 256-colour palette index.
    Indexed(u8),
    /// A 24-bit RGB colour.
    Rgb(u8, u8, u8),
}

/// The SGR style attached to one terminal screen cell.
#[expect(
    clippy::struct_excessive_bools,
    reason = "SGR carries independent bold/dim/italic/underline/reverse flags"
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TerminalStyle {
    /// Foreground colour.
    pub fg: TerminalColor,
    /// Background colour.
    pub bg: TerminalColor,
    /// Bold / increased intensity.
    pub bold: bool,
    /// Faint / decreased intensity.
    pub dim: bool,
    /// Italic.
    pub italic: bool,
    /// Underline.
    pub underline: bool,
    /// Reverse video.
    pub reverse: bool,
}

/// One styled terminal screen cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AnsiCell {
    ch: char,
    style: TerminalStyle,
    /// Zero-based index into `AnsiScreen::links` plus one; zero means no link.
    link: u16,
    /// Display width: 1 normal, 2 wide anchor (CJK/emoji), 0 continuation.
    width: u8,
}

impl Default for AnsiCell {
    fn default() -> Self {
        Self {
            ch: ' ',
            style: TerminalStyle::default(),
            link: 0,
            width: 1,
        }
    }
}

/// One saved normal-screen state while an alternate screen is active.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SavedNormalScreen {
    cells: Vec<Vec<AnsiCell>>,
    row: usize,
    col: usize,
    saved_row: usize,
    saved_col: usize,
    scroll_top: usize,
    scroll_bottom: usize,
}

fn char_width(ch: char) -> usize {
    unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0)
}

fn resize_cells(cells: &mut Vec<Vec<AnsiCell>>, cols: usize, rows: usize) {
    for row in cells.iter_mut() {
        row.resize(cols, AnsiCell::default());
    }
    cells.resize(rows, vec![AnsiCell::default(); cols]);
}

/// Clears a range of cells, including the other half of any wide glyph.
fn clear_cells(row: &mut [AnsiCell], start: usize, end: usize, style: TerminalStyle) {
    if row.is_empty() {
        return;
    }
    let end = end.min(row.len());
    if start >= end {
        return;
    }
    let mut start = start;
    if start > 0 && row[start].width == 0 {
        start -= 1;
    }
    let len = row.len();
    let mut end = end;
    if end < len && row[end].width == 0 {
        end += 1;
    }
    let end = end.min(len);
    for cell in &mut row[start..end] {
        *cell = AnsiCell {
            ch: ' ',
            style: TerminalStyle {
                bg: style.bg,
                ..TerminalStyle::default()
            },
            link: 0,
            width: 1,
        };
    }
}

/// A small VT-style screen buffer for terminal attach output: cursor
/// movement, scrolling regions, line/char insert/delete, erase-display/line,
/// wrapping and SGR colours/styles are interpreted so cursor-addressed
/// applications render as a screen instead of a raw byte log.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "VT private modes (cursor visibility, alt screen, mouse click/drag/motion) are independent flags"
)]
struct AnsiScreen {
    cols: usize,
    rows: usize,
    cells: Vec<Vec<AnsiCell>>,
    /// Rows scrolled off the top of the full screen (bounded history).
    history: VecDeque<Vec<AnsiCell>>,
    /// Total retained line ceiling (history plus the visible screen).
    line_limit: usize,
    row: usize,
    col: usize,
    saved_row: usize,
    saved_col: usize,
    pending: String,
    style: TerminalStyle,
    scroll_top: usize,
    scroll_bottom: usize,
    /// The latest OSC 0/2 window title.
    title: Option<String>,
    /// The current OSC 8 hyperlink target index, when open.
    current_link: Option<usize>,
    /// Interned OSC 8 hyperlink targets.
    links: Vec<String>,
    /// Whether the alternate screen is currently shown.
    alt_active: bool,
    /// The saved normal-screen state while the alternate screen is active.
    saved_normal: Option<SavedNormalScreen>,
    /// Whether the cursor is visible (`CSI ?25h/l`).
    cursor_visible: bool,
    /// Whether the application enabled mouse reporting.
    mouse_reporting: bool,
    /// Whether the application enabled drag-event reporting (`?1002h`).
    mouse_drag: bool,
    /// Whether the application enabled any-motion mouse reporting (`?1003h`).
    mouse_motion: bool,
    /// Monotonic count of full-screen scroll-up lines (the scroll anchor).
    scroll_epoch: u64,
    /// Total interned OSC 8 URI bytes retained in [`Self::links`].
    link_bytes: usize,
}

impl AnsiScreen {
    fn new(cols: usize, rows: usize) -> Self {
        let cols = cols.max(1);
        let rows = rows.max(1);
        Self {
            cols,
            rows,
            cells: vec![vec![AnsiCell::default(); cols]; rows],
            history: VecDeque::new(),
            line_limit: MAX_VIEW_LINES,
            row: 0,
            col: 0,
            saved_row: 0,
            saved_col: 0,
            pending: String::new(),
            style: TerminalStyle::default(),
            scroll_top: 0,
            scroll_bottom: rows - 1,
            title: None,
            current_link: None,
            links: Vec::new(),
            alt_active: false,
            saved_normal: None,
            cursor_visible: true,
            mouse_reporting: false,
            mouse_drag: false,
            mouse_motion: false,
            scroll_epoch: 0,
            link_bytes: 0,
        }
    }

    fn set_history_limit(&mut self, limit: usize) {
        self.line_limit = limit;
        self.trim_history();
    }

    const fn cursor_visible(&self) -> bool {
        self.cursor_visible
    }

    const fn alt_screen(&self) -> bool {
        self.alt_active
    }

    const fn mouse_reporting(&self) -> bool {
        self.mouse_reporting
    }

    const fn mouse_drag(&self) -> bool {
        self.mouse_drag
    }

    const fn mouse_motion(&self) -> bool {
        self.mouse_motion
    }

    const fn scroll_epoch(&self) -> u64 {
        self.scroll_epoch
    }

    fn trim_history(&mut self) {
        let cap = self.line_limit.saturating_sub(self.rows);
        while self.history.len() > cap {
            self.history.pop_front();
        }
    }

    /// Returns the cursor row including active scrollback history plus column.
    fn cursor(&self) -> (usize, usize) {
        let history = if self.alt_active {
            0
        } else {
            self.history.len()
        };
        (history + self.row, self.col)
    }

    fn set_alt(&mut self, enable: bool) {
        if enable == self.alt_active {
            return;
        }
        if enable {
            let saved = SavedNormalScreen {
                cells: std::mem::replace(
                    &mut self.cells,
                    vec![vec![AnsiCell::default(); self.cols]; self.rows],
                ),
                row: self.row,
                col: self.col,
                saved_row: self.saved_row,
                saved_col: self.saved_col,
                scroll_top: self.scroll_top,
                scroll_bottom: self.scroll_bottom,
            };
            self.saved_normal = Some(saved);
            self.alt_active = true;
            self.row = 0;
            self.col = 0;
            self.saved_row = 0;
            self.saved_col = 0;
            self.scroll_top = 0;
            self.scroll_bottom = self.rows - 1;
        } else if let Some(saved) = self.saved_normal.take() {
            self.cells = saved.cells;
            self.row = saved.row.min(self.rows - 1);
            self.col = saved.col.min(self.cols - 1);
            self.saved_row = saved.saved_row.min(self.rows - 1);
            self.saved_col = saved.saved_col.min(self.cols - 1);
            self.scroll_top = saved.scroll_top.min(self.rows - 1);
            self.scroll_bottom = saved.scroll_bottom.min(self.rows - 1);
            self.alt_active = false;
        }
    }

    /// Resizes the screen buffer, preserving the visible cell contents in the
    /// top-left corner and clamping the cursor/scroll region.
    fn resize(&mut self, cols: usize, rows: usize) {
        let cols = cols.max(1);
        let rows = rows.max(1);
        if cols == self.cols && rows == self.rows {
            return;
        }
        resize_cells(&mut self.cells, cols, rows);
        if let Some(saved) = self.saved_normal.as_mut() {
            resize_cells(&mut saved.cells, cols, rows);
            saved.row = saved.row.min(rows - 1);
            saved.col = saved.col.min(cols - 1);
            saved.saved_row = saved.saved_row.min(rows - 1);
            saved.saved_col = saved.saved_col.min(cols - 1);
            saved.scroll_top = saved.scroll_top.min(rows - 1);
            saved.scroll_bottom = saved.scroll_bottom.min(rows - 1);
        }
        self.cols = cols;
        self.rows = rows;
        self.row = self.row.min(rows - 1);
        self.col = self.col.min(cols - 1);
        self.scroll_top = 0;
        self.scroll_bottom = rows - 1;
        self.trim_history();
    }

    fn feed(&mut self, text: &str) {
        for ch in text.chars() {
            if !self.pending.is_empty() {
                self.pending.push(ch);
                if self.pending.starts_with("\x1b]") {
                    let complete = ch == '\x07' || self.pending.ends_with("\x1b\\");
                    if complete {
                        let sequence = std::mem::take(&mut self.pending);
                        self.apply_osc(&sequence);
                    } else if self.pending.len() > 4096 {
                        self.pending.clear();
                    }
                    continue;
                }
                let byte = u32::from(ch);
                if self.pending.starts_with("\x1b[") {
                    if self.pending.len() > 2
                        && ((0x40..=0x7e).contains(&byte) || self.pending.len() > 96)
                    {
                        let sequence = std::mem::take(&mut self.pending);
                        self.apply_sequence(&sequence);
                    }
                    continue;
                }
                if (0x20..=0x2f).contains(&byte) {
                    if self.pending.len() > 96 {
                        self.pending.clear();
                    }
                    continue;
                }
                if (0x30..=0x7e).contains(&byte) {
                    let sequence = std::mem::take(&mut self.pending);
                    self.apply_escape(&sequence);
                } else {
                    self.pending.clear();
                }
                continue;
            }
            match ch {
                '\x1b' => self.pending.push(ch),
                '\r' => self.col = 0,
                '\n' => self.newline(),
                '\u{8}' => {
                    self.col = self.col.saturating_sub(1);
                    if self.col > 0
                        && self
                            .cells
                            .get(self.row)
                            .and_then(|row| row.get(self.col))
                            .is_some_and(|cell| cell.width == 0)
                    {
                        self.col -= 1;
                    }
                }
                '\t' => {
                    let next = (self.col / 8 + 1) * 8;
                    self.col = next.min(self.cols.saturating_sub(1));
                }
                other if !other.is_control() => self.put(other),
                _ => {}
            }
        }
    }

    /// Applies one non-CSI, non-OSC escape sequence (save/restore cursor,
    /// index/reverse-index, next-line, and full reset).
    fn apply_escape(&mut self, sequence: &str) {
        match sequence {
            "\x1b7" => {
                self.saved_row = self.row;
                self.saved_col = self.col;
            }
            "\x1b8" => {
                self.row = self.saved_row.min(self.rows - 1);
                self.col = self.saved_col.min(self.cols - 1);
            }
            "\x1bD" => {
                if self.row == self.scroll_bottom {
                    self.scroll_up(1);
                } else if self.row + 1 < self.rows {
                    self.row += 1;
                }
            }
            "\x1bM" => {
                if self.row == self.scroll_top {
                    self.scroll_down(1);
                } else if self.row > 0 {
                    self.row -= 1;
                }
            }
            "\x1bE" => self.newline(),
            "\x1bc" => {
                for row in 0..self.rows {
                    self.cells[row].fill(AnsiCell::default());
                }
                self.row = 0;
                self.col = 0;
                self.style = TerminalStyle::default();
                self.scroll_top = 0;
                self.scroll_bottom = self.rows - 1;
            }
            _ => {}
        }
    }

    /// Applies one OSC sequence: window title (0/2) and hyperlink (8).
    fn apply_osc(&mut self, sequence: &str) {
        let Some(body) = sequence.strip_prefix("\x1b]") else {
            return;
        };
        let body = body
            .strip_suffix('\x07')
            .or_else(|| body.strip_suffix("\x1b\\"))
            .unwrap_or(body);
        let (selector, payload) = body.split_once(';').unwrap_or((body, ""));
        match selector {
            "0" | "2" => {
                if !payload.trim().is_empty() {
                    self.title = Some(payload.to_owned());
                }
            }
            "8" => {
                let (_, uri) = payload.split_once(';').unwrap_or(("", payload));
                if uri.is_empty() {
                    self.current_link = None;
                } else if let Some(index) = self.links.iter().position(|link| link == uri) {
                    self.current_link = Some(index);
                } else if self.links.len() < usize::from(u16::MAX)
                    && self.link_bytes.saturating_add(uri.len()) <= MAX_LINK_BYTES
                {
                    self.link_bytes = self.link_bytes.saturating_add(uri.len());
                    self.links.push(uri.to_owned());
                    self.current_link = Some(self.links.len() - 1);
                } else {
                    self.current_link = None;
                }
            }
            _ => {}
        }
    }

    fn put(&mut self, ch: char) {
        let width = char_width(ch);
        if width == 0 {
            // Combining marks attach to the previous cell; the lightweight
            // cell model keeps the base glyph.
            return;
        }
        let width = width.min(2);
        if self.col + width > self.cols {
            self.col = 0;
            self.newline();
        }
        let link = self.current_link.map_or(0, |index| {
            u16::try_from(index)
                .ok()
                .and_then(|value| value.checked_add(1))
                .unwrap_or(0)
        });
        let style = self.style;
        if let Some(row) = self.cells.get_mut(self.row) {
            for index in self.col..(self.col + width).min(row.len()) {
                let existing = row[index].width;
                if existing == 0 && index > 0 {
                    row[index - 1] = AnsiCell::default();
                } else if existing == 2 && index + 1 < row.len() {
                    row[index + 1] = AnsiCell::default();
                }
            }
            if let Some(cell) = row.get_mut(self.col) {
                *cell = AnsiCell {
                    ch,
                    style,
                    link,
                    width: u8::try_from(width).unwrap_or(1),
                };
            }
            if width == 2
                && let Some(cell) = row.get_mut(self.col + 1)
            {
                *cell = AnsiCell {
                    ch: ' ',
                    style,
                    link,
                    width: 0,
                };
            }
        }
        self.col += width;
    }

    fn newline(&mut self) {
        self.col = 0;
        if self.row == self.scroll_bottom {
            self.scroll_up(1);
        } else if self.row + 1 < self.rows {
            self.row += 1;
        }
    }

    fn scroll_up(&mut self, count: usize) {
        let top = self.scroll_top.min(self.rows - 1);
        let bottom = self.scroll_bottom.min(self.rows - 1).max(top);
        let height = bottom - top + 1;
        let count = count.min(height);
        for _ in 0..count {
            let removed = self.cells.remove(top);
            if top == 0 && bottom == self.rows - 1 && !self.alt_active {
                self.history.push_back(removed);
                self.scroll_epoch = self.scroll_epoch.saturating_add(1);
                self.trim_history();
            }
            self.cells
                .insert(bottom, vec![AnsiCell::default(); self.cols]);
        }
    }

    fn scroll_down(&mut self, count: usize) {
        let top = self.scroll_top.min(self.rows - 1);
        let bottom = self.scroll_bottom.min(self.rows - 1).max(top);
        let height = bottom - top + 1;
        let count = count.min(height);
        for _ in 0..count {
            self.cells.remove(bottom);
            self.cells.insert(top, vec![AnsiCell::default(); self.cols]);
        }
    }

    fn erase_row(&mut self, row: usize) {
        let style = TerminalStyle {
            bg: self.style.bg,
            ..TerminalStyle::default()
        };
        if let Some(cells) = self.cells.get_mut(row) {
            cells.fill(AnsiCell {
                ch: ' ',
                style,
                link: 0,
                width: 1,
            });
        }
    }

    fn apply_sgr(&mut self, params: &str) {
        fn byte(value: usize) -> u8 {
            u8::try_from(value).unwrap_or(u8::MAX)
        }
        let numbers: Vec<usize> = if params.is_empty() {
            vec![0]
        } else {
            params
                .split(';')
                .map(|part| part.parse::<usize>().unwrap_or(0))
                .collect()
        };
        let mut index = 0_usize;
        while index < numbers.len() {
            let code = numbers[index];
            match code {
                0 => self.style = TerminalStyle::default(),
                1 => self.style.bold = true,
                2 => self.style.dim = true,
                3 => self.style.italic = true,
                4 => self.style.underline = true,
                7 => self.style.reverse = true,
                22 => {
                    self.style.bold = false;
                    self.style.dim = false;
                }
                23 => self.style.italic = false,
                24 => self.style.underline = false,
                27 => self.style.reverse = false,
                30..=37 => self.style.fg = TerminalColor::Named(byte(code - 30)),
                39 => self.style.fg = TerminalColor::Default,
                40..=47 => self.style.bg = TerminalColor::Named(byte(code - 40)),
                49 => self.style.bg = TerminalColor::Default,
                90..=97 => self.style.fg = TerminalColor::Named(byte(code - 90 + 8)),
                100..=107 => self.style.bg = TerminalColor::Named(byte(code - 100 + 8)),
                38 | 48 => {
                    let foreground = code == 38;
                    let Some(kind) = numbers.get(index + 1).copied() else {
                        index += 1;
                        continue;
                    };
                    let mut color = None;
                    let mut consumed = 1_usize;
                    match kind {
                        5 => {
                            if let Some(value) = numbers.get(index + 2) {
                                color = Some(TerminalColor::Indexed(byte(*value)));
                                consumed = 2;
                            }
                        }
                        2 => {
                            if let (Some(r), Some(g), Some(b)) = (
                                numbers.get(index + 2),
                                numbers.get(index + 3),
                                numbers.get(index + 4),
                            ) {
                                color = Some(TerminalColor::Rgb(byte(*r), byte(*g), byte(*b)));
                                consumed = 4;
                            }
                        }
                        _ => {}
                    }
                    if let Some(color) = color {
                        if foreground {
                            self.style.fg = color;
                        } else {
                            self.style.bg = color;
                        }
                    }
                    index += consumed;
                }
                _ => {}
            }
            index += 1;
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the CSI dispatch handles cursor, scroll region, erase and line/char edits in one match"
    )]
    fn apply_sequence(&mut self, sequence: &str) {
        let Some(csi) = sequence.strip_prefix("\x1b[") else {
            return;
        };
        let Some(final_byte) = csi.chars().last() else {
            return;
        };
        let params = &csi[..csi.len().saturating_sub(final_byte.len_utf8())];
        if let Some(private) = params.strip_prefix('?') {
            if matches!(final_byte, 'h' | 'l') {
                let enable = final_byte == 'h';
                for mode in private
                    .split(';')
                    .filter_map(|part| part.parse::<u16>().ok())
                {
                    match mode {
                        25 => self.cursor_visible = enable,
                        47 | 1047 | 1049 => self.set_alt(enable),
                        1000 | 1006 | 1015 => self.mouse_reporting = enable,
                        1002 => {
                            self.mouse_reporting = enable;
                            self.mouse_drag = enable;
                        }
                        1003 => {
                            self.mouse_reporting = enable;
                            self.mouse_drag = enable;
                            self.mouse_motion = enable;
                        }
                        _ => {}
                    }
                }
            }
            return;
        }
        if final_byte == 'm' {
            self.apply_sgr(params);
            return;
        }
        let numbers: Vec<usize> = params
            .split(';')
            .map(|part| part.parse::<usize>().unwrap_or(0))
            .collect();
        let first = numbers.first().copied().unwrap_or(0);
        let amount = first.max(1);
        match final_byte {
            'H' | 'f' => {
                let row = numbers.first().copied().unwrap_or(1).max(1);
                let col = numbers.get(1).copied().unwrap_or(1).max(1);
                self.row = (row - 1).min(self.rows - 1);
                self.col = (col - 1).min(self.cols - 1);
            }
            'A' => self.row = self.row.saturating_sub(amount),
            'B' => self.row = (self.row + amount).min(self.rows - 1),
            'C' => self.col = (self.col + amount).min(self.cols - 1),
            'D' => self.col = self.col.saturating_sub(amount),
            'G' => self.col = (amount - 1).min(self.cols - 1),
            'r' => {
                let top = numbers.first().copied().unwrap_or(1).max(1);
                let bottom = numbers.get(1).copied().unwrap_or(self.rows).max(1);
                let top = (top - 1).min(self.rows - 1);
                let bottom = (bottom - 1).min(self.rows - 1).max(top);
                self.scroll_top = top;
                self.scroll_bottom = bottom;
                self.row = top;
                self.col = 0;
            }
            'J' => match first {
                0 => {
                    let style = self.style;
                    if let Some(row) = self.cells.get_mut(self.row) {
                        clear_cells(row, self.col.min(self.cols), self.cols, style);
                    }
                    for row in self.row + 1..self.rows {
                        self.erase_row(row);
                    }
                }
                1 => {
                    let style = self.style;
                    if let Some(row) = self.cells.get_mut(self.row) {
                        let end = self.col.saturating_add(1).min(self.cols);
                        clear_cells(row, 0, end, style);
                    }
                    for row in 0..self.row {
                        self.erase_row(row);
                    }
                }
                2 => {
                    for row in 0..self.rows {
                        self.erase_row(row);
                    }
                }
                3 => self.history.clear(),
                _ => {}
            },
            'K' => {
                let style = self.style;
                if let Some(row) = self.cells.get_mut(self.row) {
                    match first {
                        0 => clear_cells(row, self.col, self.cols, style),
                        1 => clear_cells(row, 0, self.col.saturating_add(1), style),
                        2 => row.fill(AnsiCell::default()),
                        _ => {}
                    }
                }
            }
            'X' => {
                let style = self.style;
                if let Some(row) = self.cells.get_mut(self.row) {
                    let end = (self.col + amount).min(self.cols);
                    clear_cells(row, self.col, end, style);
                }
            }
            'L' => {
                if self.row >= self.scroll_top && self.row <= self.scroll_bottom {
                    for _ in 0..amount.min(self.scroll_bottom - self.row + 1) {
                        self.cells.remove(self.scroll_bottom);
                        self.cells
                            .insert(self.row, vec![AnsiCell::default(); self.cols]);
                    }
                }
            }
            'M' => {
                if self.row >= self.scroll_top && self.row <= self.scroll_bottom {
                    for _ in 0..amount.min(self.scroll_bottom - self.row + 1) {
                        self.cells.remove(self.row);
                        self.cells
                            .insert(self.scroll_bottom, vec![AnsiCell::default(); self.cols]);
                    }
                }
            }
            '@' => {
                if let Some(row) = self.cells.get_mut(self.row) {
                    let count = amount.min(self.cols - self.col);
                    for _ in 0..count {
                        row.insert(self.col, AnsiCell::default());
                        row.pop();
                    }
                }
            }
            'P' => {
                if let Some(row) = self.cells.get_mut(self.row) {
                    let count = amount.min(self.cols - self.col);
                    for _ in 0..count {
                        row.remove(self.col);
                        row.push(AnsiCell::default());
                    }
                }
            }
            'S' => self.scroll_up(amount),
            'T' => self.scroll_down(amount),
            _ => {}
        }
    }

    fn link_at(&self, row: usize, col: usize) -> Option<&str> {
        let cell = self.cells.get(row)?.get(col)?;
        if cell.link == 0 {
            return None;
        }
        self.links
            .get(usize::from(cell.link - 1))
            .map(String::as_str)
    }

    fn active_history_len(&self) -> usize {
        if self.alt_active {
            0
        } else {
            self.history.len()
        }
    }

    fn line_count(&self) -> usize {
        self.active_history_len() + self.rows
    }

    fn row_ref(&self, line: usize) -> Option<&[AnsiCell]> {
        let history = self.active_history_len();
        if line < history {
            self.history.get(line).map(Vec::as_slice)
        } else {
            self.cells.get(line - history).map(Vec::as_slice)
        }
    }

    fn lines(&self) -> Vec<String> {
        let mut lines: Vec<String> = (0..self.line_count())
            .filter_map(|line| self.row_ref(line).map(row_text))
            .collect();
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        lines
    }

    fn styled_lines(&self) -> Vec<Vec<(char, TerminalStyle)>> {
        (0..self.line_count())
            .filter_map(|line| self.row_ref(line).map(row_styled))
            .collect()
    }

    fn styled_lines_range(&self, start: usize, count: usize) -> Vec<Vec<(char, TerminalStyle)>> {
        let end = start.saturating_add(count).min(self.line_count());
        (start..end)
            .filter_map(|line| self.row_ref(line).map(row_styled))
            .collect()
    }
}

fn row_text(row: &[AnsiCell]) -> String {
    let mut text: String = row
        .iter()
        .filter(|cell| cell.width != 0)
        .map(|cell| cell.ch)
        .collect();
    while text.ends_with(' ') {
        text.pop();
    }
    text
}

fn row_styled(row: &[AnsiCell]) -> Vec<(char, TerminalStyle)> {
    let end = row
        .iter()
        .rposition(|cell| cell.ch != ' ' || cell.width == 2)
        .map_or(0, |index| index + 1);
    row[..end]
        .iter()
        .filter(|cell| cell.width != 0)
        .map(|cell| {
            let mut style = cell.style;
            if cell.link != 0 {
                style.underline = true;
            }
            (cell.ch, style)
        })
        .collect()
}

/// One local text selection in terminal content coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalSelection {
    /// Anchor content line (including history).
    pub anchor_line: usize,
    /// Anchor display column.
    pub anchor_col: usize,
    /// Focus content line.
    pub focus_line: usize,
    /// Focus display column.
    pub focus_col: usize,
    /// Whether a drag is in progress.
    pub dragging: bool,
}

impl TerminalSelection {
    /// Returns the normalized top-left and bottom-right coordinates.
    #[must_use]
    pub const fn ordered(self) -> ((usize, usize), (usize, usize)) {
        let anchor_first = self.anchor_line < self.focus_line
            || (self.anchor_line == self.focus_line && self.anchor_col <= self.focus_col);
        if anchor_first {
            (
                (self.anchor_line, self.anchor_col),
                (self.focus_line, self.focus_col),
            )
        } else {
            (
                (self.focus_line, self.focus_col),
                (self.anchor_line, self.anchor_col),
            )
        }
    }
}

/// One scrollback search match in content coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalMatch {
    /// Content line index (including history).
    pub line: usize,
    /// First display column.
    pub start_col: usize,
    /// Last display column.
    pub end_col: usize,
}

/// The active terminal scrollback search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalSearch {
    /// The query text.
    pub query: String,
    /// All matches in chronological order.
    pub matches: Vec<TerminalMatch>,
    /// Index of the selected match.
    pub selected: usize,
}

/// One open terminal attach overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalView {
    /// The browser identity.
    pub id: String,
    /// The display title.
    pub title: String,
    /// The shell name from the opening info, when present.
    pub shell: Option<String>,
    /// The attach stream identity.
    pub stream_id: String,
    /// The poll cursor.
    pub cursor: u64,
    /// The visible scrollback text.
    pub text: String,
    /// Scroll-back offset from the bottom (0 follows the newest output).
    pub scroll: u16,
    /// Whether the latest state frame says this stream may write.
    pub writable: bool,
    /// Whether the stream closed.
    pub closed: bool,
    /// The process exit code when the stream reported an exit.
    pub exit_code: Option<i64>,
    /// Lines that arrived while the view was scrolled away from live.
    pub new_lines: u32,
    /// A transient border flash message and its expiry timestamp.
    flash: Option<(String, i64)>,
    /// The local text selection, independent of scroll.
    selection: Option<TerminalSelection>,
    /// The active scrollback search, when open.
    search: Option<TerminalSearch>,
    /// The next input command sequence (starts at 1).
    pub input_sequence: u64,
    /// Parsed screen when ANSI cursor addressing was observed.
    screen: Option<AnsiScreen>,
    /// The last cols/rows sent (or observed) for this attach stream.
    cols: u16,
    rows: u16,
    /// Maximum retained scrollback lines for this view.
    max_lines: usize,
}

impl TerminalView {
    /// Folds one `ATTACH_OPEN` reply (`{stream:{streamId,open}}`).
    ///
    /// # Errors
    ///
    /// A missing stream id or snapshot shape.
    pub fn from_open(id: &str, reply: &Value) -> Result<Self, String> {
        let stream = reply
            .get("stream")
            .ok_or_else(|| "terminal attach reply carries no stream".to_owned())?;
        let stream_id = stream
            .get("streamId")
            .and_then(Value::as_str)
            .ok_or_else(|| "terminal attach reply carries no streamId".to_owned())?;
        let open = stream
            .get("open")
            .ok_or_else(|| "terminal attach reply carries no opening frame".to_owned())?;
        let screen = open
            .get("screen")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let title = open
            .pointer("/info/title")
            .and_then(Value::as_str)
            .unwrap_or(id)
            .to_owned();
        let shell = open
            .pointer("/info/shell/name")
            .and_then(Value::as_str)
            .filter(|name| !name.trim().is_empty())
            .map(str::to_owned);
        let cols = open
            .pointer("/info/cols")
            .and_then(Value::as_u64)
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(80);
        let rows = open
            .pointer("/info/rows")
            .and_then(Value::as_u64)
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(24);
        let initial = if needs_screen(screen) {
            screen.to_owned()
        } else {
            trim_lines(screen, MAX_VIEW_LINES)
        };
        let parsed_screen = needs_screen(&initial).then(|| {
            let mut parsed = AnsiScreen::new(cols, rows);
            parsed.set_history_limit(MAX_VIEW_LINES);
            parsed.feed(&initial);
            parsed
        });
        Ok(Self {
            id: id.to_owned(),
            title,
            shell,
            stream_id: stream_id.to_owned(),
            cursor: open
                .get("sequence")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
            text: initial,
            scroll: 0,
            writable: open
                .get("writable")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            closed: false,
            exit_code: open.pointer("/info/exitCode").and_then(Value::as_i64),
            new_lines: 0,
            flash: None,
            selection: None,
            search: None,
            input_sequence: 1,
            screen: parsed_screen,
            cols: u16::try_from(cols).unwrap_or(u16::MAX),
            rows: u16::try_from(rows).unwrap_or(u16::MAX),
            max_lines: MAX_VIEW_LINES,
        })
    }

    /// Folds one `ATTACH_POLL` reply (`{frames,cursor,closed}`).
    ///
    /// # Errors
    ///
    /// A malformed reply shape or a frame that carries a terminal error.
    pub fn apply_poll(&mut self, reply: &Value) -> Result<bool, String> {
        let frames = reply
            .get("frames")
            .and_then(Value::as_array)
            .ok_or_else(|| "terminal poll reply carries no frames".to_owned())?;
        let before_epoch = self.line_epoch();
        let was_closed = self.closed;
        let was_writable = self.writable;
        let mut changed = false;
        let mut had_output = false;
        self.cursor = reply
            .get("cursor")
            .and_then(Value::as_u64)
            .unwrap_or(self.cursor);
        self.closed = reply
            .get("closed")
            .and_then(Value::as_bool)
            .unwrap_or(self.closed);
        for frame in frames {
            match frame.get("type").and_then(Value::as_str).unwrap_or("") {
                "output" => {
                    if let Some(data) = frame.get("data").and_then(Value::as_str) {
                        changed = true;
                        had_output = true;
                        if let Some(screen) = self.screen.as_mut() {
                            screen.feed(data);
                        } else if needs_screen(data) {
                            let mut screen = AnsiScreen::new(
                                usize::from(self.cols.max(1)),
                                usize::from(self.rows.max(1)),
                            );
                            screen.set_history_limit(self.max_lines);
                            screen.feed(&self.text);
                            screen.feed(data);
                            self.screen = Some(screen);
                        } else {
                            self.text.push_str(data);
                            self.text = trim_lines(&self.text, self.max_lines);
                        }
                    }
                }
                "state" => {
                    changed = true;
                    self.writable = frame
                        .get("writable")
                        .and_then(Value::as_bool)
                        .unwrap_or(self.writable);
                    if let Some(title) = frame.pointer("/info/title").and_then(Value::as_str) {
                        title.clone_into(&mut self.title);
                    }
                    if let Some(code) = frame.pointer("/info/exitCode").and_then(Value::as_i64) {
                        self.exit_code = Some(code);
                    }
                    if frame.pointer("/info/state").and_then(Value::as_str) == Some("exited")
                        || frame.pointer("/info/state").and_then(Value::as_str) == Some("failed")
                    {
                        self.writable = false;
                    }
                }
                "error" => {
                    let message = frame
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("terminal stream failed");
                    return Err(message.to_owned());
                }
                _ => {}
            }
        }
        if self.closed {
            self.writable = false;
        }
        if had_output && self.scroll > 0 {
            let delta = self.line_epoch().saturating_sub(before_epoch);
            if delta > 0 {
                let added = u16::try_from(delta).unwrap_or(u16::MAX);
                let cursor_line = self.cursor().map_or(0, |(line, _)| line.saturating_add(1));
                let total = self.line_count().max(cursor_line);
                let max_scroll = total.saturating_sub(usize::from(self.rows.max(1)));
                self.scroll = self
                    .scroll
                    .saturating_add(added)
                    .min(u16::try_from(max_scroll).unwrap_or(u16::MAX));
                self.new_lines = self
                    .new_lines
                    .saturating_add(u32::try_from(delta).unwrap_or(u32::MAX));
            }
        } else if self.scroll == 0 {
            self.new_lines = 0;
        }
        changed |= self.closed != was_closed || self.writable != was_writable;
        Ok(changed)
    }

    /// Builds the next input command (`write`), advancing the sequence.
    #[must_use]
    pub fn input_command(&mut self, data: &str) -> Value {
        let sequence = self.input_sequence;
        self.input_sequence = self.input_sequence.saturating_add(1);
        json!({ "type": "write", "sequence": sequence, "data": data })
    }

    /// Builds a `resize` input command when the requested dimensions differ
    /// from the last observed/sent values; advances the sequence.
    #[must_use]
    pub fn resize_command(&mut self, cols: u16, rows: u16) -> Option<Value> {
        if self.closed {
            return None;
        }
        let cols = cols.max(2);
        let rows = rows.max(1);
        if cols == self.cols && rows == self.rows {
            return None;
        }
        self.cols = cols;
        self.rows = rows;
        if let Some(screen) = self.screen.as_mut() {
            screen.resize(usize::from(cols), usize::from(rows));
        }
        let sequence = self.input_sequence;
        self.input_sequence = self.input_sequence.saturating_add(1);
        Some(json!({
            "type": "resize",
            "sequence": sequence,
            "cols": cols,
            "rows": rows
        }))
    }

    /// Sets the retained scrollback ceiling (clamped to a sane range).
    pub fn set_scrollback_limit(&mut self, limit: usize) {
        self.max_lines = limit.clamp(100, 100_000);
        if let Some(screen) = self.screen.as_mut() {
            screen.set_history_limit(self.max_lines);
        } else {
            self.text = trim_lines(&self.text, self.max_lines);
        }
    }

    /// Scrolls by `delta` lines (positive moves back into history).
    pub fn scroll_by(&mut self, delta: i32) {
        let next = i32::from(self.scroll).saturating_add(delta).max(0);
        self.scroll = u16::try_from(next).unwrap_or(u16::MAX);
        if self.scroll == 0 {
            self.new_lines = 0;
        }
    }

    /// Sets the scroll-back offset and resets the unseen-line counter when
    /// returning to live.
    pub const fn scroll_to(&mut self, offset: u16) {
        self.scroll = offset;
        if offset == 0 {
            self.new_lines = 0;
        }
    }

    /// Number of lines newly arrived while scrolled away from live.
    #[must_use]
    pub const fn new_lines(&self) -> u32 {
        self.new_lines
    }

    /// Stores a transient border message for `now_ms` (2.5s window).
    pub fn set_flash(&mut self, text: impl Into<String>, now_ms: i64) {
        self.flash = Some((text.into(), now_ms.saturating_add(2500)));
    }

    /// The active transient border message, when unexpired.
    #[must_use]
    pub fn flash_text(&self, now_ms: i64) -> Option<&str> {
        self.flash
            .as_ref()
            .filter(|(_, expires)| now_ms < *expires)
            .map(|(text, _)| text.as_str())
    }

    /// Drops an expired transient border message; returns whether it expired.
    pub fn expire_flash(&mut self, now_ms: i64) -> bool {
        if self
            .flash
            .as_ref()
            .is_some_and(|(_, expires)| now_ms >= *expires)
        {
            self.flash = None;
            true
        } else {
            false
        }
    }

    /// Whether the application enabled mouse reporting.
    #[must_use]
    pub fn mouse_reporting(&self) -> bool {
        self.screen
            .as_ref()
            .is_some_and(AnsiScreen::mouse_reporting)
    }

    /// Whether the application enabled drag-event mouse reporting (`?1002h`).
    #[must_use]
    pub fn mouse_drag(&self) -> bool {
        self.screen.as_ref().is_some_and(AnsiScreen::mouse_drag)
    }

    /// Whether the application enabled any-motion mouse reporting (`?1003h`).
    #[must_use]
    pub fn mouse_motion(&self) -> bool {
        self.screen.as_ref().is_some_and(AnsiScreen::mouse_motion)
    }

    /// Whether the alternate screen is active.
    #[must_use]
    pub fn alt_screen(&self) -> bool {
        self.screen.as_ref().is_some_and(AnsiScreen::alt_screen)
    }

    /// Whether the cursor is currently visible (`CSI ?25h/l`).
    #[must_use]
    pub fn cursor_visible(&self) -> bool {
        self.screen.as_ref().is_none_or(AnsiScreen::cursor_visible)
    }

    /// Returns the screen cursor as `(line, column)` including scrollback.
    #[must_use]
    pub fn cursor(&self) -> Option<(usize, usize)> {
        self.screen.as_ref().map(AnsiScreen::cursor)
    }

    /// Total content lines retained by this view.
    #[must_use]
    pub fn line_count(&self) -> usize {
        if let Some(screen) = &self.screen {
            return screen.line_count();
        }
        self.text.lines().count()
    }

    /// Monotonic count of lines that scrolled off the top (the scroll anchor).
    fn line_epoch(&self) -> u64 {
        if let Some(screen) = &self.screen {
            return screen.scroll_epoch();
        }
        u64::try_from(self.text.lines().count()).unwrap_or(u64::MAX)
    }

    /// The top line index visible in a viewport of `height` rows.
    #[must_use]
    pub fn scroll_top(&self, height: usize) -> usize {
        let cursor_line = self.cursor().map_or(0, |(line, _)| line.saturating_add(1));
        let total = self.line_count().max(cursor_line);
        let max_scroll = total.saturating_sub(height);
        let back = usize::from(self.scroll).min(max_scroll);
        max_scroll.saturating_sub(back)
    }

    /// Starts a local selection at `(line, column)`.
    pub const fn start_selection(&mut self, line: usize, column: usize) {
        self.selection = Some(TerminalSelection {
            anchor_line: line,
            anchor_col: column,
            focus_line: line,
            focus_col: column,
            dragging: true,
        });
    }

    /// Updates the active selection focus while dragging.
    pub const fn update_selection(&mut self, line: usize, column: usize) {
        if let Some(selection) = self.selection.as_mut()
            && selection.dragging
        {
            selection.focus_line = line;
            selection.focus_col = column;
        }
    }

    /// Finishes the active selection, dropping a zero-width click.
    pub const fn finish_selection(&mut self) {
        if let Some(selection) = self.selection.as_mut() {
            selection.dragging = false;
            if selection.anchor_line == selection.focus_line
                && selection.anchor_col == selection.focus_col
            {
                self.selection = None;
            }
        }
    }

    /// Clears the local selection.
    pub const fn clear_selection(&mut self) {
        self.selection = None;
    }

    /// Opens the scrollback search bar.
    pub fn open_search(&mut self) {
        self.search = Some(TerminalSearch {
            query: String::new(),
            matches: Vec::new(),
            selected: 0,
        });
    }

    /// Closes the scrollback search bar.
    pub fn close_search(&mut self) {
        self.search = None;
    }

    /// The active scrollback search, when open.
    #[must_use]
    pub const fn search(&self) -> Option<&TerminalSearch> {
        self.search.as_ref()
    }

    /// Appends one character to the search query and recomputes matches.
    pub fn search_push(&mut self, ch: char) {
        if let Some(search) = self.search.as_mut() {
            search.query.push(ch);
        }
        self.recompute_search();
    }

    /// Appends pasted text to the search query (control characters dropped).
    pub fn search_insert(&mut self, text: &str) {
        if let Some(search) = self.search.as_mut() {
            for ch in text.chars().filter(|ch| !ch.is_control()) {
                search.query.push(ch);
            }
        }
        self.recompute_search();
    }

    /// Removes the last character from the search query.
    pub fn search_backspace(&mut self) {
        if let Some(search) = self.search.as_mut() {
            search.query.pop();
        }
        self.recompute_search();
    }

    /// Clears the search query and matches.
    pub fn search_clear(&mut self) {
        if let Some(search) = self.search.as_mut() {
            search.query.clear();
            search.matches.clear();
            search.selected = 0;
        }
    }

    /// Moves to the next or previous match and scrolls it into view.
    pub fn search_step(&mut self, forward: bool) {
        let Some(search) = self.search.as_mut() else {
            return;
        };
        let count = search.matches.len();
        if count == 0 {
            return;
        }
        search.selected = if forward {
            (search.selected + 1) % count
        } else {
            (search.selected + count - 1) % count
        };
        self.jump_to_search_match();
    }

    fn recompute_search(&mut self) {
        let Some(search) = self.search.as_ref() else {
            return;
        };
        let query = search.query.to_lowercase();
        if query.is_empty() {
            if let Some(search) = self.search.as_mut() {
                search.matches.clear();
                search.selected = 0;
            }
            return;
        }
        let lines = self.lines();
        let mut matches = Vec::new();
        for (line_index, line) in lines.iter().enumerate() {
            let lower = line.to_lowercase();
            let mut offset = 0_usize;
            while offset < lower.len() {
                let Some(found) = lower[offset..].find(&query) else {
                    break;
                };
                let start_byte = offset + found;
                let end_byte = start_byte + query.len();
                let start_col: usize = lower[..start_byte]
                    .chars()
                    .map(|ch| char_width(ch).max(1))
                    .sum();
                let end_col = lower[..end_byte]
                    .chars()
                    .map(|ch| char_width(ch).max(1))
                    .sum::<usize>()
                    .saturating_sub(1);
                matches.push(TerminalMatch {
                    line: line_index,
                    start_col,
                    end_col,
                });
                let advance = lower[start_byte..].chars().next().map_or(1, char::len_utf8);
                offset = start_byte + advance;
            }
        }
        let selected = matches.len().saturating_sub(1);
        if let Some(search) = self.search.as_mut() {
            search.matches = matches;
            search.selected = selected;
        }
        self.jump_to_search_match();
    }

    fn jump_to_search_match(&mut self) {
        let Some(search) = self.search.as_ref() else {
            return;
        };
        let Some(hit) = search.matches.get(search.selected) else {
            return;
        };
        let line = hit.line;
        let height = usize::from(self.rows.max(1));
        let total = self.line_count().max(
            self.cursor()
                .map_or(0, |(cursor_line, _)| cursor_line.saturating_add(1)),
        );
        let max_scroll = total.saturating_sub(height);
        if max_scroll == 0 {
            self.scroll_to(0);
            return;
        }
        let top = line.saturating_sub(height / 2).min(max_scroll);
        let back = max_scroll.saturating_sub(top);
        self.scroll_to(u16::try_from(back).unwrap_or(u16::MAX));
    }

    /// The active local selection, if any.
    #[must_use]
    pub const fn selection(&self) -> Option<TerminalSelection> {
        self.selection
    }

    /// Text covered by the active local selection.
    #[must_use]
    pub fn selected_text(&self) -> Option<String> {
        let selection = self.selection?;
        let ((start_line, start_col), (end_line, end_col)) = selection.ordered();
        let lines = self.lines();
        let mut out = Vec::new();
        for line_index in start_line..=end_line {
            let Some(line) = lines.get(line_index) else {
                continue;
            };
            let first = if line_index == start_line {
                start_col
            } else {
                0
            };
            let last = if line_index == end_line {
                end_col
            } else {
                usize::MAX
            };
            let mut column = 0_usize;
            let mut text = String::new();
            for ch in line.chars() {
                let width = char_width(ch).max(1);
                if column >= first && column <= last {
                    text.push(ch);
                }
                column += width;
                if column > last {
                    break;
                }
            }
            out.push(text.trim_end().to_owned());
        }
        let joined = out.join("\n");
        if joined.trim().is_empty() {
            None
        } else {
            Some(joined)
        }
    }

    /// The visible text lines (bounded by the configured scrollback limit).
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        if let Some(screen) = &self.screen {
            return screen.lines();
        }
        self.text.lines().map(str::to_owned).collect()
    }

    /// The visible styled cell rows for the attach overlay (plain cells for
    /// non-ANSI output).
    #[must_use]
    pub fn styled_lines(&self) -> Vec<Vec<(char, TerminalStyle)>> {
        if let Some(screen) = &self.screen {
            return screen.styled_lines();
        }
        self.text
            .lines()
            .map(|line| {
                line.chars()
                    .map(|ch| (ch, TerminalStyle::default()))
                    .collect()
            })
            .collect()
    }

    /// Styled rows for a visible window only (avoids building full history).
    #[must_use]
    pub fn styled_lines_range(
        &self,
        start: usize,
        count: usize,
    ) -> Vec<Vec<(char, TerminalStyle)>> {
        if let Some(screen) = &self.screen {
            return screen.styled_lines_range(start, count);
        }
        self.text
            .lines()
            .skip(start)
            .take(count)
            .map(|line| {
                line.chars()
                    .map(|ch| (ch, TerminalStyle::default()))
                    .collect()
            })
            .collect()
    }

    /// The latest OSC 0/2 title reported by the attached program.
    #[must_use]
    pub fn osc_title(&self) -> Option<&str> {
        self.screen.as_ref()?.title.as_deref()
    }

    /// The OSC 8 hyperlink target at one zero-based screen cell, when any.
    #[must_use]
    pub fn link_at(&self, row: usize, col: usize) -> Option<&str> {
        self.screen.as_ref()?.link_at(row, col)
    }
}

/// Parses one `terminals LIST` reply (`{terminals:[...]}`).
#[must_use]
pub fn parse_rows(reply: &Value) -> Vec<TerminalRow> {
    reply
        .get("terminals")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    Some(TerminalRow {
                        id: row.get("id")?.as_str()?.to_owned(),
                        title: row
                            .get("title")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                        state: row
                            .get("state")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                        cwd: row
                            .get("cwd")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                        cols: u16::try_from(row.get("cols").and_then(Value::as_u64).unwrap_or(0))
                            .unwrap_or(u16::MAX),
                        rows: u16::try_from(row.get("rows").and_then(Value::as_u64).unwrap_or(0))
                            .unwrap_or(u16::MAX),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Whether the stream needs screen semantics (ANSI, backspace, or CR).
fn needs_screen(text: &str) -> bool {
    text.contains('\x1b') || text.contains('\u{8}') || text.contains('\r')
}

/// Caps the scrollback to the newest [`MAX_VIEW_LINES`] lines.
fn trim_lines(text: &str, max_lines: usize) -> String {
    let mut lines: Vec<&str> = text.lines().collect();
    if lines.len() > max_lines {
        lines.drain(..lines.len() - max_lines);
        let mut out = lines.join("\n");
        if text.ends_with('\n') {
            out.push('\n');
        }
        return out;
    }
    text.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_reply_folds_the_snapshot_and_title() {
        let view = TerminalView::from_open(
            "term-1",
            &json!({"stream":{"streamId":"s-1","open":{
                "type":"snapshot","sequence":7,"screen":"one\ntwo\n",
                "info":{"title":"bash"},"writable":true
            }}}),
        )
        .expect("open");
        assert_eq!(view.stream_id, "s-1");
        assert_eq!(view.cursor, 7);
        assert_eq!(view.lines(), vec!["one", "two"]);
        assert!(view.writable);
        assert_eq!(view.input_sequence, 1);
    }

    #[test]
    fn poll_folds_output_state_and_cursor() {
        let mut view = TerminalView::from_open(
            "term-1",
            &json!({"stream":{"streamId":"s-1","open":{"sequence":1,"screen":""}}}),
        )
        .expect("open");
        view.apply_poll(&json!({
            "frames":[
                {"type":"output","sequence":2,"data":"hello\n"},
                {"type":"state","writable":false,"info":{"title":"zsh","state":"exited"}}
            ],
            "cursor":4,"closed":true
        }))
        .expect("poll");
        assert_eq!(view.text, "hello\n");
        assert_eq!(view.title, "zsh");
        assert!(!view.writable);
        assert!(view.closed);
        assert_eq!(view.cursor, 4);
    }

    #[test]
    fn input_sequence_is_contiguous() {
        let mut view = TerminalView::from_open(
            "term-1",
            &json!({"stream":{"streamId":"s-1","open":{"sequence":1,"screen":""}}}),
        )
        .expect("open");
        assert_eq!(view.input_command("a")["sequence"], json!(1));
        assert_eq!(view.input_command("b")["sequence"], json!(2));
        assert_eq!(view.input_sequence, 3);
    }

    #[test]
    fn rows_parse_the_list_shape() {
        let rows = parse_rows(&json!({"terminals":[
            {"id":"term-1","title":"bash","state":"running","cwd":"/w","cols":80,"rows":24},
            {"id":"term-2","title":"zsh","state":"exited","cwd":"/w","cols":100,"rows":30}
        ]}));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].id, "term-2");
        assert_eq!(rows[1].detail(), "exited · 100x30 · /w");
    }
    #[test]
    fn ansi_cursor_positioning_and_erase_render_a_true_screen() {
        let mut view = TerminalView::from_open(
            "term-1",
            &json!({"stream":{"streamId":"s-1","open":{
                "sequence":1,"screen":"","writable":true,
                "info":{"cols":20,"rows":5}
            }}}),
        )
        .expect("open");
        view.apply_poll(&json!({
            "frames":[{"type":"output","sequence":2,"data":"hello\u{1b}[2;1Hworld"}],
            "cursor":2,"closed":false
        }))
        .expect("poll");
        assert_eq!(view.lines(), vec!["hello", "world"]);
        view.apply_poll(&json!({
            "frames":[{"type":"output","sequence":3,"data":"\u{1b}[1;1HX\u{1b}[2;2H!\u{1b}[1;2H\u{1b}[K"}],
            "cursor":3,"closed":false
        }))
        .expect("poll");
        assert_eq!(view.lines(), vec!["X", "w!rld"]);
    }
    #[test]
    fn osc_title_and_hyperlinks_parse_without_leaching_text() {
        let mut view = TerminalView::from_open(
            "term-1",
            &json!({"stream":{"streamId":"s-1","open":{
                "sequence":1,"screen":"","writable":true,
                "info":{"cols":40,"rows":5}
            }}}),
        )
        .expect("open");
        view.apply_poll(&json!({
            "frames":[{"type":"output","sequence":2,"data":
                "before\u{1b}]0;Build shell\u{7} after\u{1b}]8;;https://example.com\u{1b}\\link\u{1b}]8;;\u{1b}\\ plain"}],
            "cursor":2,"closed":false
        }))
        .expect("poll");
        assert_eq!(view.osc_title(), Some("Build shell"));
        assert_eq!(view.lines(), vec!["before afterlink plain"]);
        let styled = view.styled_lines();
        let row = &styled[0];
        let link_col = row
            .iter()
            .position(|(ch, _)| *ch == 'l')
            .expect("link glyph");
        assert!(row[link_col].1.underline, "OSC 8 cells are underlined");
        assert_eq!(view.link_at(0, link_col), Some("https://example.com"));
        let plain_col = row
            .iter()
            .position(|(ch, _)| *ch == 'p')
            .expect("plain glyph");
        assert!(!row[plain_col].1.underline);
        assert_eq!(view.link_at(0, plain_col), None);
    }

    #[test]
    fn resize_command_changes_dimensions_and_advances_sequence() {
        let mut view = TerminalView::from_open(
            "term-1",
            &json!({"stream":{"streamId":"s-1","open":{
                "sequence":1,"screen":"","writable":true,
                "info":{"cols":80,"rows":24}
            }}}),
        )
        .expect("open");
        assert!(view.resize_command(80, 24).is_none());
        let command = view.resize_command(40, 12).expect("resize command");
        assert_eq!(command["type"], json!("resize"));
        assert_eq!(command["sequence"], json!(1));
        assert_eq!(command["cols"], json!(40));
        assert_eq!(command["rows"], json!(12));
        assert!(view.resize_command(40, 12).is_none());
    }
    #[test]
    fn ansi_screen_styles_sgr_and_scroll_regions() {
        let mut screen = AnsiScreen::new(20, 4);
        screen.feed(
            "\x1b[31;1mR\x1b[0m \x1b[32;44;4mG\x1b[0m \x1b[38;5;200mI\x1b[0m \x1b[38;2;10;20;30mT\x1b[0m",
        );
        let lines = screen.styled_lines();
        assert_eq!(lines[0][0].0, 'R');
        assert_eq!(lines[0][0].1.fg, TerminalColor::Named(1));
        assert!(lines[0][0].1.bold);
        assert_eq!(lines[0][2].0, 'G');
        assert_eq!(lines[0][2].1.fg, TerminalColor::Named(2));
        assert_eq!(lines[0][2].1.bg, TerminalColor::Named(4));
        assert!(lines[0][2].1.underline);
        assert_eq!(lines[0][4].0, 'I');
        assert_eq!(lines[0][4].1.fg, TerminalColor::Indexed(200));
        assert_eq!(lines[0][6].0, 'T');
        assert_eq!(lines[0][6].1.fg, TerminalColor::Rgb(10, 20, 30));

        let mut screen = AnsiScreen::new(10, 4);
        screen.feed("\x1b[1;1Hone\x1b[2;1Htwo\x1b[3;1Hthree\x1b[4;1Hfour");
        assert_eq!(screen.lines(), vec!["one", "two", "three", "four"]);
        screen.feed("\x1b[2;3r\x1b[2;1H\x1b[2KA\x1b[L");
        assert_eq!(
            screen.lines(),
            vec!["one", "", "A", "four"],
            "DECSTBM region + IL pushes row 2 into row 3"
        );
        screen.feed("\x1b[2;1H\x1b[M");
        assert_eq!(
            screen.lines(),
            vec!["one", "A", "", "four"],
            "DL pulls row 3 back into row 2"
        );
        screen.feed("\x1b[1;2H\x1b[P");
        assert_eq!(screen.lines()[0], "oe", "DCH deletes one cell");
        screen.feed("\x1b[1;2H\x1b[@");
        assert_eq!(screen.lines()[0], "o e", "ICH inserts one blank cell");
    }

    #[test]
    fn ansi_screen_applies_backspace_overwrite_and_cursor_position() {
        let mut screen = AnsiScreen::new(20, 4);
        screen.feed("fr> echo abc\u{8} \u{8}\u{8} \u{8}XY");
        assert_eq!(screen.lines(), vec!["fr> echo aXY"]);
        assert_eq!(screen.cursor(), (0, 12));
        screen.feed("\u{1b}[1;4H!");
        assert_eq!(screen.lines(), vec!["fr>!echo aXY"]);
    }

    #[test]
    fn ansi_screen_keeps_scrolled_history_and_restores_the_cursor() {
        let mut screen = AnsiScreen::new(10, 2);
        screen.feed("one\r\ntwo\u{1b}7\r\nthree\r\nfour\u{1b}8X");
        assert_eq!(screen.lines(), vec!["one", "two", "three", "fouX"]);
    }

    #[test]
    fn ansi_screen_erase_display_clears_history_on_three_j() {
        let mut screen = AnsiScreen::new(10, 2);
        screen.feed("one\r\ntwo\r\nthree");
        assert_eq!(screen.lines(), vec!["one", "two", "three"]);
        screen.feed("\u{1b}[H\u{1b}[2J\u{1b}[3J");
        assert_eq!(screen.lines(), Vec::<String>::new());
    }

    #[test]
    fn raw_terminal_snapshot_renders_edits_and_tracks_the_cursor() {
        let mut view = TerminalView::from_open(
            "term-1",
            &json!({"stream":{"streamId":"s-1","open":{
                "sequence":1,
                "screen":"fr> echo abc\u{8} \u{8}\u{8} \u{8}XY",
                "writable":true,
                "info":{"cols":30,"rows":5}
            }}}),
        )
        .expect("open");
        assert_eq!(view.lines(), vec!["fr> echo aXY"]);
        assert_eq!(view.cursor(), Some((0, 12)));
        view.apply_poll(&json!({
            "frames":[{"type":"output","sequence":2,"data":"\u{1b}[D\u{1b}[K"}],
            "cursor":2,"closed":false
        }))
        .expect("poll");
        assert_eq!(view.lines(), vec!["fr> echo aX"]);
        assert_eq!(view.cursor(), Some((0, 11)));
    }

    #[test]
    fn ansi_screen_alternate_buffer_and_private_modes_restore_state() {
        let mut screen = AnsiScreen::new(20, 3);
        screen.feed("fr> normal\u{1b}[?25h");
        assert!(screen.cursor_visible());
        screen.feed("\u{1b}[?1049h\u{1b}[?25l\x1b[Hvim\u{1b}[?1000h");
        assert!(screen.alt_screen());
        assert!(!screen.cursor_visible());
        assert!(screen.mouse_reporting());
        assert_eq!(screen.lines(), vec!["vim"]);
        screen.feed("\u{1b}[?1049l\u{1b}[?25h\u{1b}[?1000l");
        assert!(!screen.alt_screen());
        assert!(screen.cursor_visible());
        assert!(!screen.mouse_reporting());
        assert_eq!(screen.lines(), vec!["fr> normal"]);
    }

    #[test]
    fn ansi_screen_wide_glyphs_occupy_two_cells() {
        let mut screen = AnsiScreen::new(10, 2);
        screen.feed("A鱼B");
        assert_eq!(screen.lines(), vec!["A鱼B"]);
        assert_eq!(screen.cursor(), (0, 4));
        screen.feed("\u{8} \u{8}");
        assert_eq!(screen.lines(), vec!["A鱼"]);
        screen.feed("\u{8} ");
        assert_eq!(screen.lines(), vec!["A"]);
    }

    #[test]
    fn scroll_anchors_when_new_output_arrives_and_counts_unseen_lines() {
        let mut view = TerminalView::from_open(
            "term-1",
            &json!({"stream":{"streamId":"s-1","open":{
                "sequence":1,"screen":"one\r\ntwo\r\nthree\r\nfour\r\nfive","writable":true,
                "info":{"cols":20,"rows":3}
            }}}),
        )
        .expect("open");
        view.scroll_to(1);
        let changed = view
            .apply_poll(&json!({
                "frames":[{"type":"output","sequence":2,"data":"\r\nsix"}],
                "cursor":2,"closed":false
            }))
            .expect("poll");
        assert!(changed);
        assert_eq!(view.new_lines(), 1);
        assert_eq!(view.scroll, 2);
        assert_eq!(view.scroll_top(3), 1);
        let unchanged = view
            .apply_poll(&json!({"frames":[],"cursor":2,"closed":false}))
            .expect("quiet poll");
        assert!(!unchanged);
        view.scroll_to(0);
        assert_eq!(view.new_lines(), 0);
    }

    #[test]
    fn local_selection_extracts_text_across_lines_and_columns() {
        let mut view = TerminalView::from_open(
            "term-1",
            &json!({"stream":{"streamId":"s-1","open":{
                "sequence":1,"screen":"alpha\r\nbeta","writable":true,
                "info":{"cols":20,"rows":4}
            }}}),
        )
        .expect("open");
        view.start_selection(0, 1);
        view.update_selection(1, 2);
        view.finish_selection();
        assert_eq!(view.selected_text().as_deref(), Some("lpha\nbet"));
        view.clear_selection();
        assert_eq!(view.selected_text(), None);
    }

    #[test]
    fn search_finds_matches_and_navigates() {
        let mut view = TerminalView::from_open(
            "term-1",
            &json!({"stream":{"streamId":"s-1","open":{
                "sequence":1,"screen":"alpha\r\nbeta alpha\r\ngamma alpha","writable":true,
                "info":{"cols":30,"rows":3}
            }}}),
        )
        .expect("open");
        view.open_search();
        for ch in "alpha".chars() {
            view.search_push(ch);
        }
        let search = view.search().expect("search");
        assert_eq!(search.matches.len(), 3);
        assert_eq!(search.matches[0].line, 0);
        assert_eq!(
            (search.matches[1].start_col, search.matches[1].end_col),
            (5, 9)
        );
        assert_eq!(search.selected, 2);
        view.search_step(true);
        assert_eq!(view.search().map(|s| s.selected), Some(0));
        view.search_step(false);
        assert_eq!(view.search().map(|s| s.selected), Some(2));
        view.search_backspace();
        assert_eq!(view.search().map(|s| s.matches.len()), Some(3));
        view.close_search();
        assert!(view.search().is_none());
    }

    #[test]
    fn scrollback_limit_is_configurable() {
        use std::fmt::Write as _;
        let mut view = TerminalView::from_open(
            "term-1",
            &json!({"stream":{"streamId":"s-1","open":{
                "sequence":1,"screen":"first","writable":true,
                "info":{"cols":80,"rows":24}
            }}}),
        )
        .expect("open");
        view.set_scrollback_limit(120);
        let mut data = String::new();
        for index in 0..300 {
            let _ = write!(data, "\r\nline-{index}");
        }
        view.apply_poll(&json!({
            "frames":[{"type":"output","sequence":2,"data":data}],
            "cursor":2,"closed":false
        }))
        .expect("poll");
        let lines = view.lines();
        assert_eq!(
            lines.len(),
            120,
            "the configured ceiling bounds retained lines"
        );
        assert_eq!(lines.last().map(String::as_str), Some("line-299"));
    }
    #[test]
    fn ansi_screen_resize_and_closed_stream_disable_writes() {
        let mut screen = AnsiScreen::new(10, 3);
        screen.feed("\x1b[1;1Hhello");
        screen.resize(20, 5);
        screen.feed("\x1b[1;20HX");
        assert_eq!(screen.lines()[0].len(), 20);
        assert!(screen.lines()[0].ends_with('X'));
        let mut view = TerminalView::from_open(
            "term-1",
            &json!({"stream":{"streamId":"s-1","open":{
                "sequence":1,"screen":"plain","writable":true,
                "info":{"cols":12,"rows":4}
            }}}),
        )
        .expect("open");
        assert!(view.resize_command(30, 8).is_some());
        view.apply_poll(&json!({"frames":[],"cursor":2,"closed":true}))
            .expect("closed poll");
        assert!(view.closed);
        assert!(!view.writable, "a closed stream is no longer writable");
        assert!(view.resize_command(40, 10).is_none());
    }
    #[test]
    fn terminal_search_handles_multibyte_matches_without_panicking() {
        let mut view = TerminalView::from_open(
            "term-1",
            &json!({"stream":{"streamId":"s-1","open":{
                "sequence":1,"screen":"中文鱼鱼\r\nplain","writable":true,
                "info":{"cols":20,"rows":4}
            }}}),
        )
        .expect("open");
        view.open_search();
        for ch in "鱼".chars() {
            view.search_push(ch);
        }
        let search = view.search().expect("search");
        assert_eq!(search.matches.len(), 2);
        assert_eq!(search.matches[0].line, 0);
        assert_eq!(
            (search.matches[0].start_col, search.matches[0].end_col),
            (4, 5)
        );
        view.close_search();
    }

    #[test]
    fn live_viewport_keeps_blank_screen_rows_above_history() {
        let mut view = TerminalView::from_open(
            "term-1",
            &json!({"stream":{"streamId":"s-1","open":{
                "sequence":1,"screen":"one\r\ntwo\r\nthree\r\nfour\r\nfive",
                "writable":true,"info":{"cols":10,"rows":3}
            }}}),
        )
        .expect("open");
        view.apply_poll(&json!({
            "frames":[{"type":"output","sequence":2,"data":"\u{1b}[H\u{1b}[2Jx"}],
            "cursor":2,"closed":false
        }))
        .expect("poll");
        assert_eq!(view.cursor(), Some((2, 1)));
        assert_eq!(view.scroll_top(3), 2);
        assert_eq!(view.lines(), vec!["one", "two", "x"]);
    }
}
