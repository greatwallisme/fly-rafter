// Rust guideline compliant 2026-12-11
//! The `/terminal` overlay's pure state.
//!
//! It carries retained-terminal rows, the attach snapshot, polled
//! output/state frames, and the contiguous input sequence. The host
//! performs every wire call; this module only folds replies and derives
//! the next deposit document.

use serde_json::{Value, json};

/// The maximum scrollback lines kept by one TUI attach view.
pub const MAX_VIEW_LINES: usize = 4000;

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
}

impl Default for AnsiCell {
    fn default() -> Self {
        Self {
            ch: ' ',
            style: TerminalStyle::default(),
            link: 0,
        }
    }
}

/// A small VT-style screen buffer for terminal attach output: cursor
/// movement, scrolling regions, line/char insert/delete, erase-display/line,
/// wrapping and SGR colours/styles are interpreted so cursor-addressed
/// applications render as a screen instead of a raw byte log.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AnsiScreen {
    cols: usize,
    rows: usize,
    cells: Vec<Vec<AnsiCell>>,
    row: usize,
    col: usize,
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
}

impl AnsiScreen {
    fn new(cols: usize, rows: usize) -> Self {
        let cols = cols.max(1);
        let rows = rows.max(1);
        Self {
            cols,
            rows,
            cells: vec![vec![AnsiCell::default(); cols]; rows],
            row: 0,
            col: 0,
            pending: String::new(),
            style: TerminalStyle::default(),
            scroll_top: 0,
            scroll_bottom: rows - 1,
            title: None,
            current_link: None,
            links: Vec::new(),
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
        for row in &mut self.cells {
            row.resize(cols, AnsiCell::default());
        }
        self.cells.resize(rows, vec![AnsiCell::default(); cols]);
        self.cols = cols;
        self.rows = rows;
        self.row = self.row.min(rows - 1);
        self.col = self.col.min(cols - 1);
        self.scroll_top = 0;
        self.scroll_bottom = rows - 1;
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
                if ch.is_ascii_alphabetic() || matches!(ch, '~' | '@') || self.pending.len() > 96 {
                    let sequence = std::mem::take(&mut self.pending);
                    self.apply_sequence(&sequence);
                }
                continue;
            }
            match ch {
                '\x1b' => self.pending.push(ch),
                '\r' => self.col = 0,
                '\n' => self.newline(),
                '\u{8}' => self.col = self.col.saturating_sub(1),
                '\t' => {
                    let next = (self.col / 8 + 1) * 8;
                    self.col = next.min(self.cols.saturating_sub(1));
                }
                other if !other.is_control() => self.put(other),
                _ => {}
            }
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
                } else if self.links.len() < usize::from(u16::MAX) {
                    self.links.push(uri.to_owned());
                    self.current_link = Some(self.links.len() - 1);
                }
            }
            _ => {}
        }
    }

    fn put(&mut self, ch: char) {
        if self.col >= self.cols {
            self.col = 0;
            self.newline();
        }
        let link = self.current_link.map_or(0, |index| {
            u16::try_from(index)
                .ok()
                .and_then(|value| value.checked_add(1))
                .unwrap_or(0)
        });
        if let Some(cell) = self
            .cells
            .get_mut(self.row)
            .and_then(|row| row.get_mut(self.col))
        {
            cell.ch = ch;
            cell.style = self.style;
            cell.link = link;
        }
        self.col += 1;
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
            self.cells.remove(top);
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
        if let Some(cells) = self.cells.get_mut(row) {
            for cell in cells {
                *cell = AnsiCell {
                    ch: ' ',
                    style: TerminalStyle {
                        bg: self.style.bg,
                        ..TerminalStyle::default()
                    },
                    link: 0,
                };
            }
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
        if params.starts_with('?') {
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
            'J' => {
                if first == 2 {
                    for row in 0..self.rows {
                        self.erase_row(row);
                    }
                } else {
                    if let Some(row) = self.cells.get_mut(self.row) {
                        for cell in &mut row[self.col..self.cols] {
                            cell.ch = ' ';
                            cell.style = self.style;
                        }
                    }
                    for row in self.row + 1..self.rows {
                        self.erase_row(row);
                    }
                }
            }
            'K' => {
                if let Some(row) = self.cells.get_mut(self.row) {
                    match first {
                        0 => {
                            for cell in &mut row[self.col..] {
                                *cell = AnsiCell::default();
                            }
                        }
                        1 => {
                            for cell in &mut row[..=self.col.min(self.cols - 1)] {
                                *cell = AnsiCell::default();
                            }
                        }
                        2 => row.fill(AnsiCell::default()),
                        _ => {}
                    }
                }
            }
            'X' => {
                if let Some(row) = self.cells.get_mut(self.row) {
                    let end = (self.col + amount).min(self.cols);
                    for cell in &mut row[self.col..end] {
                        *cell = AnsiCell::default();
                    }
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

    fn lines(&self) -> Vec<String> {
        let mut lines: Vec<String> = self
            .cells
            .iter()
            .map(|row| {
                let mut text: String = row.iter().map(|cell| cell.ch).collect();
                while text.ends_with(' ') {
                    text.pop();
                }
                text
            })
            .collect();
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        lines
    }

    fn styled_lines(&self) -> Vec<Vec<(char, TerminalStyle)>> {
        let mut lines: Vec<Vec<(char, TerminalStyle)>> = self
            .cells
            .iter()
            .map(|row| {
                let end = row
                    .iter()
                    .rposition(|cell| cell.ch != ' ')
                    .map_or(0, |index| index + 1);
                row[..end]
                    .iter()
                    .map(|cell| {
                        let mut style = cell.style;
                        if cell.link != 0 {
                            style.underline = true;
                        }
                        (cell.ch, style)
                    })
                    .collect()
            })
            .collect();
        while lines.last().is_some_and(Vec::is_empty) {
            lines.pop();
        }
        lines
    }
}

/// One open terminal attach overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalView {
    /// The browser identity.
    pub id: String,
    /// The display title.
    pub title: String,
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
        let initial = trim_lines(screen, MAX_VIEW_LINES);
        let parsed_screen = initial.contains('\x1b').then(|| {
            let mut parsed = AnsiScreen::new(cols, rows);
            parsed.feed(&initial);
            parsed
        });
        Ok(Self {
            id: id.to_owned(),
            title,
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
    pub fn apply_poll(&mut self, reply: &Value) -> Result<(), String> {
        let frames = reply
            .get("frames")
            .and_then(Value::as_array)
            .ok_or_else(|| "terminal poll reply carries no frames".to_owned())?;
        self.cursor = reply
            .get("cursor")
            .and_then(Value::as_u64)
            .unwrap_or(self.cursor);
        self.closed = reply
            .get("closed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        for frame in frames {
            match frame.get("type").and_then(Value::as_str).unwrap_or("") {
                "output" => {
                    if let Some(data) = frame.get("data").and_then(Value::as_str) {
                        if let Some(screen) = self.screen.as_mut() {
                            screen.feed(data);
                        } else if data.contains('\x1b') {
                            let mut screen = AnsiScreen::new(
                                usize::from(self.cols.max(1)),
                                usize::from(self.rows.max(1)),
                            );
                            screen.feed(&self.text);
                            screen.feed(data);
                            self.screen = Some(screen);
                        }
                        self.text.push_str(data);
                        self.text = trim_lines(&self.text, self.max_lines);
                    }
                }
                "state" => {
                    self.writable = frame
                        .get("writable")
                        .and_then(Value::as_bool)
                        .unwrap_or(self.writable);
                    if let Some(title) = frame.pointer("/info/title").and_then(Value::as_str) {
                        title.clone_into(&mut self.title);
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
        Ok(())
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
        if self.screen.is_none() {
            self.text = trim_lines(&self.text, self.max_lines);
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
}
