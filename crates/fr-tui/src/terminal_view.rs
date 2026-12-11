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
    /// The vertical scroll offset.
    pub scroll: u16,
    /// Whether the latest state frame says this stream may write.
    pub writable: bool,
    /// Whether the stream closed.
    pub closed: bool,
    /// The next input command sequence (starts at 1).
    pub input_sequence: u64,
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
        Ok(Self {
            id: id.to_owned(),
            title,
            stream_id: stream_id.to_owned(),
            cursor: open
                .get("sequence")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
            text: trim_lines(screen),
            scroll: 0,
            writable: open
                .get("writable")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            closed: false,
            input_sequence: 1,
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

    /// The visible text lines (bounded by [`MAX_VIEW_LINES`]).
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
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
}
