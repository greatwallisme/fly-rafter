// Rust guideline compliant 2026-12-23
//! The generic `tui-view` surface seam (owner crate `fr-tui`).
//!
//! A plugin registers a full-screen view with frame/key/mouse endpoints and
//! opens it for one session; the TUI host renders the returned semantic line
//! protocol and forwards input. Nothing in this face knows any domain.

use serde::{Deserialize, Serialize};

/// The provided service name consumers inject.
pub const SERVICE_NAME: &str = "tui-view";
/// Shell metadata echo (`{}`).
pub const METHOD_DESCRIBE: u32 = 20;
/// Register one view surface (`Registration` -> `{token}`).
pub const METHOD_REGISTER: u32 = 21;
/// Remove one registration (`{token}` -> `{removed}`).
pub const METHOD_UNREGISTER: u32 = 22;
/// Open one registered surface for a session (`OpenRequest` -> `{opened}`).
pub const METHOD_OPEN: u32 = 23;
/// Close the active surface (`CloseRequest` -> `{closed}`).
pub const METHOD_CLOSE: u32 = 24;

/// The hard ceiling on frame rows accepted from a surface.
pub const MAX_FRAME_LINES: usize = 2048;
/// The hard ceiling on spans accepted in one frame row.
pub const MAX_LINE_SPANS: usize = 256;

/// One endpoint reference (`service` + `method`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Endpoint {
    /// The endpoint service name.
    pub service: String,
    /// The endpoint method selector.
    pub method: u32,
}

/// One registered generic view surface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Registration {
    /// The stable surface id the owner registers and opens.
    pub id: String,
    /// Optional human-readable title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Frame builder endpoint.
    pub frame: Endpoint,
    /// Key handler endpoint.
    pub key: Endpoint,
    /// Mouse handler endpoint.
    pub mouse: Endpoint,
    /// Optional close-notification endpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close: Option<Endpoint>,
}

/// Request to open one registered surface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRequest {
    /// The registered surface id.
    pub surface: String,
    /// The session the surface belongs to.
    pub session_id: String,
}

/// Request to close the active surface.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloseRequest {
    /// Optional surface-id guard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    /// Optional session-id guard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

/// Request for one frame from a surface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameRequest {
    /// The session the surface belongs to.
    pub session_id: String,
    /// Viewport width in terminal columns.
    pub width: u16,
    /// Viewport height in terminal rows.
    pub height: u16,
    /// Host wall clock in epoch milliseconds.
    pub now_ms: i64,
    /// The last revision the host holds, when any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
}

/// One generic frame reply.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameReply {
    /// True when the host's cached revision is still current.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unchanged: bool,
    /// The surface's content revision.
    #[serde(default)]
    pub revision: u64,
    /// Styled rows, top to bottom (omitted when unchanged).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<FrameLine>,
}

/// One styled frame row.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameLine {
    /// Spans left to right.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spans: Vec<FrameSpan>,
}

/// One styled text span using semantic palette tokens.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameSpan {
    /// The text content.
    pub text: String,
    /// Optional foreground semantic token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fg: Option<Tone>,
    /// Optional background semantic token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg: Option<Tone>,
    /// Bold modifier.
    #[serde(default, skip_serializing_if = "is_false")]
    pub bold: bool,
    /// Underline modifier.
    #[serde(default, skip_serializing_if = "is_false")]
    pub underline: bool,
    /// Dim modifier.
    #[serde(default, skip_serializing_if = "is_false")]
    pub dim: bool,
}

/// Semantic palette token understood by the TUI host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Tone {
    /// The default terminal foreground/background.
    Default,
    /// Accent headers and selected rows.
    Accent,
    /// Warnings.
    Warn,
    /// Errors.
    Error,
    /// Success marks.
    Ok,
    /// Added/diff-positive marks.
    Add,
    /// Removed/diff-negative marks.
    Remove,
    /// Secondary metadata.
    Dim,
    /// Status footer text.
    Footer,
    /// Selected/user background.
    UserBg,
}

/// One generic key crossing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Key {
    /// The key code (`char`, `esc`, `enter`, `tab`, `backtab`, `up`, `down`,
    /// `left`, `right`, `page-up`, `page-down`, `home`, `end`, `backspace`,
    /// `delete`).
    pub code: String,
    /// The character for `code == "char"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ch: Option<String>,
    /// Control modifier.
    #[serde(default, skip_serializing_if = "is_false")]
    pub ctrl: bool,
    /// Alt modifier.
    #[serde(default, skip_serializing_if = "is_false")]
    pub alt: bool,
    /// Shift modifier.
    #[serde(default, skip_serializing_if = "is_false")]
    pub shift: bool,
}

/// One generic mouse crossing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mouse {
    /// The event kind (`click`, `scroll-up`, `scroll-down`, `drag`, `move`).
    pub kind: String,
    /// Zero-based terminal column.
    pub column: u16,
    /// Zero-based terminal row.
    pub row: u16,
    /// Optional button (`left`, `right`, `middle`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button: Option<String>,
}

/// One key or mouse reply.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewReply {
    /// Whether the surface consumed the event.
    #[serde(default, skip_serializing_if = "is_false")]
    pub consumed: bool,
    /// Whether the host should close the active surface.
    #[serde(default, skip_serializing_if = "is_false")]
    pub close: bool,
    /// Whether the surface state changed and the host should pull a frame.
    #[serde(default, skip_serializing_if = "is_false")]
    pub redraw: bool,
    /// Optional notice the host should surface.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<ViewNotice>,
}

/// One optional notice returned by a surface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewNotice {
    /// The notice text.
    pub text: String,
    /// The notice level (`info`, `warn`, `error`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip_serializing_if requires a &bool predicate"
)]
const fn is_false(value: &bool) -> bool {
    !*value
}
