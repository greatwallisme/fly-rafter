use super::{
    Block, ChangeMarker, ContextCard, Level, Model, Notice, RetryStatus, StreamBuffer, SubagentRow,
    TaskNotification, TodoRow, ToolCard, retry_delay_ms, tool_call_id_of,
};
use fr_agent_loop::assistant_stream::AssistantStreamFrame;
use fr_wire::content::ContentBlock;
use fr_wire::content::KnownContentBlock;
use fr_wire::event::SessionEvent;
use fr_wire::event::SessionEventData;
use fr_wire::event::SurfaceOp;
use fr_wire::message::KnownMessage;
use fr_wire::message::KnownMessageSource;
use fr_wire::message::Message;
use fr_wire::message::MessageSource;
use fr_wire::stream::KnownStreamChunk;
use fr_wire::stream::StreamChunk;
use serde_json::Value;

/// In-preview search state for the read-only preview overlays.
///
/// `match_rows` and `viewport_rows` are refreshed by the renderer after
/// each frame so next/previous can reveal the selected occurrence without
/// duplicating the preview layout logic in the key router.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreviewSearch {
    /// The search query.
    pub query: String,
    /// Caret byte offset inside the query.
    pub caret: usize,
    /// The selected occurrence index.
    pub selected: usize,
    /// Whether the query is being edited (typing mode).
    pub editing: bool,
    /// Visual row indices of every rendered occurrence.
    pub match_rows: Vec<usize>,
    /// The body height of the preview card at the last draw.
    pub viewport_rows: u16,
}

/// One read-only text-file preview (`/files read`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePreview {
    /// The display path.
    pub path: String,
    /// The file's text lines (bounded).
    pub lines: Vec<String>,
    /// The vertical scroll offset.
    pub scroll: u16,
}

/// The rendered-timeline cache: one entry per non-empty block, each paired
/// with the source block it was rendered from so a structure change reuses
/// every unchanged block's lines instead of re-rendering the whole
/// transcript (bug.md R6). The global render inputs (width, color mode, the
/// reasoning gate) are stored beside the entries; a change to any of them
/// forces a full rebuild.
#[derive(Debug, Clone)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the timeline cache carries independent render-state flags (validity, live clock, follow, windowing)"
)]
pub struct TimelineCache {
    /// The width the entries were wrapped at.
    pub(crate) width: u16,
    /// The color mode the spans were styled for.
    pub(crate) mode: crate::env::ColorMode,
    /// The reasoning-display gate.
    pub(crate) show_reasoning: bool,
    /// Whether the cache holds a valid render at all (the initial state).
    pub(crate) valid: bool,
    /// The `blocks_rev` the entries were rendered from; a match (together
    /// with the block count) means the block set is unchanged, so the
    /// per-block reuse comparison can be skipped entirely (the streaming hot
    /// path).
    pub(crate) blocks_rev: u64,
    /// The block count the entries were rendered from. A direct `Vec::push`
    /// outside the model's own mutation paths leaves `blocks_rev` stale, so
    /// the count is checked too (a prior fix added this for exactly that).
    pub(crate) blocks_len: usize,
    /// Whether any cached block is a live tool card (whose blink/duration
    /// depends on the 500ms clock bucket).
    pub(crate) has_live: bool,
    /// Whether the cached entries were rendered in follow mode (huge
    /// transcript blocks render only their bounded tail window there).
    pub(crate) follow: bool,
    /// Whether any cached block was rendered through the bounded tail window.
    pub(crate) windowed_blocks: bool,
    /// The 500ms clock bucket the live entries were rendered under.
    pub(crate) live_bucket: i64,
    /// The cached block entries, in model order.
    pub(crate) blocks: Vec<TimelineCacheEntry>,
    /// The wrapped height of every cached entry. Row counts are unbounded:
    /// a long-lived session can exceed 65,535 rendered rows, and a narrow
    /// saturating counter would strand auto-follow above the newest output.
    pub(crate) total_height: usize,
}

/// One cached block: the source block it renders (for per-block reuse), the
/// live-clock bucket it was rendered under (only live tool cards care), and
/// the styled lines plus their wrapped height.
#[derive(Debug, Clone)]
pub struct TimelineCacheEntry {
    /// Index of the source block in `Model::blocks`.
    pub(crate) block_index: usize,
    /// The mutable block value this entry was rendered from (tool cards,
    /// command rows and small cards can change in place); none for the
    /// append-only transcript variants (assistant/reasoning/user), avoiding a
    /// full copy of every large transcript block in the render cache.
    pub(crate) source: Option<crate::model::Block>,
    /// The 500ms clock bucket the entry rendered under (live tool cards only).
    pub(crate) clock_bucket: i64,
    /// The block's styled lines.
    pub(crate) lines: Vec<ratatui::text::Line<'static>>,
    /// The block's wrapped height at the cached width.
    pub(crate) height: usize,
}

impl Default for TimelineCache {
    fn default() -> Self {
        Self {
            width: 0,
            mode: crate::env::ColorMode::None,
            show_reasoning: false,
            valid: false,
            blocks_rev: u64::MAX,
            blocks_len: usize::MAX,
            has_live: false,
            follow: false,
            windowed_blocks: false,
            live_bucket: 0,
            blocks: Vec::new(),
            total_height: 0,
        }
    }
}

