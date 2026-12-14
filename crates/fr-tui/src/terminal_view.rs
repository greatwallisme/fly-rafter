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

/// A small VT-style screen buffer for terminal attach output: cursor
/// movement, carriage return/newline, erase-display/line and wrapping are
/// interpreted so cursor-addressed applications render as a screen instead of
/// a growing raw byte log. ANSI colours are intentionally ignored (the TUI
/// paints with its own palette).
#[derive(Debug, Clone, PartialEq, Eq)]
struct AnsiScreen {
    cols: usize,
    rows: usize,
    cells: Vec<Vec<char>>,
    row: usize,
    col: usize,
    pending: String,
}

impl AnsiScreen {
    fn new(cols: usize, rows: usize) -> Self {
        let cols = cols.max(1);
        let rows = rows.max(1);
        Self {
            cols,
            rows,
            cells: vec![vec![' '; cols]; rows],
            row: 0,
            col: 0,
            pending: String::new(),
        }
    }

    fn feed(&mut self, text: &str) {
        for ch in text.chars() {
            if !self.pending.is_empty() {
                self.pending.push(ch);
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

    fn put(&mut self, ch: char) {
        if self.col >= self.cols {
            self.col = 0;
            self.newline();
        }
        if let Some(cell) = self
            .cells
            .get_mut(self.row)
            .and_then(|row| row.get_mut(self.col))
        {
            *cell = ch;
        }
        self.col += 1;
    }

    fn newline(&mut self) {
        self.col = 0;
        if self.row + 1 < self.rows {
            self.row += 1;
        } else {
            self.cells.remove(0);
            self.cells.push(vec![' '; self.cols]);
        }
    }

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
            'J' => {
                if first == 2 {
                    for row in &mut self.cells {
                        row.fill(' ');
                    }
                } else {
                    if let Some(row) = self.cells.get_mut(self.row) {
                        row[self.col..self.cols].fill(' ');
                    }
                    for row in &mut self.cells[self.row + 1..] {
                        row.fill(' ');
                    }
                }
            }
            'K' => {
                if let Some(row) = self.cells.get_mut(self.row) {
                    match first {
                        0 => row[self.col..].fill(' '),
                        1 => row[..=self.col.min(self.cols - 1)].fill(' '),
                        2 => row.fill(' '),
                        _ => {}
                    }
                }
            }
            'X' => {
                if let Some(row) = self.cells.get_mut(self.row) {
                    let end = (self.col + amount).min(self.cols);
                    row[self.col..end].fill(' ');
                }
            }
            _ => {}
        }
    }

    fn lines(&self) -> Vec<String> {
        let mut lines: Vec<String> = self
            .cells
            .iter()
            .map(|row| {
                let mut text: String = row.iter().collect();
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
        let initial = trim_lines(screen);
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
                            let mut screen = AnsiScreen::new(80, 24);
                            screen.feed(&self.text);
                            screen.feed(data);
                            self.screen = Some(screen);
                        }
                        self.text.push_str(data);
                        self.text = trim_lines(&self.text);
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
        let sequence = self.input_sequence;
        self.input_sequence = self.input_sequence.saturating_add(1);
        Some(json!({
            "type": "resize",
            "sequence": sequence,
            "cols": cols,
            "rows": rows
        }))
    }

    /// The visible text lines (bounded by [`MAX_VIEW_LINES`]).
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        if let Some(screen) = &self.screen {
            return screen.lines();
        }
        self.text.lines().map(str::to_owned).collect()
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
fn trim_lines(text: &str) -> String {
    let mut lines: Vec<&str> = text.lines().collect();
    if lines.len() > MAX_VIEW_LINES {
        lines.drain(..lines.len() - MAX_VIEW_LINES);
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
}
