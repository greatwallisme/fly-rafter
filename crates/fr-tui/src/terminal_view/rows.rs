// Rust guideline compliant 2026-12-22
//! Retained-terminal rows from the `/terminal` browser service.

use serde_json::Value;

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