/// The rendered live-stream tail cache: the styled lines and wrapped height
/// of the streaming markdown, keyed on every input that changes them. A frame
/// that does not advance the stream (the running-clock tick, a scroll) reuses
/// the cached lines instead of re-parsing the whole tail markdown and
/// re-measuring its `line_count` (bug.md R7).
#[derive(Debug, Clone, Default)]
pub struct StreamCache {
    /// The key the cached lines were rendered under (`None` = invalid).
    pub(crate) key: Option<StreamKey>,
    /// The cached wrapped height of the whole stream tail (reasoning prefix,
    /// separator, and text), used for the scroll extent.
    pub(crate) height: usize,
    /// The stream text byte length the cache was built from.
    pub(crate) text_len: usize,
    /// The byte offset where the current (last, still-mutable) markdown block
    /// starts. Everything before it has been sealed into `stable_len`.
    pub(crate) tail_start: usize,
    /// The number of entries in `text_lines` that belong to sealed blocks.
    pub(crate) stable_len: usize,
    /// The wrapped height of the sealed block lines at the cached width.
    pub(crate) stable_height: usize,
    /// The rendered text lines: sealed blocks followed by the live tail.
    pub(crate) text_lines: Vec<ratatui::text::Line<'static>>,
    /// The wrapped height of `text_lines`.
    pub(crate) text_height: usize,
    /// The reasoning byte length the prefix was rendered from.
    pub(crate) reasoning_len: usize,
    /// The number of newline-terminated reasoning source lines already
    /// rendered into `reasoning_lines` (excluding the header and the live
    /// trailing line).
    pub(crate) reasoning_complete: usize,
    /// The byte offset where the current unterminated reasoning line starts.
    pub(crate) reasoning_tail_start: usize,
    /// The wrapped height of the header plus the completed reasoning lines.
    pub(crate) reasoning_stable_height: usize,
    /// The rendered reasoning prefix (the `Reasoning` header plus body).
    pub(crate) reasoning_lines: Vec<ratatui::text::Line<'static>>,
    /// The wrapped height of the reasoning prefix.
    pub(crate) reasoning_height: usize,
    /// Disable block sealing for this stream. Link reference definitions are
    /// cross-block state (`[a]: url` in one block resolves `[a]` in a later
    /// one), so a stream carrying them falls back to a full render.
    pub(crate) full_render: bool,
    /// Whether this cache holds only a bounded suffix of a very long live
    /// stream (follow-mode rendering: work per frame must not grow with the
    /// whole answer's length).
    pub(crate) windowed: bool,
}

/// The stream-tail cache validity key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamKey {
    /// The stream text length (grows monotonically within one attempt).
    pub(crate) text_len: usize,
    /// The reasoning text length.
    pub(crate) reasoning_len: usize,
    /// The stream's attempt id (a new attempt starts a new tail).
    pub(crate) attempt_id: String,
    /// The content width.
    pub(crate) width: u16,
    /// The color mode.
    pub(crate) mode: crate::env::ColorMode,
    /// The reasoning-display gate.
    pub(crate) show_reasoning: bool,
    /// Whether settled blocks precede the tail (decides the leading
    /// separator).
    pub(crate) separator: bool,
}

/// One display-cell rectangle in the terminal frame (pointer hit-testing).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CellRect {
    /// Left column.
    pub x: u16,
    /// Top row.
    pub y: u16,
    /// Width in cells.
    pub width: u16,
    /// Height in cells.
    pub height: u16,
}

impl CellRect {
    /// Whether the display cell lies inside this rectangle.
    #[must_use]
    pub(crate) const fn contains(self, column: u16, row: u16) -> bool {
        column >= self.x
            && column < self.x.saturating_add(self.width)
            && row >= self.y
            && row < self.y.saturating_add(self.height)
    }
}

/// The visible text of one wire message (text and reasoning blocks joined;
/// non-text blocks render as short markers).
#[must_use]
pub fn message_text(message: &Message) -> String {
    let Message::Known(message) = message else {
        return String::new();
    };
    let mut parts = Vec::new();
    for block in message.content() {
        match block {
            ContentBlock::Known(KnownContentBlock::Text { text }) => {
                if !is_ide_context_text(text) {
                    parts.push(text.clone());
                }
            }
            ContentBlock::Known(KnownContentBlock::Reasoning { text }) => {
                parts.push(text.clone());
            }
            ContentBlock::Known(KnownContentBlock::Image { attachment, .. }) => {
                let name = attachment.name.as_deref().unwrap_or("image");
                let media = match attachment.media_type {
                    fr_wire::ImageMediaType::Png => "image/png",
                    fr_wire::ImageMediaType::Jpeg => "image/jpeg",
                    fr_wire::ImageMediaType::Webp => "image/webp",
                    fr_wire::ImageMediaType::Gif => "image/gif",
                };
                parts.push(format!(
                    "[image: {name} {}x{}] {} · {}",
                    attachment.width,
                    attachment.height,
                    media,
                    format_attachment_bytes(attachment.bytes)
                ));
            }
            ContentBlock::Known(KnownContentBlock::File { attachment }) => {
                parts.push(format!(
                    "[file: {}] {}",
                    attachment.name,
                    format_attachment_bytes(attachment.bytes)
                ));
            }
            ContentBlock::Known(KnownContentBlock::ToolCall { name, .. }) => {
                parts.push(format!("[tool call: {name}]"));
            }
            ContentBlock::Known(_) | ContentBlock::Other(_) => {}
        }
    }
    parts.join("\n")
}

/// Human-readable attachment byte size for the metadata card suffix.
pub(super) fn format_attachment_bytes(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * 1024;
    if bytes < KIB {
        format!("{bytes}B")
    } else if bytes < MIB {
        let tenths = bytes.saturating_mul(10).saturating_add(KIB / 2) / KIB;
        format!("{}.{}KB", tenths / 10, tenths % 10)
    } else {
        let tenths = bytes.saturating_mul(10).saturating_add(MIB / 2) / MIB;
        format!("{}.{}MB", tenths / 10, tenths % 10)
    }
}

/// The visible prompt text of one user message, or `None` for context
/// messages (goal/plugin/system) and empty prompts.
///
/// The `/fork` checkpoint picker lists only real operator prompts; a
/// goal/context injection is not a fork point a human recognizes.
#[must_use]
pub fn user_prompt_text(message: &Message) -> Option<String> {
    match split_user_message(message) {
        UserSplit::Prompt(text) if !text.trim().is_empty() => Some(text),
        _ => None,
    }
}

/// The visible prose of one assistant message: its text blocks only.
///
/// The tool-call blocks are the tool cards' content — folding them into
/// the prose drew a duplicate line beside the card.
#[must_use]
pub(super) fn assistant_visible_text(message: &Message) -> String {
    let Message::Known(message) = message else {
        return String::new();
    };
    let mut parts = Vec::new();
    for block in message.content() {
        if let ContentBlock::Known(KnownContentBlock::Text { text }) = block {
            parts.push(text.clone());
        }
    }
    parts.join("\n")
}

/// The visible reasoning of one assistant message: its reasoning blocks
/// joined (the dsh transcript collapses every reasoning child into one
/// dim-italic section ahead of the prose, `transcript.ts:202-206`).
#[must_use]
pub(super) fn assistant_visible_reasoning(message: &Message) -> String {
    let Message::Known(message) = message else {
        return String::new();
    };
    let mut parts = Vec::new();
    for block in message.content() {
        if let ContentBlock::Known(KnownContentBlock::Reasoning { text }) = block {
            parts.push(text.clone());
        }
    }
    parts.join("\n")
}

/// One folded `user/message` view: only a direct human prompt (wire
/// `source.kind === 'user'`) is a user prompt line; every other producer
/// source renders as an injected context card (the dsh historical TUI
/// dispatch, `packages/ui/tui@7248b5ec8f` `src/index.ts:798-830`).
pub(super) enum UserSplit {
    Prompt(String),
    Context {
        /// The dim card label (`plugin` field, else `kind`, else `context`).
        label: String,
        /// The injected body text.
        text: String,
    },
    TaskNotification(TaskNotification),
}

/// Splits one `user/message` event into its timeline view. The dispatch
/// key is the wire source kind; the human-prompt path is the exact
/// known-user envelope with the known-user source. An envelope mismatch
/// under `user/message` (a hand-edited log corner) keeps the context path,
/// and the raw fallback message reads its label and text from the
/// verbatim object.
#[must_use]
pub(super) fn split_user_message(message: &Message) -> UserSplit {
    let Message::Known(known) = message else {
        let Message::Other(raw) = message else {
            // Unreachable: the outer `let ... else` excluded the known
            // envelope; the arm keeps the match total for the compiler.
            return UserSplit::Context {
                label: "context".to_owned(),
                text: String::new(),
            };
        };
        return UserSplit::Context {
            label: foreign_source_label(raw.get("source").and_then(serde_json::Value::as_object)),
            text: raw_message_text(raw),
        };
    };
    let text = message_text(message);
    let source = match known.as_ref() {
        KnownMessage::User { source, .. } => Some(source),
        _ => None,
    };
    if let Some(source) = source
        && let MessageSource::Other(raw) = source
        && let Some(notice) = task_notification_of(raw, &text)
    {
        return UserSplit::TaskNotification(notice);
    }
    match source {
        Some(MessageSource::Known(KnownMessageSource::User { .. })) => UserSplit::Prompt(text),
        Some(source) => UserSplit::Context {
            label: source_label(source),
            text,
        },
        None => UserSplit::Context {
            label: "context".to_owned(),
            text,
        },
    }
}

/// The text of one direct human prompt message (`source.kind === 'user'`),
/// the only `user/message` shape that belongs in prompt history.
///
/// Only operator-typed text blocks are returned: attachment annotations and
/// additive `@session:` reference projections are display additions, not
/// history lines, so importing them would duplicate and misquote a prompt.
#[must_use]
pub fn direct_user_prompt(message: &Message) -> Option<String> {
    if !matches!(split_user_message(message), UserSplit::Prompt(_)) {
        return None;
    }
    let Message::Known(known) = message else {
        return None;
    };
    let mut parts = Vec::new();
    let mut saw_text = false;
    for block in known.content() {
        let ContentBlock::Known(KnownContentBlock::Text { text }) = block else {
            continue;
        };
        if is_ide_context_text(text) {
            continue;
        }
        if saw_text && is_session_reference_text(text) {
            continue;
        }
        saw_text = true;
        parts.push(text.clone());
    }
    let text = parts.join("\n");
    (!text.trim().is_empty()).then_some(text)
}

/// Whether one additive text block is the `@session:` reference projection
/// appended by the TUI's user-content builder.
pub(super) fn is_session_reference_text(text: &str) -> bool {
    text.starts_with("<session_reference id=\"")
        && text.trim_end().ends_with("</session_reference>")
}

/// Whether one additive text block is the IDE selection context projection
/// injected at submit time (hidden from the visible prompt text).
pub(super) fn is_ide_context_text(text: &str) -> bool {
    let trimmed = text.trim();
    trimmed.starts_with("<ide-context>") && trimmed.ends_with("</ide-context>")
}

/// Derives the one-line IDE digest from the injected `<ide-context>` block
/// so the timeline can show it under the user prompt (and on replay).
pub(super) fn ide_context_summary(message: &Message) -> Option<String> {
    let Message::Known(known) = message else {
        return None;
    };
    for block in known.content() {
        let ContentBlock::Known(KnownContentBlock::Text { text }) = block else {
            continue;
        };
        if is_ide_context_text(text) {
            return Some(summarize_ide_context(text));
        }
    }
    None
}

/// Formats the summary line from the context block's own facts.
fn summarize_ide_context(text: &str) -> String {
    let mut file: Option<&str> = None;
    let mut lines: Option<(u32, u32)> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if let Some(path) = line.strip_prefix("current file:") {
            file = Some(path.trim());
        } else if let Some(range) = line.strip_prefix("selected: lines ")
            && let Some((start, end)) = range.split_once('-')
            && let (Ok(start), Ok(end)) = (start.trim().parse::<u32>(), end.trim().parse::<u32>())
        {
            lines = Some((start, end));
        }
    }
    let name = file
        .map_or("selection", |path| {
            std::path::Path::new(path)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(path)
        })
        .replace(']', ")")
        .replace(['\r', '\n'], " ");
    match lines {
        Some((start, end)) => {
            let count = end.saturating_sub(start).saturating_add(1);
            format!("\u{29C9} {name} \u{7b2c} {start}-{end} \u{884c} \u{b7} {count} \u{884c}")
        }
        None => format!("\u{29C9} {name}"),
    }
}

/// Parses `[status: <word>[, <detail>]]` out of one tool-jobs notice text.
pub(super) fn parse_notice_status(text: &str) -> Option<(String, Option<String>)> {
    let (_, rest) = text.split_once("[status:")?;
    let inside = rest.split(']').next()?;
    let mut parts = inside.trim().splitn(2, ',');
    let word = parts.next()?.trim();
    if !matches!(word, "completed" | "failed" | "killed") {
        return None;
    }
    let detail = parts
        .next()
        .map(str::trim)
        .filter(|detail| !detail.is_empty())
        .map(str::to_owned);
    Some((word.to_owned(), detail))
}

/// Parses one `tool-jobs` notice message source into a task notification.
pub(super) fn task_notification_of(
    source: &serde_json::Map<String, Value>,
    text: &str,
) -> Option<TaskNotification> {
    if source.get("kind").and_then(Value::as_str) != Some("tool-jobs")
        || source.get("form").and_then(Value::as_str) != Some("notice")
    {
        return None;
    }
    let summary = source.get("summary").and_then(Value::as_str).unwrap_or("");
    let first_line = text.lines().next().unwrap_or("").trim();
    let id = first_line
        .strip_prefix("background job ")
        .and_then(|rest| rest.split_whitespace().next())
        .filter(|id| {
            !id.is_empty()
                && id
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
        })
        .map(str::to_owned);
    let (mut kind, mut label) = (String::new(), String::new());
    if let Some(prefix) = summary.split(" [status:").next() {
        let mut parts = prefix.trim().splitn(2, char::is_whitespace);
        parts.next().unwrap_or("").clone_into(&mut kind);
        parts.next().unwrap_or("").trim().clone_into(&mut label);
    }
    let parsed_summary = parse_notice_status(summary);
    let parsed_line = parse_notice_status(first_line);
    let line_detail = parsed_line.as_ref().and_then(|(_, detail)| detail.clone());
    let (status, mut detail) = parsed_summary
        .or(parsed_line)
        .unwrap_or_else(|| ("completed".to_owned(), None));
    if detail.is_none() {
        detail = line_detail;
    }
    if kind.is_empty()
        && let Some((_, rest)) = first_line.split_once('(')
        && let Some(inside) = rest.split(')').next()
        && let Some((parsed_kind, parsed_label)) = inside.split_once(':')
    {
        parsed_kind.trim().clone_into(&mut kind);
        parsed_label.trim().clone_into(&mut label);
    }
    if kind.is_empty() {
        "job".clone_into(&mut kind);
    }
    if label.is_empty() && !kind.is_empty() && !summary.is_empty() {
        summary
            .trim()
            .strip_prefix(&kind)
            .unwrap_or("")
            .split(" [status:")
            .next()
            .unwrap_or("")
            .trim()
            .clone_into(&mut label);
    }
    Some(TaskNotification {
        id,
        kind,
        label,
        status,
        detail,
        duration_ms: None,
        text: text.to_owned(),
        expanded: false,
    })
}

/// The context-card label for one message source: the raw `plugin` field,
/// else the raw `kind`, else the known variant's tag, else `context`.
#[must_use]
pub(super) fn source_label(source: &MessageSource) -> String {
    match source {
        MessageSource::Known(KnownMessageSource::User { .. }) => "user".to_owned(),
        MessageSource::Known(KnownMessageSource::Model { .. }) => "model".to_owned(),
        MessageSource::Known(KnownMessageSource::Tool { .. }) => "tool".to_owned(),
        MessageSource::Known(KnownMessageSource::SystemPrompt { .. }) => "system-prompt".to_owned(),
        MessageSource::Other(raw) => foreign_source_label(Some(raw)),
    }
}

/// The label for a raw source object: `plugin`, else `kind`, else `context`
/// (the dsh historical fallback chain).
#[must_use]
pub(super) fn foreign_source_label(
    raw: Option<&serde_json::Map<String, serde_json::Value>>,
) -> String {
    raw.and_then(|source| {
        source
            .get("plugin")
            .and_then(serde_json::Value::as_str)
            .or_else(|| source.get("kind").and_then(serde_json::Value::as_str))
    })
    .unwrap_or("context")
    .to_owned()
}

/// The visible text of one raw fallback message (its `content` array's
/// `text` blocks joined; the known-message twin of [`message_text`]).
#[must_use]
pub(super) fn raw_message_text(raw: &serde_json::Map<String, serde_json::Value>) -> String {
    let mut parts = Vec::new();
    if let Some(blocks) = raw.get("content").and_then(serde_json::Value::as_array) {
        for block in blocks {
            if block.get("type").and_then(serde_json::Value::as_str) == Some("text")
                && let Some(text) = block.get("text").and_then(serde_json::Value::as_str)
            {
                parts.push(text.to_owned());
            }
            // Other block types keep the known-message twin's silence.
        }
    }
    parts.join("\n")
}

/// Formats one task notification as its two plain text lines (plus the
/// expanded body when requested). Shared by the renderer and exit transcript.
#[must_use]
pub fn format_task_notification_lines(notice: &TaskNotification, expanded: bool) -> Vec<String> {
    let word = match notice.status.as_str() {
        "failed" => "failed",
        "killed" => "killed",
        _ => "completed",
    };
    let marker = match word {
        "failed" => "✕",
        "killed" => "■",
        _ => "✓",
    };
    let kind_label = if notice.label.trim().is_empty() {
        notice.kind.clone()
    } else {
        format!("{} \"{}\"", notice.kind, notice.label)
    };
    let duration = notice.duration_ms.map(|ms| {
        let secs = ms / 1000;
        if secs >= 60 {
            format!("{}m", secs / 60)
        } else {
            format!("{secs}s")
        }
    });
    let detail = notice.detail.as_deref().map(|detail| {
        detail
            .strip_prefix("exit code: ")
            .map_or_else(|| detail.to_owned(), |code| format!("exit {code}"))
    });
    let mut head = format!("{marker} Task {word} · {kind_label}");
    if let Some(duration) = duration {
        head.push_str(" · ");
        head.push_str(&duration);
    }
    if let Some(detail) = detail {
        head.push_str(" · ");
        head.push_str(&detail);
    }
    let mut lines = vec![head];
    let mut second = String::from("  ctrl+o expand");
    if let Some(id) = notice.id.as_deref() {
        second.push_str(" · /jobs show ");
        second.push_str(id);
    }
    lines.push(second);
    if expanded || notice.expanded {
        lines.extend(notice.text.lines().map(str::to_owned));
    }
    lines
}

/// Collapses whitespace and bounds a child activity label to `max_chars`
/// characters (display truncation remains the renderer's job).
pub(super) fn truncate_activity(text: &str, max_chars: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max_chars {
        return collapsed;
    }
    let mut out: String = collapsed
        .chars()
        .take(max_chars.saturating_sub(1))
        .collect();
    out.push('…');
    out
}

impl Model {
    /// Rebuilds every log-derived field from the full durable log, then
    /// replays it. Used when the bus fell behind and dropped durable events:
    /// the local transcript may have lost an event, so the model is rebuilt
    /// from the source of truth rather than patched.
    ///
    /// UI-local state is preserved (`input`, `caret`, `history`, `scroll`,
    /// `show_reasoning`, `title`, `ctx_window`, panel toggles, dialogs). The
    /// bus-only lifecycle state (`subagents`, `delegations`) is preserved
    /// too: it rides the `subagent/*` bus edges, which the durable log does
    /// not carry.
    ///
    /// # Errors
    ///
    /// A malformed goal record in the replayed log fails loudly (the boot
    /// replay's strict goal-fold semantics); the caller keeps the stale view
    /// and reports a notice.
    pub fn resync(&mut self, events: &[SessionEvent]) -> Result<(), String> {
        self.history_resync = true;
        self.reset_log_derived();
        for event in events {
            self.apply_event(event);
        }
        self.history_resync = false;
        crate::history::sync_workspace(self);
        Ok(())
    }
    /// Clears every field a log replay rebuilds, leaving UI-local and
    /// bus-only state intact. The transcript and the token counters are
    /// accumulators, so a replay without this reset would double-count.
    pub(super) fn reset_log_derived(&mut self) {
        self.blocks.clear();
        self.timeline_cache = TimelineCache::default();
        self.stream_cache = StreamCache::default();
        self.blocks_rev = 0;
        self.stream = None;
        self.running = false;
        self.compacting = false;
        self.compaction_reason = None;
        self.retry = None;
        self.toast = None;
        self.compact_started_ms = None;
        self.turn = 0;
        self.usage_in = 0;
        self.usage_out = 0;
        self.usage_cache_read = 0;
        self.usage_cache_write = 0;
        self.usage_cost = None;
        self.auto_compact = false;
        self.ctx_used = 0;
        self.ctx_pressure = None;
        self.ctx_projected = None;
        self.ctx_measured = None;
        self.turn_started_ms = None;
        self.turn_out = 0;
        self.last_tok_per_sec = None;
        self.failure = None;
        self.program_outcome = None;
        self.pending_block_click = None;
        self.frame_rows.clear();
        self.todos.clear();
        self.inbox_mirror.clear();
        self.plan_active = false;
        self.goal_phase = None;
        self.goal_objective = None;
        self.goal_blocked_message = None;
        self.goal_blocked_code = None;
        self.goal_rounds_started = None;
        self.goal_max_rounds = None;
        self.sandbox_mode = None;
        self.approval_policy = None;
        self.changes = None;
        self.changes_total = None;
        self.jobs.clear();
        self.job_selected = 0;
    }
    /// Folds one session event.
    #[expect(
        clippy::too_many_lines,
        reason = "the fold is one match over the session-event vocabulary"
    )]
    pub fn apply_event(&mut self, event: &SessionEvent) {
        // Replacement-surface events mutate only the model-visible surface,
        // never the human transcript (the dsh isReplacementSurfaceEvent
        // skip); the live listener and the boot replay share this single
        // gate. The compaction marker renders from the `compaction/summary`
        // metadata event, which carries no surface op.
        if matches!(event.surface_op, Some(SurfaceOp::Replace(_))) {
            return;
        }
        if let SessionEventData::Unknown(unknown) = &event.data
            && unknown.type_name == "workspace/changes"
        {
            self.changes = Some(ChangeMarker {
                seq: event.seq.get(),
                turn: unknown
                    .data
                    .get("turn")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
            });
            self.changes_total = None;
        }
        match &event.data {
            SessionEventData::TurnStart(data) => {
                self.turn = data.turn;
                self.running = true;
                self.retry = None;
                self.turn_started_ms = Some(event.time);
                self.turn_out = 0;
                self.program_outcome = None;
            }
            SessionEventData::TurnEnd(data) => {
                self.running = false;
                self.retry = None;
                let (outcome, failure) = match &data.reason {
                    fr_wire::event::TurnEndReason::Known(
                        fr_wire::event::TurnEndReasonKind::Completed
                        | fr_wire::event::TurnEndReasonKind::MaxTokens,
                    ) => (Some(crate::env::ProgramStatusState::Done), None),
                    fr_wire::event::TurnEndReason::Known(
                        fr_wire::event::TurnEndReasonKind::Error { error },
                    ) => (
                        Some(crate::env::ProgramStatusState::Error),
                        Some(error.message.clone()),
                    ),
                    _ => (None, None),
                };
                self.program_outcome = outcome;
                self.failure = failure;
                // A claim not followed by an admission by the time the
                // turn ends was terminated with it (the dsh claimed-
                // message discipline): its preview row is dead. Claims
                // are consumed within one turn, so no claimed row may
                // outlive a turn end.
                self.queue.retain(|queued| !queued.claimed);
                self.finish_stream();
                self.end_turn(event.time);
            }
            SessionEventData::UserMessage(message) => match split_user_message(message) {
                UserSplit::Prompt(text) => {
                    if !text.is_empty() {
                        // The admission consumes the one preview row its
                        // message id names (a foreign prompt carries no
                        // row and must not shrink the preview).
                        if let Message::Known(known) = message {
                            let id = known.id().as_str();
                            self.queue.retain(|queued| queued.id != id);
                        }
                        self.blocks.push(Block::User(text));
                        if let Some(summary) = ide_context_summary(message) {
                            self.blocks.push(Block::IdeSummary(summary));
                        }
                    }
                }
                UserSplit::Context { label, text } => {
                    if !text.is_empty() {
                        self.blocks.push(Block::Context(ContextCard {
                            label,
                            text,
                            expanded: false,
                        }));
                    }
                }
                UserSplit::TaskNotification(mut notice) => {
                    if let Some(id) = notice.id.as_deref()
                        && let Some(job) = self.jobs.iter().find(|job| job.id == id)
                        && let (Some(started), Some(finished)) = (job.started_at, job.finished_at)
                    {
                        notice.duration_ms = Some(
                            u64::try_from(finished.saturating_sub(started).max(0))
                                .unwrap_or(u64::MAX),
                        );
                    }
                    self.blocks.push(Block::TaskNotification(notice));
                }
            },
            SessionEventData::AssistantMessage(data) => {
                // Reasoning first: the dsh transcript orders the reasoning
                // child before the text child (transcript.ts:210-214).
                let reasoning = assistant_visible_reasoning(&data.message);
                if !reasoning.is_empty() {
                    self.blocks.push(Block::Reasoning(reasoning));
                }
                let text = assistant_visible_text(&data.message);
                if !text.is_empty() {
                    self.blocks.push(Block::Assistant(text));
                }
                if let Some(usage) = &data.usage {
                    self.apply_usage(usage);
                }
            }
            SessionEventData::ToolCall(data) => {
                // A card observed from the live log before the event lane
                // delivered the same call must not be duplicated.
                let known = self.blocks.iter().any(
                    |block| matches!(block, Block::Tool(card) if card.call_id == data.call_id.0),
                );
                if !known {
                    self.blocks.push(Block::Tool(ToolCard {
                        call_id: data.call_id.0.clone(),
                        name: data.name.clone(),
                        arguments: data.arguments.clone(),
                        created_ms: event.time,
                        started_ms: None,
                        finished_ms: None,
                        error: None,
                        result: None,
                        expanded: false,
                    }));
                }
            }
            SessionEventData::ToolResult(data) => {
                let text = message_text(&data.message);
                let error = data.error.is_some()
                    || matches!(
                        &data.message,
                        Message::Known(message)
                            if matches!(message.as_ref(), KnownMessage::Tool { is_error: Some(true), .. })
                    );
                if let Some(call_id) = tool_call_id_of(&data.message) {
                    self.settle_tool(&call_id.0, &text, error, event.time);
                }
            }
            SessionEventData::StepStart(_)
            | SessionEventData::StepEnd(_)
            | SessionEventData::AssistantAttempt(_)
            | SessionEventData::RequestHeader(_)
            | SessionEventData::SessionEndSeed(_)
            | SessionEventData::DeveloperMessage(_)
            | SessionEventData::SystemMessage(_) => {}
            SessionEventData::RequestContext(data) => {
                if let Some(window) = data.context_window
                    && window > 0
                {
                    self.ctx_window = window;
                }
            }
            SessionEventData::Unknown(unknown) => {
                self.apply_unknown(&unknown.type_name, &unknown.data, event.time);
            }
        }
        self.scroll_to_bottom_if_following();
        self.mark_blocks_dirty();
    }
    /// Marks the rendered timeline stale; the renderer rebuilds its
    /// cached block lines on the next frame. Every block mutation path
    /// calls this (an event that changes nothing only costs one rebuild).
    pub(crate) const fn mark_blocks_dirty(&mut self) {
        self.blocks_rev = self.blocks_rev.wrapping_add(1);
    }
    /// Folds the plugin-recorded event types the timeline cares about.
    #[expect(
        clippy::too_many_lines,
        reason = "the unknown-event fold is one match over the session event vocabulary"
    )]
    pub(super) fn apply_unknown(
        &mut self,
        type_name: &str,
        data: &serde_json::Map<String, Value>,
        event_time_ms: i64,
    ) {
        match type_name {
            "command/run" => {
                let name = data
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let command_id = data
                    .get("commandId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                self.blocks.push(Block::Command {
                    command_id,
                    name,
                    done: None,
                });
            }
            "command/done" => {
                let command_id = data.get("commandId").and_then(Value::as_str).unwrap_or("");
                let kind = data
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("success");
                let text = data.get("text").and_then(Value::as_str).unwrap_or("");
                let level = if kind == "error" {
                    Level::Error
                } else {
                    Level::Info
                };
                // The outcome renders once, inside the command row it belongs
                // to (the dsh command node carrying its `outcome`). A lone
                // `command/done` with no matching `command/run` in the window
                // (a resumed session whose run scrolled out) surfaces as a
                // notice so the result is never lost.
                let mut matched = false;
                for block in self.blocks.iter_mut().rev() {
                    if let Block::Command {
                        command_id: id,
                        done,
                        ..
                    } = block
                        && id == command_id
                    {
                        *done = Some(Notice {
                            text: text.to_owned(),
                            level,
                        });
                        matched = true;
                        break;
                    }
                }
                if !matched && !text.is_empty() {
                    self.blocks.push(Block::Notice(Notice {
                        text: text.to_owned(),
                        level,
                    }));
                }
            }
            "compaction/start" => {
                self.compacting = true;
                self.compaction_reason = data
                    .get("reason")
                    .or_else(|| data.get("trigger"))
                    .or_else(|| data.get("source"))
                    .and_then(Value::as_str)
                    .filter(|reason| !reason.is_empty())
                    .map(str::to_owned);
                self.compact_started_ms = Some(event_time_ms);
            }
            "compaction/end" => {
                self.compacting = false;
                self.compaction_reason = None;
                self.compact_started_ms = None;
            }
            "plan/mode" => {
                self.plan_active = data.get("active").and_then(Value::as_bool).unwrap_or(false);
            }
            "session/title" => {
                // The title service appends this event after the first
                // prompt (and on rename); last write wins, matching the
                // boot fold in `fold_session_title`.
                if let Some(title) = data
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|title| !title.is_empty())
                {
                    self.title = Some(title.to_owned());
                }
            }
            "goal/change" => self.apply_goal_change(data),
            "goal/activation-changed" => self.apply_goal_activation(data),
            "working-directory/change" => {
                if let Some(cwd) = data
                    .get("cwd")
                    .and_then(Value::as_str)
                    .filter(|cwd| !cwd.trim().is_empty())
                {
                    cwd.clone_into(&mut self.cwd);
                    if !self.history_resync {
                        crate::history::sync_workspace(self);
                    }
                }
            }
            "job/registered" => self.apply_job_registered(data),
            "job/settled" => self.apply_job_settled(data),
            "tool-workflow/run-start" => {
                self.apply_workflow_record_start(data, event_time_ms);
            }
            "tool-workflow/run-end" => {
                self.apply_workflow_record_end(data, event_time_ms);
            }
            "tool-workflow/agent-start" => {
                self.apply_workflow_record_agent_start(data, event_time_ms);
            }
            "tool-workflow/agent-end" => {
                self.apply_workflow_record_agent_end(data, event_time_ms);
            }
            "todo/write" => self.apply_todos(data),
            "subagent/catalog" => self.apply_catalog_row(data),
            "agent/inbox/spliced" => self.apply_inbox_splice(data),
            "permission/preset" => {
                if let Some(preset) = data.get("preset").and_then(Value::as_str) {
                    preset.clone_into(&mut self.preset);
                }
            }
            "sandbox/mode" => {
                if let Some(mode) = data
                    .get("mode")
                    .and_then(Value::as_str)
                    .filter(|mode| !mode.trim().is_empty())
                {
                    self.sandbox_mode = Some(mode.to_owned());
                }
            }
            "approval/policy" => {
                if let Some(policy) = data
                    .get("policy")
                    .and_then(Value::as_str)
                    .filter(|policy| !policy.trim().is_empty())
                {
                    self.approval_policy = Some(policy.to_owned());
                }
            }
            "model/selection" => {
                // The durable pick (the web `selectModel` append): last
                // wins, so a resumed session's footer names the route the
                // operator last selected rather than the boot default.
                if let Some(provider) = data.get("provider").and_then(Value::as_str) {
                    self.provider = Some(provider.to_owned());
                }
                if let Some(model) = data.get("model").and_then(Value::as_str) {
                    self.model = Some(model.to_owned());
                }
                if let Some(effort) = data.get("reasoningEffort").and_then(Value::as_str) {
                    self.reasoning_effort = Some(effort.to_owned());
                }
            }
            "agent-preset/selected" => {
                // The durable preset selection (the fr-agent-preset
                // write chain / the web create arm's appended record).
                // Last-wins; a session composed plain native carries no
                // such record, so the footer stays silent for it.
                if let Some(preset) = data.get("agentPreset").and_then(Value::as_str) {
                    self.agent_preset = Some(preset.to_owned());
                }
            }
            "compaction/summary" => {
                // A manual `/compact` carries `sourceCommandId`: its summary
                // folds into the command row (whose `command/done` text is the
                // same "Compacted N…" line), so pushing a standalone marker
                // here would render it twice. Only an automatic compaction (no
                // source command) gets the standalone marker — the dsh split
                // between the command node and the compaction node.
                if data
                    .get("sourceCommandId")
                    .and_then(Value::as_str)
                    .is_some_and(|id| !id.is_empty())
                {
                    return;
                }
                let count = data
                    .get("shadowedSeqs")
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len);
                let tokens = data
                    .get("shadowedTokenCount")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                self.blocks.push(Block::Compaction(format!(
                    "Compacted {count} history items (~{tokens} tokens)."
                )));
            }
            "llm/retry" => {
                let attempt = data
                    .get("retry")
                    .or_else(|| data.get("attempt"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let max = data.get("maxRetries").and_then(Value::as_u64);
                let delay_ms =
                    retry_delay_ms(data.get("delayMs").and_then(Value::as_f64).unwrap_or(0.0));
                self.retry = Some(RetryStatus {
                    attempt,
                    max,
                    retry_at_ms: event_time_ms.saturating_add(delay_ms),
                });
            }
            "llm/retry-started" => {
                self.retry = None;
            }
            _ => {}
        }
    }
    /// Replaces the task-list snapshot from one task-list write payload.
    ///
    /// The first non-empty snapshot auto-expands the task panel unless the
    /// operator explicitly collapsed it this process; a fully completed list
    /// auto-collapses to the strip; an empty list never grows an empty panel.
    pub(super) fn apply_todos(&mut self, data: &serde_json::Map<String, Value>) {
        let Some(items) = data.get("todos").and_then(Value::as_array) else {
            return;
        };
        self.todos = items
            .iter()
            .filter_map(|item| {
                Some(TodoRow {
                    content: item.get("content")?.as_str()?.to_owned(),
                    status: item
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("pending")
                        .to_owned(),
                })
            })
            .collect();
        let all_completed =
            !self.todos.is_empty() && self.todos.iter().all(|row| row.status == "completed");
        if all_completed {
            // The card has nothing active left to show: collapse to the
            // one-line "all tasks done" strip. A later non-completed write
            // can auto-expand again unless the operator explicitly collapsed.
            self.task_panel = false;
        } else if !self.todos.is_empty() && !self.todo_collapsed_by_user {
            self.task_panel = true;
        }
    }
    /// Applies one durable goal snapshot/clear change.
    pub(super) fn apply_goal_change(&mut self, data: &serde_json::Map<String, Value>) {
        match data.get("operation").and_then(Value::as_str) {
            Some("clear") => {
                self.goal_phase = None;
                self.goal_objective = None;
                self.goal_blocked_message = None;
                self.goal_blocked_code = None;
                self.goal_rounds_started = None;
                self.goal_max_rounds = None;
            }
            Some("create" | "edit" | "pause" | "resume" | "complete" | "block") => {
                let Some(goal) = data.get("goal").and_then(Value::as_object) else {
                    return;
                };
                let Some(phase) = goal
                    .get("phase")
                    .and_then(Value::as_str)
                    .filter(|phase| matches!(*phase, "active" | "paused" | "blocked" | "complete"))
                else {
                    return;
                };
                self.goal_phase = Some(phase.to_owned());
                self.goal_objective = goal
                    .get("objective")
                    .and_then(Value::as_str)
                    .filter(|objective| !objective.trim().is_empty())
                    .map(str::to_owned);
                self.goal_max_rounds = goal.get("maxGoalRounds").and_then(Value::as_u64);
                self.goal_rounds_started = data.get("roundsStarted").and_then(Value::as_u64);
                if phase == "blocked" {
                    let reason = goal.get("blockedReason").and_then(Value::as_object);
                    self.goal_blocked_message = reason
                        .and_then(|reason| reason.get("message"))
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    self.goal_blocked_code = reason
                        .and_then(|reason| reason.get("code"))
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                } else {
                    self.goal_blocked_message = None;
                    self.goal_blocked_code = None;
                }
            }
            _ => {}
        }
    }
    /// Folds one process-local `goal/activation-changed` bus payload.
    pub fn apply_goal_activation_bus(&mut self, payload: &Value) {
        if let Some(data) = payload.as_object() {
            self.apply_goal_activation(data);
        }
    }
    /// Folds the process-local goal activation edge (`armed`/`disarmed`).
    pub(super) fn apply_goal_activation(&mut self, data: &serde_json::Map<String, Value>) {
        let activation = data
            .get("goal")
            .and_then(Value::as_object)
            .and_then(|goal| goal.get("activation"))
            .and_then(Value::as_str);
        if let Some(activation) = activation {
            self.goal_disarmed = activation == "disarmed";
        }
    }
    /// Upserts one `subagent/catalog` row into the panel snapshot.
    pub(super) fn apply_catalog_row(&mut self, data: &serde_json::Map<String, Value>) {
        let Some(id) = data.get("childId").and_then(Value::as_str) else {
            return;
        };
        let row = SubagentRow {
            id: id.to_owned(),
            label: data.get("label").and_then(Value::as_str).map(str::to_owned),
            mode: data
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned(),
            created_at: data
                .get("childCreatedAt")
                .and_then(Value::as_u64)
                .unwrap_or(0),
        };
        // A start edge can beat this session event (separate bus lanes):
        // fill the blank row once the catalog label and creation time
        // land, so the card never depends on arrival order.
        let label = row.label.clone().unwrap_or_default();
        let task = self.delegation_task(&label);
        let created_at = row.created_at;
        match self.subagents.iter_mut().find(|entry| entry.id == id) {
            Some(entry) => {
                entry.label = row.label;
                entry.mode = row.mode;
                if row.created_at > 0 {
                    entry.created_at = row.created_at;
                }
            }
            None => self.subagents.push(row),
        }
        let root = self.session_id.clone();
        let lineage = self.subagent_lineage.entry(id.to_owned()).or_default();
        lineage.parent.get_or_insert(root);
        if lineage.depth == 0 {
            lineage.depth = 1;
        }
        if lineage.status.is_empty() {
            "inactive".clone_into(&mut lineage.status);
        }
        self.reorder_subagents();
        self.subagent_selected = self
            .subagent_selected
            .min(self.subagents.len().saturating_sub(1));
        if let Some(delegation) = self.delegations.iter_mut().find(|entry| entry.id == id) {
            if delegation.label.is_empty() {
                delegation.label = label;
                delegation.task = task.unwrap_or_default();
            }
            if delegation.started_ms == 0 && created_at > 0 {
                delegation.started_ms = i64::try_from(created_at).unwrap_or(0);
            }
        }
    }
    /// Marks one tool card settled (the first matching card in call order).
    pub(super) fn settle_tool(&mut self, call_id: &str, text: &str, error: bool, at_ms: i64) {
        for block in self.blocks.iter_mut().rev() {
            if let Block::Tool(card) = block
                && card.call_id == call_id
            {
                card.started_ms.get_or_insert(card.created_ms);
                card.finished_ms = Some(at_ms);
                card.error = Some(error);
                card.result = Some(text.to_owned());
                return;
            }
        }
        self.blocks.push(Block::Notice(Notice {
            text: format!("Tool result for unknown call {call_id} ignored"),
            level: Level::Warn,
        }));
    }
    /// Folds one assistant-stream batch.
    pub fn apply_frames(&mut self, frames: &[AssistantStreamFrame]) {
        for frame in frames {
            match frame {
                AssistantStreamFrame::Start { attempt_id, .. } => {
                    self.stream = Some(StreamBuffer {
                        attempt_id: attempt_id.0.clone(),
                        ..StreamBuffer::default()
                    });
                }
                AssistantStreamFrame::Chunk { chunk, .. } => {
                    let Some(stream) = self.stream.as_mut() else {
                        continue;
                    };
                    match chunk.as_ref() {
                        StreamChunk::Known(KnownStreamChunk::TextDelta { text, .. }) => {
                            stream.text.push_str(text);
                        }
                        StreamChunk::Known(KnownStreamChunk::ReasoningDelta { text, .. }) => {
                            stream.reasoning.push_str(text);
                        }
                        _ => {}
                    }
                }
                AssistantStreamFrame::End { .. } => {
                    // The committed durable message supplies the final text;
                    // an abandoned attempt has none. Either way the live
                    // buffer ends here (the assistant/message event follows).
                    self.stream = None;
                }
            }
        }
        self.scroll_to_bottom_if_following();
    }
    /// Scrolls the open plan preview by `delta` rows (saturating).
    pub fn scroll_plan_preview(&mut self, delta: i32) {
        let Some(preview) = self.plan_preview.as_mut() else {
            return;
        };
        let next = i32::from(preview.scroll).saturating_add(delta).max(0);
        preview.scroll = u16::try_from(next).unwrap_or(u16::MAX);
    }
}
