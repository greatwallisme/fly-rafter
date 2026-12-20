// Rust guideline compliant 2026-11-09
//! The TUI projection model: `apply` folds session events, stream frames,
//! and agent status into the state the renderer reads (the dsh
//! "event -> model -> render" data flow, rewritten for Fly Rafter).
//!
//! The fold is total by construction: malformed or out-of-order payloads
//! degrade into a notice instead of panicking.

use std::collections::{BTreeMap, HashMap, HashSet};

use fr_agent_loop::assistant_stream::AssistantStreamFrame;
use fr_wire::content::{ContentBlock, KnownContentBlock};
use fr_wire::event::{SessionEvent, SessionEventData, SurfaceOp};
use fr_wire::ids::ToolCallId;
use fr_wire::message::{KnownMessage, KnownMessageSource, Message, MessageSource};
use fr_wire::stream::{KnownStreamChunk, StreamChunk};
use serde_json::Value;

use crate::complete::{
    CompletionItem, CompletionState, at_mention_at, mention_escape, slash_query,
};
use crate::picker::Picker;

/// The completion debounce from PRD 18.2 (milliseconds).
pub const COMPLETION_DEBOUNCE_MS: i64 = 120;

/// The two completion trigger families.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionKind {
    /// A `/` command-name query.
    Command,
    /// An `@` file-mention query.
    File,
    /// An ordinary file-path token (`./`, `../`, `~/`, relative or absolute path).
    Path,
}

/// One pending completion query and the byte range a candidate replaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionQuery {
    /// Which candidate universe applies.
    pub kind: CompletionKind,
    /// The text after the trigger (`/` or `@` removed).
    pub query: String,
    /// Replace range start (the trigger byte).
    pub start: usize,
    /// Replace range end (the token end).
    pub end: usize,
}

/// A notice severity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Level {
    /// Informational.
    #[default]
    Info,
    /// Warning.
    Warn,
    /// Error.
    Error,
}

/// One timeline notice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// The rendered text.
    pub text: String,
    /// The severity.
    pub level: Level,
}

/// The tool-card lifecycle state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ToolStatus {
    /// Admitted, not started.
    #[default]
    Queued,
    /// Running (the started event arrived).
    Running,
    /// Finished successfully (elapsed milliseconds).
    Ok(u64),
    /// Finished with an error (elapsed milliseconds).
    Err(u64),
}

/// One tool card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCard {
    /// The provider-issued call id.
    pub call_id: String,
    /// The tool name.
    pub name: String,
    /// The raw argument JSON string.
    pub arguments: String,
    /// The call event time (epoch ms).
    pub created_ms: i64,
    /// The first tick that observed the call dispatched (the running clock).
    pub started_ms: Option<i64>,
    /// The result event time (epoch ms).
    pub finished_ms: Option<i64>,
    /// The settled error flag, when the result arrived.
    pub error: Option<bool>,
    /// The settled result text, when it arrived.
    pub result: Option<String>,
    /// Whether the card is expanded (Ctrl+O / click).
    pub expanded: bool,
}

/// One injected context card (the dsh historical TUI
/// `ContextCardComponent`).
///
/// Plugin sources render as a dim collapsible card, never as a human
/// bubble; the label is the source `plugin` field, else `kind`, else
/// `context`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextCard {
    /// The dim header label (`Context · <label>`).
    pub label: String,
    /// The injected body text shown when expanded.
    pub text: String,
    /// Whether the body text is visible (Ctrl+O toggles).
    pub expanded: bool,
}

/// One full-screen read-only plan preview (the logged `exit_plan_mode`
/// document or the plan-review question's detail).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanPreview {
    /// The heading shown in the overlay title.
    pub title: String,
    /// The complete Markdown document.
    pub markdown: String,
    /// The vertical scroll offset (rows; the renderer clamps it).
    pub scroll: u16,
}

/// One read-only management overlay (`/plugins`, `/mcp`, `/config`,
/// `/changes`; the P2 surfaces share one renderer).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InfoPanel {
    /// The overlay heading.
    pub title: String,
    /// Pre-rendered display lines (the host owns every word).
    pub lines: Vec<String>,
    /// The vertical scroll offset (rows; the renderer clamps it).
    pub scroll: u16,
}

/// One masked credential prompt (`/key <ref>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretPrompt {
    /// The credential reference the value is stored under.
    pub reference: String,
    /// The masked input buffer (never rendered in clear, never in history).
    pub value: String,
}

/// The latest durable `workspace/changes` marker (`/changes`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChangeMarker {
    /// The durable event sequence the summary reads by.
    pub seq: u64,
    /// The turn the changes belong to.
    pub turn: u64,
}

/// One terminal job-completion notice rendered as a task notification card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskNotification {
    /// The background job id when it can be recovered from the notice.
    pub id: Option<String>,
    /// The producer kind (`bash`, `workflow`, `subagent`, ...).
    pub kind: String,
    /// The producer label, when present.
    pub label: String,
    /// The settled status word (`completed` / `failed` / `killed`).
    pub status: String,
    /// The terminal detail (`exit 0`, `cancelled by user`, ...).
    pub detail: Option<String>,
    /// The elapsed duration in milliseconds when it can be derived.
    pub duration_ms: Option<u64>,
    /// The complete original notice text (shown when expanded).
    pub text: String,
    /// Whether the complete notice text is visible.
    pub expanded: bool,
}

/// One timeline block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// A user prompt.
    User(String),
    /// An injected context card.
    Context(ContextCard),
    /// A terminal job-completion notification card.
    TaskNotification(TaskNotification),
    /// A settled assistant message.
    Assistant(String),
    /// A reasoning block.
    Reasoning(String),
    /// A notice.
    Notice(Notice),
    /// A tool card.
    Tool(ToolCard),
    /// One command's flow row.
    Command {
        /// The lifecycle id.
        command_id: String,
        /// The command name.
        name: String,
        /// The settled result, when it arrived (the row's own kind, text).
        done: Option<Notice>,
    },
    /// A compaction marker.
    Compaction(String),
    /// A switch notice (dsh `Steer:`).
    Steer(String),
}

/// The delivery mode of one queued prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QueueMode {
    /// Steering: delivered at the next step boundary of the running turn.
    #[default]
    Steer,
    /// Follow-up: delivered after the current turn's outstanding work ends.
    FollowUp,
}

impl QueueMode {
    /// The pending-area label (pi `Steering:` / `Follow-up:`).
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Steer => "Steering",
            Self::FollowUp => "Follow-up",
        }
    }
}

/// The active provider retry wait (pi `RetryStatusIndicator`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryStatus {
    /// 1-based attempt number.
    pub attempt: u64,
    /// Maximum retries for bounded policies (`None` for unbounded).
    pub max: Option<u64>,
    /// Epoch ms when the retry wait expires.
    pub retry_at_ms: i64,
}

/// Milliseconds a transient toast stays visible.
pub const TOAST_DURATION_MS: i64 = 2_500;

/// Converts a retry `delayMs` float into a bounded non-negative millisecond
/// count (at most one day).
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "delayMs is validated as finite and non-negative and clamped to a 24h ceiling"
)]
fn retry_delay_ms(delay_ms: f64) -> i64 {
    if !delay_ms.is_finite() || delay_ms <= 0.0 {
        return 0;
    }
    let millis = delay_ms.min(86_400_000.0).round() as u64;
    i64::try_from(millis).unwrap_or(86_400_000)
}

/// Rounds a JS-safe epoch-millisecond f64 into i64.
#[expect(
    clippy::cast_possible_truncation,
    reason = "durable job timestamps are JS safe integers; the rounded value fits i64"
)]
const fn event_epoch_ms(value: f64) -> i64 {
    value.round() as i64
}

/// One queued prompt (the preview line plus its full restore content).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedPrompt {
    /// The submitted message id (the join key against the durable inbox
    /// splices and the admission `user/message` events).
    pub id: String,
    /// The first line shown by the compact preview.
    pub text: String,
    /// The complete submitted text (multi-line, with its original `@path`
    /// attachment mentions); restoration uses this, never the preview.
    pub full_text: String,
    /// The delivery mode (steer vs follow-up).
    pub mode: QueueMode,
    /// Whether a splice claimed the message (the running turn consumed
    /// it; a claim with no admission by the turn's end is dead).
    pub claimed: bool,
}

/// The live stream buffer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamBuffer {
    /// The attempt id.
    pub attempt_id: String,
    /// Accumulated visible text.
    pub text: String,
    /// Accumulated reasoning text.
    pub reasoning: String,
}

/// One pending approval dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalDialog {
    /// The tool about to run.
    pub tool: String,
    /// The permission kind (`command`/`network`/`filesystem`).
    pub kind: String,
    /// The evaluated command/operation text.
    pub command: String,
    /// The highlighted option (0 yes, 1 session, 2 no).
    pub selected: usize,
    /// The queue depth including this ask.
    pub queued: usize,
    /// The asking session.
    pub agent: String,
}

/// One question option.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionOptionView {
    /// The option label.
    pub label: String,
    /// The optional description.
    pub description: Option<String>,
}

/// One question in the modal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionView {
    /// The stable id.
    pub id: String,
    /// The optional short header.
    pub header: Option<String>,
    /// The question text.
    pub question: String,
    /// The optional detail text.
    pub detail: Option<String>,
    /// The options.
    pub options: Vec<QuestionOptionView>,
    /// Whether multiple options may be selected.
    pub multi_select: bool,
    /// The plan-review approve label, when the intent names one.
    pub approve: Option<String>,
    /// Whether the ask carries the `plan-review` intent (a non-approve
    /// answer cancels the review).
    pub plan_review: bool,
}

/// One free-text editor state (the question dialog's `Other` field).
///
/// The caret is a byte offset into the text; the undo/redo stacks hold
/// `(text, caret)` snapshots so an accidental edit can be reverted without
/// leaving the field. `None` in `caret` means "end of text".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuestionOtherEdit {
    /// Caret byte offset (`None` = end of text).
    pub caret: Option<usize>,
    /// Undo snapshots (oldest first).
    pub(crate) undo: Vec<(String, usize)>,
    /// Redo snapshots (oldest first).
    pub(crate) redo: Vec<(String, usize)>,
}

impl QuestionOtherEdit {
    /// The effective caret clamped to `text`.
    #[must_use]
    pub fn caret_in(&self, text: &str) -> usize {
        let mut caret = self.caret.unwrap_or(text.len()).min(text.len());
        while caret > 0 && !text.is_char_boundary(caret) {
            caret -= 1;
        }
        caret
    }

    /// Places the caret at `caret` (clamped to a character boundary).
    pub fn set_caret(&mut self, text: &str, mut caret: usize) {
        caret = caret.min(text.len());
        while caret > 0 && !text.is_char_boundary(caret) {
            caret -= 1;
        }
        self.caret = Some(caret);
    }

    /// Pushes one undo snapshot (bounded, clears redo).
    pub fn push_undo(&mut self, text: &str, caret: usize) {
        const UNDO_LIMIT: usize = 1000;
        if self.undo.len() >= UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.undo.push((text.to_owned(), caret));
        self.redo.clear();
    }

    /// Restores the previous undo snapshot into `text`.
    pub fn undo(&mut self, text: &mut String) -> bool {
        const UNDO_LIMIT: usize = 1000;
        let Some((previous, caret)) = self.undo.pop() else {
            return false;
        };
        if self.redo.len() >= UNDO_LIMIT {
            self.redo.remove(0);
        }
        self.redo.push((text.clone(), self.caret_in(text)));
        *text = previous;
        self.set_caret(text, caret);
        true
    }

    /// Re-applies the most recent undone snapshot into `text`.
    pub fn redo(&mut self, text: &mut String) -> bool {
        const UNDO_LIMIT: usize = 1000;
        let Some((next, caret)) = self.redo.pop() else {
            return false;
        };
        if self.undo.len() >= UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.undo.push((text.clone(), self.caret_in(text)));
        *text = next;
        self.set_caret(text, caret);
        true
    }
}

/// The full-screen question dialog state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionDialog {
    /// The questions.
    pub questions: Vec<QuestionView>,
    /// The current page (`questions.len()` is the review page).
    pub page: usize,
    /// The highlighted row on the page (options, then Other).
    pub cursor: usize,
    /// Per-question selected flags.
    pub selected: Vec<Vec<bool>>,
    /// Per-question free-text answers.
    pub other: Vec<String>,
    /// Per-question free-text caret/undo state.
    pub other_edit: Vec<QuestionOtherEdit>,
    /// Whether the Other row is being edited.
    pub editing_other: bool,
    /// The review page's highlighted button (0 submit, 1 cancel).
    pub review_selected: usize,
    /// The calling session.
    pub agent: String,
    /// The call id, when the ask carried one.
    pub call_id: Option<String>,
}

impl QuestionDialog {
    /// The review page marker.
    #[must_use]
    pub const fn on_review(&self) -> bool {
        self.page >= self.questions.len()
    }

    /// Advances to the next question page (clamped at the review page).
    pub const fn next_page(&mut self) {
        if self.page < self.questions.len() {
            self.page += 1;
        }
        self.cursor = 0;
        self.editing_other = false;
    }

    /// Steps back one question page.
    pub const fn prev_page(&mut self) {
        self.page = self.page.saturating_sub(1);
        self.cursor = 0;
        self.editing_other = false;
    }

    /// The answer batch (`{answers:[{id, selected, custom?}]}`).
    #[must_use]
    pub fn answer_batch(&self) -> Value {
        let mut answers = Vec::new();
        for (index, question) in self.questions.iter().enumerate() {
            let selected: Vec<String> = question
                .options
                .iter()
                .enumerate()
                .filter(|(option, _)| {
                    self.selected
                        .get(index)
                        .and_then(|flags| flags.get(*option))
                        .copied()
                        .unwrap_or(false)
                })
                .map(|(_, option)| option.label.clone())
                .collect();
            let custom = self
                .other
                .get(index)
                .filter(|text| !text.trim().is_empty())
                .cloned();
            let mut item = serde_json::json!({ "id": question.id });
            if question.multi_select {
                item["selected"] = serde_json::json!(selected);
            } else {
                item["selected"] = serde_json::json!(if custom.is_some() {
                    Vec::<String>::new()
                } else {
                    selected
                });
            }
            if let Some(custom) = custom {
                item["custom"] = serde_json::json!(custom);
            }
            answers.push(item);
        }
        serde_json::json!({ "answers": answers })
    }
}

/// One task-list row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoRow {
    /// The task content.
    pub content: String,
    /// The status word (`pending`/`in_progress`/`completed`).
    pub status: String,
}

/// One durable child row (the parent's `subagent/catalog` fold).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentRow {
    /// The child session identity.
    pub id: String,
    /// The durable creation label, when the row carries one.
    pub label: Option<String>,
    /// The discovery mode (`one-shot`/`continuable`/`external`/`unknown`).
    pub mode: String,
    /// The child's creation time (epoch ms) from `childCreatedAt`.
    pub created_at: u64,
}

/// Tree and lifecycle metadata for one subagent row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubagentLineage {
    /// The parent session identity (the root session or another child).
    pub parent: Option<String>,
    /// Nesting depth (1 = direct child of the current session).
    pub depth: usize,
    /// Lifecycle word (`running`/`inactive`/`done`/`failed`/`stopped`).
    pub status: String,
    /// Optional error/stop detail.
    pub detail: Option<String>,
}

/// One running delegation row for the fixed subagent card.
///
/// The row follows the `subagent/start` → `subagent/end` lifecycle
/// edges: a settled tool call never retires it, because the child keeps
/// running after the activation reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelegationRow {
    /// The child session identity the start/end edges name.
    pub id: String,
    /// The model-written description (the agent's display name).
    pub label: String,
    /// The delegated prompt (the running task).
    pub task: String,
    /// The delegation's start anchor (epoch ms); zero when no anchor is
    /// observable, in which case the duration segment is omitted.
    pub started_ms: i64,
}

/// Live progress folded from one child session's own events.
///
/// The parent transcript never mixes child events into its blocks; this
/// side channel only drives the subagent panel and the fixed delegation
/// card (last activity, turn count and cumulative token usage).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubagentProgress {
    /// The latest concise activity label (for example `bash: cargo test`).
    pub activity: String,
    /// The durable event time of the latest progress update (epoch ms).
    pub updated_ms: i64,
    /// The number of turns started by the child.
    pub turns: u64,
    /// Cumulative uncached input tokens reported by the child.
    pub input_tokens: u64,
    /// Cumulative output tokens reported by the child.
    pub output_tokens: u64,
    /// Cumulative cached-read tokens reported by the child.
    pub cache_read_tokens: u64,
    /// Cumulative cache-write tokens reported by the child.
    pub cache_write_tokens: u64,
}

/// One read-only session preview (a child session from Ctrl+R, or a
/// candidate session from the `/resume` picker's Ctrl+V).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentPreview {
    /// The overlay heading (`Subagent` or `Session`).
    pub heading: String,
    /// The previewed session identity.
    pub id: String,
    /// The display title (`label`, else the id).
    pub title: String,
    /// The rendered message lines.
    pub lines: Vec<String>,
    /// The vertical scroll offset (rows; the renderer clamps it).
    pub scroll: u16,
}

/// One parent-to-child message being composed from the Ctrl+R panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentPrompt {
    /// The target child session.
    pub target: String,
    /// The draft text.
    pub text: String,
}

/// One background job row (the `jobs` service listing).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRow {
    /// The registry-issued id.
    pub id: String,
    /// The producer kind.
    pub kind: String,
    /// The producer label.
    pub label: String,
    /// The lifecycle state.
    pub status: String,
    /// The live progress line, when any.
    pub progress: Option<String>,
    /// The terminal reason, when settled.
    pub detail: Option<String>,
    /// Registration time (epoch ms), when known.
    pub started_at: Option<i64>,
    /// Settlement time (epoch ms), when known.
    pub finished_at: Option<i64>,
    /// Total retained output bytes, when the service reports them.
    pub output_total: u64,
}

impl JobRow {
    /// Whether this row is still live (`running` / `stopping`).
    #[must_use]
    pub fn is_live(&self) -> bool {
        matches!(self.status.as_str(), "running" | "stopping")
    }

    /// The display label (`label` when non-empty, else the id).
    #[must_use]
    pub fn display_label(&self) -> &str {
        if self.label.trim().is_empty() {
            &self.id
        } else {
            &self.label
        }
    }
}

/// One read-only job-output preview with live-follow state.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "follow_live/follow_closed/dropped and the newline flag are orthogonal view state"
)]
pub struct JobOutputPreview {
    /// The job id.
    pub id: String,
    /// The producer kind.
    pub kind: String,
    /// The display title (label, else id).
    pub title: String,
    /// The live or terminal status word.
    pub status: String,
    /// Registration time (epoch ms), when known.
    pub started_at: Option<i64>,
    /// Settlement time (epoch ms), when known.
    pub finished_at: Option<i64>,
    /// Total output bytes reported by the feed.
    pub output_total: u64,
    /// The assembled output text lines (bounded to the newest 5000).
    pub lines: Vec<String>,
    /// The requested vertical scroll offset (updated by the renderer).
    pub scroll: u16,
    /// Whether the view follows the newest output.
    pub follow_live: bool,
    /// Body height measured by the last draw.
    pub viewport_rows: u16,
    /// Maximum top scroll measured by the last draw.
    pub max_scroll: u16,
    /// Whether earlier output was dropped from the retained buffer.
    pub dropped: bool,
    /// Whether the follow stream has ended.
    pub follow_closed: bool,
    /// Whether the last retained line was newline-terminated.
    ends_with_newline: bool,
}

impl JobOutputPreview {
    /// Maximum bytes retained from one streamed output line.
    const MAX_LINE_BYTES: usize = 64 * 1024;
    /// Maximum retained bytes across the live follow buffer.
    const MAX_TOTAL_BYTES: usize = 8 * 1024 * 1024;

    /// Builds a settled snapshot preview from preassembled lines.
    #[must_use]
    pub fn snapshot(id: &str, title: &str, lines: Vec<String>) -> Self {
        Self {
            id: id.to_owned(),
            kind: "job".to_owned(),
            title: title.to_owned(),
            status: "completed".to_owned(),
            started_at: None,
            finished_at: None,
            output_total: 0,
            lines,
            scroll: 0,
            follow_live: true,
            viewport_rows: 0,
            max_scroll: 0,
            dropped: false,
            follow_closed: true,
            ends_with_newline: true,
        }
    }

    /// Opens a live-follow preview for one job, seeded from its row.
    #[must_use]
    pub fn begin_follow(id: &str, row: Option<&JobRow>) -> Self {
        let title = row.map_or_else(|| id.to_owned(), |row| row.display_label().to_owned());
        Self {
            id: id.to_owned(),
            kind: row.map_or_else(|| "job".to_owned(), |row| row.kind.clone()),
            title,
            status: row.map_or_else(|| "running".to_owned(), |row| row.status.clone()),
            started_at: row.and_then(|row| row.started_at),
            finished_at: row.and_then(|row| row.finished_at),
            output_total: row.map_or(0, |row| row.output_total),
            lines: Vec::new(),
            scroll: 0,
            follow_live: true,
            viewport_rows: 0,
            max_scroll: 0,
            dropped: false,
            follow_closed: row.is_some_and(|row| !row.is_live()),
            ends_with_newline: true,
        }
    }

    /// Replaces the retained lines from an assembled output snapshot.
    pub fn set_snapshot_text(&mut self, text: &str, dropped: bool) {
        self.lines = text.lines().map(str::to_owned).collect();
        if self.lines.is_empty() && !text.is_empty() {
            self.lines.push(String::new());
        }
        self.ends_with_newline = text.ends_with('\n') || text.is_empty();
        self.dropped = dropped;
        self.trim_lines();
    }

    /// Appends one streamed output chunk, preserving partial lines.
    pub fn append_output(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let mut rest = text;
        while !rest.is_empty() {
            let (part, had_newline) = rest
                .find('\n')
                .map_or((rest, false), |index| (&rest[..index], true));
            if (self.lines.is_empty() || self.ends_with_newline)
                && (!part.is_empty() || had_newline)
            {
                self.lines.push(String::new());
                self.ends_with_newline = false;
            }
            if !part.is_empty() {
                if let Some(last) = self.lines.last_mut() {
                    last.push_str(part.trim_end_matches('\r'));
                    if last.len() > Self::MAX_LINE_BYTES {
                        let mut cut = last.len() - Self::MAX_LINE_BYTES;
                        while cut < last.len() && !last.is_char_boundary(cut) {
                            cut += 1;
                        }
                        last.drain(..cut);
                        self.dropped = true;
                    }
                }
                self.ends_with_newline = false;
            }
            if had_newline {
                self.ends_with_newline = true;
            }
            let advance = part.len() + usize::from(had_newline);
            rest = &rest[advance..];
        }
        self.trim_lines();
    }

    fn trim_lines(&mut self) {
        const MAX_LINES: usize = 5000;
        if self.lines.len() > MAX_LINES {
            let drop_count = self.lines.len() - MAX_LINES;
            self.lines.drain(..drop_count);
            self.dropped = true;
        }
        let total: usize = self.lines.iter().map(String::len).sum();
        if total > Self::MAX_TOTAL_BYTES && self.lines.len() > 1 {
            let mut excess = total - Self::MAX_TOTAL_BYTES;
            let mut drop_count = 0;
            while excess > 0 && drop_count + 1 < self.lines.len() {
                excess = excess.saturating_sub(self.lines[drop_count].len());
                drop_count += 1;
            }
            if drop_count > 0 {
                self.lines.drain(..drop_count);
                self.dropped = true;
            }
        }
    }
}

/// One workflow run folded from the kernel `workflow/*` events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowRun {
    /// The run identity.
    pub id: String,
    /// The metadata name.
    pub name: String,
    /// Lifecycle status (`running` / `completed` / `cancelled` / `failed`).
    pub status: String,
    /// Start timestamp (epoch ms).
    pub started_ms: i64,
    /// End timestamp (epoch ms), when settled.
    pub ended_ms: Option<i64>,
    /// Current 1-based phase index.
    pub phase_index: Option<u64>,
    /// Declared phase count.
    pub phase_total: Option<u64>,
    /// Current phase title.
    pub phase_title: Option<String>,
    /// Number of agent calls started.
    pub agents_started: u32,
    /// Number of agent calls completed.
    pub agents_done: u32,
    /// Number of agent calls failed.
    pub agents_failed: u32,
    /// Number of agent calls currently live.
    pub agents_running: u32,
    /// Terminal error message, when failed.
    pub error: Option<String>,
    /// Recent log lines (newest 500 retained).
    pub log: Vec<String>,
    /// Agent start sequence numbers already folded (the durable record and
    /// kernel event both carry the same seq; dedup keeps them idempotent).
    agent_start_seqs: HashSet<u64>,
    /// Agent end sequence numbers already folded.
    agent_end_seqs: HashSet<u64>,
}

/// One open workflow-list/detail overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowOverlay {
    /// Highlighted run index in the rendered sorted list.
    pub selected: usize,
    /// The open detail view, when any.
    pub detail: Option<WorkflowDetailView>,
}

/// One open workflow detail view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowDetailView {
    /// The run identity shown by this detail overlay.
    pub run_id: String,
    /// The vertical scroll offset.
    pub scroll: u16,
}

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
pub(crate) struct TimelineCache {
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
pub(crate) struct TimelineCacheEntry {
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
pub(crate) struct StreamCache {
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
pub(crate) struct StreamKey {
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
pub(crate) struct CellRect {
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

/// One screen cell coordinate for a screen selection anchor/focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectionPoint {
    /// Terminal column (0-based).
    pub column: u16,
    /// Terminal row (0-based).
    pub row: u16,
}

/// The active screen selection (terminal-cell coordinates captured by drag).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    /// Where the drag started.
    pub anchor: SelectionPoint,
    /// Where the pointer/caret currently ends.
    pub focus: SelectionPoint,
    /// Whether a drag gesture is still in progress.
    pub dragging: bool,
}

impl Selection {
    /// The normalized (top-left, bottom-right) corners in row-major order.
    #[must_use]
    pub const fn ordered(self) -> (SelectionPoint, SelectionPoint) {
        let anchor_first = self.anchor.row < self.focus.row
            || (self.anchor.row == self.focus.row && self.anchor.column <= self.focus.column);
        if anchor_first {
            (self.anchor, self.focus)
        } else {
            (self.focus, self.anchor)
        }
    }
}

/// One row of the interactive `/settings` overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingEntry {
    /// The config key (and persistence path segment).
    pub key: &'static str,
    /// The display label.
    pub label: &'static str,
    /// The current value label.
    pub value: String,
    /// The one-line description.
    pub description: &'static str,
}

/// The inline rename prompt opened from the resume picker (`Ctrl+R`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenamePrompt {
    /// The session id being renamed.
    pub target: String,
    /// The editable title.
    pub text: String,
    /// Caret byte offset inside `text`.
    pub caret: usize,
}

/// The open interactive `/settings` overlay state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SettingsOverlay {
    /// The search/filter text.
    pub filter: String,
    /// Caret byte offset inside `filter`.
    pub caret: usize,
    /// Selected row index in the filtered list.
    pub selected: usize,
    /// Theme submenu selection index, when the theme selector is open.
    pub theme_menu: Option<usize>,
}

/// The theme choices offered by the `/theme` selector.
pub const THEME_CHOICES: [&str; 3] = ["auto", "dark", "light"];

/// The interactive rectangles and effective scroll offsets of the last frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct FrameGeometry {
    /// The whole terminal frame.
    pub full: CellRect,
    /// The composer input band.
    pub input: CellRect,
    /// The transcript viewport.
    pub timeline: CellRect,
    /// The padded transcript content rect (text width excludes output pad).
    pub timeline_content: CellRect,
    /// The timeline scrollbar column, when the transcript overflows.
    pub timeline_scrollbar: CellRect,
    /// The clickable `Jump to latest` overlay rect (zero when not shown).
    pub jump_latest: CellRect,
    /// Picker overlay (outer border).
    pub picker: CellRect,
    /// Picker overlay (inner content).
    pub picker_inner: CellRect,
    /// Question modal (full frame).
    pub question: CellRect,
    /// Question modal content.
    pub question_inner: CellRect,
    /// Approval card (outer border).
    pub approval: CellRect,
    /// Approval card content.
    pub approval_inner: CellRect,
    /// Secret prompt (outer border).
    pub secret: CellRect,
    /// Secret prompt content.
    pub secret_inner: CellRect,
    /// Subagent prompt composer (outer border).
    pub subagent_prompt: CellRect,
    /// Subagent prompt content.
    pub subagent_prompt_inner: CellRect,
    /// Terminal attach body (inner content without borders).
    pub terminal_body: CellRect,
    /// Terminal attach right-border scrollbar column.
    pub terminal_scrollbar: CellRect,
    /// Effective question scroll of this frame.
    pub question_scroll: u16,
    /// Effective approval scroll of this frame.
    pub approval_scroll: u16,
}

/// One visible timeline block's screen rectangle for pointer hit-testing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BlockHit {
    /// The `blocks` index of the block.
    pub block_index: usize,
    /// The visible screen rows the block occupies.
    pub rect: CellRect,
}

/// One interactive row in the question dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuestionHit {
    /// One option row by index.
    Option(usize),
    /// The free-text Other row.
    Other,
    /// The review Submit button.
    Submit,
    /// The review Cancel button.
    Cancel,
}

/// A question row mapped from its screen row to its action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct QuestionHitRow {
    /// Absolute screen row.
    pub row: u16,
    /// The action that row activates.
    pub hit: QuestionHit,
}

/// One undo/redo snapshot of the composer buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InputSnapshot {
    /// The buffer text.
    pub input: String,
    /// The caret byte offset.
    pub caret: usize,
    /// The paste registry referenced by markers in `input`.
    pub pastes: BTreeMap<u32, String>,
    /// The next paste id to allocate.
    pub paste_counter: u32,
}

/// The editor's last edit class (drives undo coalescing and kill accumulation).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum EditAction {
    /// No edit since the last movement or unrelated action.
    #[default]
    None,
    /// A run of word characters (one undo unit).
    TypeWord,
    /// A kill operation (consecutive kills accumulate in the kill ring).
    Kill,
    /// A yank operation.
    Yank,
}

/// Which way a pending character jump searches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JumpDirection {
    /// Search after the caret.
    Forward,
    /// Search before the caret.
    Backward,
}

/// The TUI model.
#[expect(
    clippy::struct_excessive_bools,
    reason = "the model holds the orthogonal UI flags PRD 18.2 names"
)]
#[derive(Debug, Clone)]
pub struct Model {
    /// The session identity.
    pub session_id: String,
    /// The working directory label.
    pub cwd: String,
    /// The model id.
    pub model: Option<String>,
    /// The provider id.
    pub provider: Option<String>,
    /// The selected reasoning effort id, when the route declares one.
    pub reasoning_effort: Option<String>,
    /// The restored goal phase (`active`/`paused`/`blocked`/`complete`),
    /// when the session log carries a goal.
    pub goal_phase: Option<String>,
    /// The goal objective, when a goal snapshot is present.
    pub goal_objective: Option<String>,
    /// The blocked reason message, when the goal is blocked.
    pub goal_blocked_message: Option<String>,
    /// The blocked reason code, when the goal is blocked.
    pub goal_blocked_code: Option<String>,
    /// Admitted goal rounds, when the goal snapshot carries the count.
    pub goal_rounds_started: Option<u64>,
    /// Maximum goal rounds, when the goal snapshot declares one.
    pub goal_max_rounds: Option<u64>,
    /// Whether the process-local goal activation edge is disarmed.
    pub goal_disarmed: bool,
    /// The effective sandbox mode from `sandbox/mode`, when known.
    pub sandbox_mode: Option<String>,
    /// The effective approval policy from `approval/policy`, when known.
    pub approval_policy: Option<String>,
    /// Active reminder count from the schedule feed.
    pub schedule_count: usize,
    /// Earliest scheduled instant (epoch ms), when known.
    pub schedule_next_ms: Option<i64>,
    /// Retained terminal count from the terminal browser.
    pub terminal_count: usize,
    /// Latest workspace-changes summary total (`None` hides the footer).
    pub changes_total: Option<usize>,
    /// Unified workflow runs folded from kernel workflow events.
    pub workflows: Vec<WorkflowRun>,
    /// Workflow run ids recorded in this session's durable records.
    workflow_owned: std::collections::HashSet<String>,
    /// Open `/workflows` overlay, when any.
    pub workflow_overlay: Option<WorkflowOverlay>,
    /// The folded session title (the `session-title` boot read; rendered as
    /// the dim subtitle segment between the brand and the session id).
    pub title: Option<String>,
    /// The active permission preset.
    pub preset: String,
    /// The Agent preset this session runs (the `agentPreset` projection;
    /// `None` for a session composed plain native). Rendered in the
    /// footer and marked by `/preset` alone.
    pub agent_preset: Option<String>,
    /// The timeline blocks.
    pub blocks: Vec<Block>,
    /// The rendered-timeline cache (see [`TimelineCache`]).
    pub(crate) timeline_cache: TimelineCache,
    /// The rendered live-stream tail cache (see [`StreamCache`]).
    pub(crate) stream_cache: StreamCache,
    /// Monotonic revision of `blocks`; every mutation path bumps it so
    /// the renderer rebuilds exactly the frames that changed.
    pub(crate) blocks_rev: u64,
    /// The live stream (cleared on settlement).
    pub stream: Option<StreamBuffer>,
    /// Whether reasoning lines render (the `show-reasoning` session gate;
    /// the dsh `showReasoning` twin).
    pub show_reasoning: bool,
    /// The active terminal theme (runtime-switchable from `/settings`).
    pub theme: crate::theme::Theme,
    /// The epoch ms when the current approval card opened (0 when none).
    pub approval_opened_ms: i64,
    /// The answerer interaction wait budget in milliseconds (the timeout
    /// shown as a countdown on the approval card).
    pub interaction_timeout_ms: u64,
    /// The open interactive settings overlay, when any.
    pub settings: Option<SettingsOverlay>,
    /// The inline resume-picker rename prompt, when any.
    pub rename_prompt: Option<RenamePrompt>,
    /// Per-block reasoning overrides keyed by block index (`Some(true)` shows
    /// even when the global gate is off; `Some(false)` hides when it is on).
    pub(crate) reasoning_overrides: HashMap<usize, bool>,
    /// Whether the agent is running.
    pub running: bool,
    /// Whether a compaction transaction is open (between `compaction/start`
    /// and `compaction/end`). The manual `/compact` command can run for a
    /// long LLM summarize, so the composer's top border surfaces it instead
    /// of leaving the operator staring at an idle-looking frame.
    pub compacting: bool,
    /// The compaction reason/trigger when the start event carries one.
    pub compaction_reason: Option<String>,
    /// The active provider retry wait, when one is scheduled.
    pub retry: Option<RetryStatus>,
    /// Transient toast message and its expiry (epoch ms).
    pub toast: Option<(String, i64)>,
    /// When the open compaction transaction started (epoch ms), for the
    /// activity row's elapsed duration.
    compact_started_ms: Option<i64>,
    /// The queued prompts (FIFO preview).
    pub queue: Vec<QueuedPrompt>,
    /// The pending-inbox mirror: per splice target, the message ids the
    /// durable `agent/inbox/spliced` fold leaves pending. A removal
    /// splice reports only counts and positions, so the mirror is what
    /// maps a claim back to the preview rows it consumed.
    inbox_mirror: HashMap<String, Vec<String>>,
    /// The scroll offset (rows).
    pub scroll: usize,
    /// Whether auto-follow is armed.
    pub follow: bool,
    /// The last measured maximum scroll (set by the renderer each frame).
    pub max_scroll: usize,
    /// The input buffer.
    pub input: String,
    /// The caret byte offset.
    pub caret: usize,
    /// Folded large pastes referenced by `[paste #N …]` markers in `input`.
    pub(crate) pastes: BTreeMap<u32, String>,
    /// The next paste id to allocate.
    pub(crate) paste_counter: u32,
    /// The last measured input width (display cells; updated by `draw`).
    pub input_width: u16,
    /// Horizontal padding inside the composer (cells per side, 0..=3).
    pub editor_padding_x: u16,
    /// Horizontal padding around timeline content (0 or 1 cell per side).
    pub output_pad: u16,
    /// Whether the terminal hardware cursor is placed; `false` draws the
    /// reverse-video block cursor instead (pi's `showHardwareCursor`).
    pub show_hardware_cursor: bool,
    /// Retained scrollback ceiling for `/terminal` attach views.
    pub terminal_scrollback: usize,
    /// The TUI presentation mode (`fullscreen` or `regular`).
    pub tui_mode: String,
    /// Maximum visible completion rows (3..=20, default 5).
    pub autocomplete_max_visible: u16,
    /// The query text of the currently displayed completion menu (used for
    /// matched-character highlighting in the overlay).
    pub completion_filter: String,
    /// The visible composer window's first visual row (updated by `draw`).
    pub input_scroll: u16,
    /// Whether a timeline scrollbar drag gesture is active.
    pub scrollbar_drag: bool,
    /// The sticky display column while moving vertically through visual rows.
    pub(crate) preferred_visual_col: Option<u16>,
    /// Undo snapshots (oldest first).
    pub(crate) undo_stack: Vec<InputSnapshot>,
    /// Redo snapshots (oldest first).
    pub(crate) redo_stack: Vec<InputSnapshot>,
    /// The Emacs-style kill ring (oldest first).
    pub(crate) kill_ring: Vec<String>,
    /// The last editor action class.
    pub(crate) last_edit_action: EditAction,
    /// Last frame geometry for pointer hit-testing.
    pub(crate) frame: FrameGeometry,
    /// The active screen selection, when any.
    pub selection: Option<Selection>,
    /// A pending click point that becomes a selection anchor on drag.
    pub(crate) selection_armed: Option<SelectionPoint>,
    /// A timeline block click deferred until mouse-up so a drag selects text
    /// instead of toggling the card under the pointer.
    pub(crate) pending_block_click: Option<usize>,
    /// The last drawn frame's cell symbols (rows of cell strings) for copy.
    pub(crate) frame_rows: Vec<Vec<String>>,
    /// User scroll offset for the question dialog.
    pub(crate) question_scroll: u16,
    /// User scroll offset for the approval dialog.
    pub(crate) approval_scroll: u16,
    /// The hovered approval option index (mouse pointer).
    pub approval_hover: Option<usize>,
    /// Visible timeline block rectangles mapped to `blocks` indices.
    pub(crate) block_hits: Vec<BlockHit>,
    /// Question rows mapped to actions for pointer clicks.
    pub(crate) question_hits: Vec<QuestionHitRow>,
    /// Approval option rows mapped to their option index for pointer clicks.
    pub(crate) approval_hits: Vec<(u16, usize)>,
    /// Completion menu rows mapped to their item index for pointer clicks.
    pub(crate) completion_hits: Vec<(u16, usize)>,
    /// The hovered picker row index (mouse pointer).
    pub picker_hover: Option<usize>,
    /// The hovered question row hit (mouse pointer).
    pub(crate) question_hover: Option<QuestionHit>,
    /// Caret byte offset in the secret prompt (None = end of value).
    pub(crate) secret_caret: Option<usize>,
    /// Whether the secret prompt currently reveals its value (Ctrl+R).
    pub(crate) secret_reveal: bool,
    /// Caret byte offset in the subagent prompt (None = end of text).
    pub(crate) subagent_prompt_caret: Option<usize>,
    /// The byte range of the most recent yank (for yank-pop).
    pub(crate) last_yank: Option<(usize, usize)>,
    /// A pending `Ctrl+]` / `Ctrl+Alt+]` character jump.
    pub(crate) pending_jump: Option<JumpDirection>,
    /// The prompt history.
    pub history: Vec<String>,
    /// The history cursor (`None` while editing the draft).
    pub history_cursor: Option<usize>,
    /// The workspace-scoped history backing store (attached by the TUI
    /// entry; `None` in pure tests that only exercise the in-memory vector).
    pub(crate) history_store: Option<crate::history::Store>,
    /// Whether a log resync is replaying events and defers the workspace
    /// history sync until the final working directory is known.
    history_resync: bool,
    /// The saved draft while browsing history.
    pub draft: String,
    /// Caret byte offset saved with the draft.
    pub(crate) draft_caret: usize,
    /// Paste registry saved with the draft.
    pub(crate) draft_pastes: BTreeMap<u32, String>,
    /// Paste id counter saved with the draft.
    pub(crate) draft_paste_counter: u32,
    /// Whether the help overlay is open (`?`).
    pub help: bool,
    /// Vertical scroll offset of the open help panel.
    pub help_scroll: u16,
    /// The task-list snapshot (Ctrl+T task panel).
    pub todos: Vec<TodoRow>,
    /// Whether the task panel is open.
    pub task_panel: bool,
    /// Whether the operator explicitly collapsed the task panel this process.
    todo_collapsed_by_user: bool,
    /// The durable direct-child catalog (Ctrl+R subagent panel).
    pub subagents: Vec<SubagentRow>,
    /// Parent/depth/status metadata for each subagent row.
    subagent_lineage: HashMap<String, SubagentLineage>,
    /// Subagent ids the operator cleared locally (not re-added by refresh).
    cleared_subagents: std::collections::HashSet<String>,
    /// The running delegations (the fixed card; `subagent/start` adds,
    /// `subagent/end` retires).
    delegations: Vec<DelegationRow>,
    /// Live child progress keyed by child session id.
    subagent_progress: HashMap<String, SubagentProgress>,
    /// Whether the subagent panel is open.
    pub subagent_panel: bool,
    /// The highlighted Ctrl+R row.
    pub subagent_selected: usize,
    /// The open read-only child preview, when any.
    pub subagent_preview: Option<SubagentPreview>,
    /// The open parent-to-child message composer, when any.
    pub subagent_prompt: Option<SubagentPrompt>,
    /// A cancelled composer draft kept for resuming (target, text).
    pub subagent_prompt_draft: Option<(String, String)>,
    /// The background-job rows (the `/jobs` panel).
    pub jobs: Vec<JobRow>,
    /// Whether the job panel is open.
    pub job_panel: bool,
    /// Whether the last background refresh failed (panel shows `(stale)`).
    pub job_panel_stale: bool,
    /// Whether `/jobs` is waiting for its first successful refresh reply.
    pub(crate) job_panel_pending_open: bool,
    /// The highlighted job row.
    pub job_selected: usize,
    /// The open read-only job-output preview, when any.
    pub job_output: Option<JobOutputPreview>,
    /// The open read-only text-file preview, when any.
    pub file_preview: Option<FilePreview>,
    /// The active preview search state, when a read-only preview has it open.
    pub preview_search: Option<PreviewSearch>,
    /// The open completion menu, when candidates are offered.
    pub completion: Option<CompletionState>,
    /// The active completion query and its replacement range.
    pub completion_query: Option<CompletionQuery>,
    /// The open menu shows candidates for an OLDER query (the operator has
    /// kept typing; the replacement is debouncing). A stale menu renders
    /// but refuses to apply: the layout stays put while the universe
    /// recomputes.
    pub completion_stale: bool,
    /// Whether a completion query is waiting for its debounced reply.
    pub completion_loading: bool,
    /// Whether the last completed query returned no candidates.
    pub completion_empty: bool,
    /// The debounce deadline for the active query (epoch ms).
    completion_due_ms: Option<i64>,
    /// The plan-mode active flag.
    pub plan_active: bool,
    /// The turn/step counters.
    pub turn: u64,
    /// The input token total.
    pub usage_in: u64,
    /// The output token total.
    pub usage_out: u64,
    /// The session-cumulative cached-read token total.
    pub usage_cache_read: u64,
    /// The session-cumulative cache-write token total.
    pub usage_cache_write: u64,
    /// The session-cumulative cost estimate in USD, when the provider
    /// supplies pricing (absent means the footer omits the `$` segment).
    pub usage_cost: Option<f64>,
    /// Whether automatic context compaction is enabled for this session
    /// (the footer's `(auto)` marker).
    pub auto_compact: bool,
    /// The prompt-side token count of the latest model call (uncached
    /// input plus the cache read and write legs).
    pub ctx_used: u64,
    /// The route's declared context window in tokens; zero means the
    /// route declared none (the percentage stays hidden rather than
    /// rendering against a fabricated default).
    pub ctx_window: u64,
    /// The `contextPressure` projection's provider pressure sample (prompt
    /// side of the latest reported usage), when the projection has one.
    pub ctx_pressure: Option<u64>,
    /// The `contextPressure` projection's projected next-request tokens
    /// (pressure plus post-sample surface movement), the footer's `ctx`
    /// numerator when the authoritative measurement is unavailable.
    pub ctx_projected: Option<u64>,
    /// The token-meter measurement total (the same numerator automatic
    /// compaction compares against its threshold), once measured.
    pub ctx_measured: Option<u64>,
    /// The latest turn's start time (epoch ms), while one runs.
    turn_started_ms: Option<i64>,
    /// The output tokens produced by the running turn.
    turn_out: u64,
    /// The settled output-token rate of the most recent turn.
    last_tok_per_sec: Option<f64>,
    /// The last `agent/error` message, cleared by a later turn end.
    pub failure: Option<String>,
    /// The armed idle-exit state (double Ctrl+C within three seconds).
    pub exit_armed: bool,
    /// The session allowlist for the approval `a` answer (command text).
    pub allow_session: Vec<String>,
    /// The pending approval dialog.
    pub approval: Option<ApprovalDialog>,
    /// The pending question dialog.
    pub question: Option<QuestionDialog>,
    /// The open filterable picker overlay, when any (the opaque-id
    /// commands: `/resume`, `/model`, `/preset`, …).
    pub picker: Option<Picker>,
    /// The open read-only plan preview overlay, when any.
    pub plan_preview: Option<PlanPreview>,
    /// The open read-only management overlay (`/plugins`, `/mcp`,
    /// `/config`, `/changes`).
    pub info_panel: Option<InfoPanel>,
    /// The open masked credential prompt (`/key <ref>`).
    pub secret_prompt: Option<SecretPrompt>,
    /// The open terminal attach overlay (`/terminal`).
    pub terminal: Option<crate::terminal_view::TerminalView>,
    /// The latest durable workspace-changes marker.
    pub changes: Option<ChangeMarker>,
    /// The current git branch for the footer, when known.
    pub git_branch: Option<String>,
    /// Configured action-name → key-event bindings.
    pub keybindings: crate::keymap::Bindings,
    /// The open transcript search overlay, when any.
    pub search: Option<crate::search::SearchState>,
    /// The last closed search query and selected match (global next/prev).
    pub last_search: Option<(String, usize)>,
}

impl Model {
    /// Builds an empty model for one session.
    #[expect(
        clippy::too_many_lines,
        reason = "one exhaustive field initializer keeps Default-free model construction auditable"
    )]
    #[must_use]
    pub fn new(session_id: &str, cwd: &str) -> Self {
        Self {
            session_id: session_id.to_owned(),
            cwd: cwd.to_owned(),
            model: None,
            provider: None,
            reasoning_effort: None,
            goal_phase: None,
            goal_objective: None,
            goal_blocked_message: None,
            goal_blocked_code: None,
            goal_rounds_started: None,
            goal_max_rounds: None,
            goal_disarmed: false,
            sandbox_mode: None,
            approval_policy: None,
            schedule_count: 0,
            schedule_next_ms: None,
            terminal_count: 0,
            changes_total: None,
            workflows: Vec::new(),
            workflow_owned: std::collections::HashSet::new(),
            workflow_overlay: None,
            title: None,
            preset: "workspace-write".to_owned(),
            agent_preset: None,
            blocks: Vec::new(),
            timeline_cache: TimelineCache::default(),
            stream_cache: StreamCache::default(),
            blocks_rev: 0,
            stream: None,
            running: false,
            compacting: false,
            compaction_reason: None,
            retry: None,
            toast: None,
            compact_started_ms: None,
            queue: Vec::new(),
            inbox_mirror: HashMap::new(),
            show_reasoning: true,
            theme: crate::theme::Theme::Auto,
            approval_opened_ms: 0,
            interaction_timeout_ms: 600_000,
            settings: None,
            rename_prompt: None,
            reasoning_overrides: HashMap::new(),
            scroll: 0,
            follow: true,
            max_scroll: 0,
            input: String::new(),
            caret: 0,
            pastes: BTreeMap::new(),
            paste_counter: 0,
            input_width: 80,
            editor_padding_x: 0,
            output_pad: 1,
            show_hardware_cursor: false,
            terminal_scrollback: 4000,
            tui_mode: "fullscreen".to_owned(),
            autocomplete_max_visible: 5,
            completion_filter: String::new(),
            input_scroll: 0,
            scrollbar_drag: false,
            preferred_visual_col: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            kill_ring: Vec::new(),
            last_edit_action: EditAction::None,
            frame: FrameGeometry::default(),
            selection: None,
            selection_armed: None,
            pending_block_click: None,
            frame_rows: Vec::new(),
            question_scroll: 0,
            approval_scroll: 0,
            approval_hover: None,
            block_hits: Vec::new(),
            question_hits: Vec::new(),
            approval_hits: Vec::new(),
            completion_hits: Vec::new(),
            picker_hover: None,
            question_hover: None,
            secret_caret: None,
            secret_reveal: false,
            subagent_prompt_caret: None,
            last_yank: None,
            pending_jump: None,
            history: Vec::new(),
            history_cursor: None,
            history_store: None,
            history_resync: false,
            draft: String::new(),
            draft_caret: 0,
            draft_pastes: BTreeMap::new(),
            draft_paste_counter: 0,
            help: false,
            help_scroll: 0,
            todos: Vec::new(),
            task_panel: false,
            todo_collapsed_by_user: false,
            subagents: Vec::new(),
            subagent_lineage: HashMap::new(),
            cleared_subagents: std::collections::HashSet::new(),
            delegations: Vec::new(),
            subagent_progress: HashMap::new(),
            subagent_panel: false,
            subagent_selected: 0,
            subagent_preview: None,
            subagent_prompt: None,
            subagent_prompt_draft: None,
            jobs: Vec::new(),
            job_panel: false,
            job_panel_stale: false,
            job_panel_pending_open: false,
            job_selected: 0,
            job_output: None,
            file_preview: None,
            preview_search: None,
            completion: None,
            completion_query: None,
            completion_stale: false,
            completion_loading: false,
            completion_empty: false,
            completion_due_ms: None,
            plan_active: false,
            turn: 0,
            usage_in: 0,
            usage_out: 0,
            usage_cache_read: 0,
            usage_cache_write: 0,
            usage_cost: None,
            auto_compact: false,
            ctx_used: 0,
            ctx_window: 0,
            ctx_pressure: None,
            ctx_projected: None,
            ctx_measured: None,
            turn_started_ms: None,
            turn_out: 0,
            last_tok_per_sec: None,
            failure: None,
            exit_armed: false,
            allow_session: Vec::new(),
            approval: None,
            question: None,
            picker: None,
            plan_preview: None,
            info_panel: None,
            secret_prompt: None,
            terminal: None,
            changes: None,
            git_branch: None,
            keybindings: crate::keymap::Bindings::new(),
            search: None,
            last_search: None,
        }
    }

    /// Clears the composer buffer, its caret, paste registry and transient
    /// editing state. History is untouched.
    pub fn clear_input(&mut self) {
        self.input.clear();
        self.caret = 0;
        self.pastes.clear();
        self.paste_counter = 0;
        self.preferred_visual_col = None;
        self.last_yank = None;
        self.last_edit_action = EditAction::None;
        self.invalidate_completion();
    }

    /// The composer text with paste markers expanded to their full content.
    #[must_use]
    pub fn expanded_input(&self) -> String {
        crate::paste::expand(&self.input, &self.pastes)
    }

    /// A plain-text rendering of the transcript for the optional exit dump.
    ///
    /// Session/tool text is untrusted: strip terminal control bytes before it
    /// reaches the terminal, and only emit the OSC 8/133 markers this renderer
    /// constructs itself. Without this, a malicious tool result containing
    /// `ESC]52;...` would execute after the TUI restores the main screen.
    #[must_use]
    pub fn plain_transcript(&self) -> String {
        fn sanitized(text: &str, linkify: bool) -> String {
            let clean: String = text
                .chars()
                .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
                .collect();
            if linkify {
                crate::env::osc8_linkify(&clean)
            } else {
                clean
            }
        }
        let mut out = String::new();
        for block in &self.blocks {
            match block {
                Block::User(text) => {
                    out.push_str("\x1b]133;A\x07› ");
                    out.push_str(&sanitized(text, true));
                    out.push_str("\n\x1b]133;B\x07\n");
                }
                Block::Assistant(text) => {
                    out.push_str("\x1b]133;C\x07");
                    out.push_str(&sanitized(text, true));
                    out.push_str("\n\x1b]133;D\x07\n");
                }
                Block::Reasoning(text) if self.show_reasoning => {
                    out.push_str("Reasoning\n");
                    out.push_str(&sanitized(text, false));
                    out.push_str("\n\n");
                }
                Block::Reasoning(_) => {}
                Block::Notice(notice) => {
                    out.push_str(&sanitized(&notice.text, true));
                    out.push('\n');
                }
                Block::Context(card) => {
                    out.push_str("Context · ");
                    out.push_str(&sanitized(&card.label, false));
                    if card.expanded {
                        out.push('\n');
                        out.push_str(&sanitized(&card.text, false));
                    }
                    out.push('\n');
                }
                Block::TaskNotification(notice) => {
                    out.push_str(&sanitized(
                        &format_task_notification_lines(notice, false).join("\n"),
                        false,
                    ));
                    out.push('\n');
                }
                Block::Tool(card) => {
                    out.push_str(&sanitized(&card.name, false));
                    if !card.arguments.is_empty() {
                        out.push(' ');
                        out.push_str(&sanitized(&card.arguments, false));
                    }
                    out.push('\n');
                    if let Some(result) = &card.result {
                        out.push_str(&sanitized(result, true));
                        if !result.ends_with('\n') {
                            out.push('\n');
                        }
                    }
                }
                Block::Command { name, done, .. } => {
                    out.push('/');
                    out.push_str(&sanitized(name, false));
                    out.push('\n');
                    if let Some(done) = done {
                        out.push_str(&sanitized(&done.text, false));
                        out.push('\n');
                    }
                }
                Block::Compaction(text) => {
                    out.push_str(&sanitized(text, false));
                    out.push('\n');
                }
                Block::Steer(text) => {
                    out.push_str("Steer: ");
                    out.push_str(&sanitized(text, false));
                    out.push('\n');
                }
            }
        }
        out
    }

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
    fn reset_log_derived(&mut self) {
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
            }
            SessionEventData::TurnEnd(_) => {
                self.running = false;
                self.retry = None;
                self.failure = None;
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
            | SessionEventData::RequestContext(_)
            | SessionEventData::SessionEndSeed(_)
            | SessionEventData::DeveloperMessage(_)
            | SessionEventData::SystemMessage(_) => {}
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
    fn apply_unknown(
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
    /// operator explicitly collapsed it this process; an empty list never
    /// grows an empty panel.
    fn apply_todos(&mut self, data: &serde_json::Map<String, Value>) {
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
        if !self.todos.is_empty() && !self.todo_collapsed_by_user {
            self.task_panel = true;
        }
    }

    /// Toggles the task panel (`Ctrl+T`), remembering an explicit collapse.
    pub const fn toggle_task_panel(&mut self) {
        if self.todos.is_empty() {
            return;
        }
        self.task_panel = !self.task_panel;
        self.todo_collapsed_by_user = !self.task_panel;
    }

    /// Applies one durable goal snapshot/clear change.
    fn apply_goal_change(&mut self, data: &serde_json::Map<String, Value>) {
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
    fn apply_goal_activation(&mut self, data: &serde_json::Map<String, Value>) {
        let activation = data
            .get("goal")
            .and_then(Value::as_object)
            .and_then(|goal| goal.get("activation"))
            .and_then(Value::as_str);
        if let Some(activation) = activation {
            self.goal_disarmed = activation == "disarmed";
        }
    }

    /// Folds one durable `job/registered` record into the job list.
    fn apply_job_registered(&mut self, data: &serde_json::Map<String, Value>) {
        if data
            .get("owner")
            .and_then(Value::as_str)
            .is_some_and(|owner| !owner.is_empty() && owner != self.session_id)
        {
            return;
        }
        let Some(id) = data.get("jobId").and_then(Value::as_str) else {
            return;
        };
        let kind = data
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("job")
            .to_owned();
        let label = data
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let started_at = data
            .get("startedAt")
            .and_then(Value::as_f64)
            .map(event_epoch_ms);
        self.upsert_job(JobRow {
            id: id.to_owned(),
            kind,
            label,
            status: "running".to_owned(),
            progress: None,
            detail: None,
            started_at,
            finished_at: None,
            output_total: 0,
        });
    }

    /// Folds one durable `job/settled` record into the job list.
    fn apply_job_settled(&mut self, data: &serde_json::Map<String, Value>) {
        if data
            .get("owner")
            .and_then(Value::as_str)
            .is_some_and(|owner| !owner.is_empty() && owner != self.session_id)
        {
            return;
        }
        let Some(id) = data.get("jobId").and_then(Value::as_str) else {
            return;
        };
        let status = data
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("completed")
            .to_owned();
        let detail = data
            .get("detail")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let existing = self.jobs.iter().find(|job| job.id == id).cloned();
        let started_at = data
            .get("startedAt")
            .and_then(Value::as_f64)
            .map(event_epoch_ms)
            .or_else(|| existing.as_ref().and_then(|job| job.started_at));
        let finished_at = data
            .get("finishedAt")
            .and_then(Value::as_f64)
            .map(event_epoch_ms);
        self.upsert_job(JobRow {
            id: id.to_owned(),
            kind: existing
                .as_ref()
                .map(|job| job.kind.clone())
                .or_else(|| data.get("kind").and_then(Value::as_str).map(str::to_owned))
                .unwrap_or_else(|| "job".to_owned()),
            label: existing
                .as_ref()
                .map(|job| job.label.clone())
                .or_else(|| data.get("label").and_then(Value::as_str).map(str::to_owned))
                .unwrap_or_default(),
            status,
            progress: None,
            detail,
            started_at,
            finished_at,
            output_total: existing.as_ref().map_or(0, |job| job.output_total),
        });
    }

    /// Inserts or replaces one job row and re-sorts the list.
    pub fn upsert_job(&mut self, row: JobRow) {
        let selected_id = self.jobs.get(self.job_selected).map(|job| job.id.clone());
        if let Some(index) = self.jobs.iter().position(|job| job.id == row.id) {
            let mut merged = row;
            if merged.output_total == 0 {
                merged.output_total = self.jobs[index].output_total;
            }
            if merged.is_live() && merged.progress.is_none() {
                merged.progress.clone_from(&self.jobs[index].progress);
            }
            if !merged.is_live() {
                merged.progress = None;
            }
            if merged.started_at.is_none() {
                merged.started_at = self.jobs[index].started_at;
            }
            if merged.finished_at.is_none() {
                merged.finished_at = self.jobs[index].finished_at;
            }
            self.jobs[index] = merged;
        } else {
            self.jobs.push(row);
        }
        self.sort_jobs();
        if let Some(id) = selected_id
            && let Some(index) = self.jobs.iter().position(|job| job.id == id)
        {
            self.job_selected = index;
        }
        self.job_selected = self.job_selected.min(self.jobs.len().saturating_sub(1));
    }

    /// Replaces the visible job snapshot and re-sorts it.
    pub fn set_jobs(&mut self, rows: Vec<JobRow>) {
        let selected_id = self.jobs.get(self.job_selected).map(|row| row.id.clone());
        self.jobs = rows;
        self.sort_jobs();
        if let Some(id) = selected_id
            && let Some(index) = self.jobs.iter().position(|job| job.id == id)
        {
            self.job_selected = index;
        }
        self.job_selected = self.job_selected.min(self.jobs.len().saturating_sub(1));
    }

    /// Sorts jobs: live first by `started_at` ascending, terminal after by
    /// `finished_at` descending (same millisecond then `started_at` ascending).
    pub fn sort_jobs(&mut self) {
        self.jobs.sort_by(|left, right| {
            right
                .is_live()
                .cmp(&left.is_live())
                .then_with(|| {
                    if left.is_live() {
                        left.started_at
                            .unwrap_or(i64::MAX)
                            .cmp(&right.started_at.unwrap_or(i64::MAX))
                    } else {
                        right
                            .finished_at
                            .unwrap_or(i64::MIN)
                            .cmp(&left.finished_at.unwrap_or(i64::MIN))
                    }
                })
                .then_with(|| {
                    left.started_at
                        .unwrap_or(i64::MAX)
                        .cmp(&right.started_at.unwrap_or(i64::MAX))
                })
        });
    }

    /// The current live job count (`running` + `stopping`).
    #[must_use]
    pub fn active_job_count(&self) -> usize {
        self.jobs.iter().filter(|job| job.is_live()).count()
    }

    /// Upserts one `subagent/catalog` row into the panel snapshot.
    fn apply_catalog_row(&mut self, data: &serde_json::Map<String, Value>) {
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

    /// Folds one durable `agent/inbox/spliced` mutation into the pending
    /// mirror and the queued preview.
    ///
    /// The payload names the target list, the splice position, the
    /// removed count (absent means zero), the inserted messages, and the
    /// outcome (`canceled` = the removed messages were dropped). The
    /// mirror maps the removal range back to message ids, which is the
    /// only way a preview row can learn that its submission left the
    /// inbox: a canceled removal kills the row immediately, while a
    /// claim marks it — the turn admits it (`user/message`) or the turn
    /// end drops it.
    fn apply_inbox_splice(&mut self, data: &serde_json::Map<String, Value>) {
        let Some(target) = data.get("target").and_then(Value::as_str) else {
            return;
        };
        let start = data.get("start").and_then(Value::as_u64).unwrap_or(0);
        let removed = data
            .get("removedCount")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let inserted: Vec<String> = data
            .get("inserted")
            .and_then(Value::as_array)
            .map(|messages| {
                messages
                    .iter()
                    .filter_map(|message| {
                        message.get("id").and_then(Value::as_str).map(str::to_owned)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let canceled = data.get("outcome").and_then(Value::as_str) == Some("canceled");
        let list = self.inbox_mirror.entry(target.to_owned()).or_default();
        let start = usize::try_from(start).unwrap_or(usize::MAX).min(list.len());
        let end = start
            .saturating_add(usize::try_from(removed).unwrap_or(usize::MAX))
            .min(list.len());
        let removed_ids: Vec<String> = list.splice(start..end, inserted).collect();
        for id in removed_ids {
            // A replace-in-place splice reinserts the same id: the row
            // is still pending and must stay queued.
            if list.contains(&id) {
                continue;
            }
            if canceled {
                self.queue.retain(|queued| queued.id != id);
            } else if let Some(row) = self.queue.iter_mut().find(|queued| queued.id == id) {
                row.claimed = true;
            }
        }
    }

    /// Recomputes the completion query and re-arms the debounce when the
    /// query changed (`now_ms` is the loop clock; tests pass a fake one).
    ///
    /// A query CHANGE keeps the open menu and marks it stale (the edit arm
    /// has already re-armed the debounce; the tick re-arms AGAIN from the
    /// tick clock, which is harmless — the arm is monotonic in `now_ms`).
    /// The menu only disappears when the query itself disappears (the
    /// trigger token is gone) or the operator closes it.
    pub fn refresh_completion(&mut self, now_ms: i64) {
        let next = current_completion_query(self);
        if next == self.completion_query {
            return;
        }
        if next.is_none() {
            self.completion = None;
            self.completion_stale = false;
            self.completion_loading = false;
        } else {
            if self.completion.is_some() {
                self.completion_stale = true;
            }
            self.completion_loading = true;
        }
        self.completion_empty = false;
        self.completion_query = next;
        self.completion_due_ms = self
            .completion_query
            .as_ref()
            .map(|_| now_ms.saturating_add(COMPLETION_DEBOUNCE_MS));
    }

    /// Returns the query once its debounce elapsed (the caller computes the
    /// candidate universe and calls [`Model::set_completion`]). An open
    /// stale menu no longer blocks the recompute — replacing it is the
    /// whole point of the debounce.
    pub fn poll_completion(&mut self, now_ms: i64) -> Option<CompletionQuery> {
        let due = self.completion_due_ms?;
        if now_ms < due {
            return None;
        }
        let query = self.completion_query.clone();
        self.completion_due_ms = None;
        query
    }

    /// Installs the ranked candidates for the active query (empty closes).
    pub fn set_completion(&mut self, items: Vec<CompletionItem>) {
        self.completion_empty = items.is_empty();
        self.completion = if items.is_empty() {
            None
        } else {
            Some(CompletionState::new(items))
        };
        self.completion_stale = false;
        self.completion_loading = false;
        self.completion_due_ms = None;
    }

    /// Parks the open menu when a FILE query answered empty (the operator
    /// is mid-word on a directory level that does not exist yet): the stale
    /// rows keep rendering and the debounce re-arms so the next settle of
    /// the query replaces them.
    pub fn defer_completion(&mut self, query: CompletionQuery, now_ms: i64) {
        self.completion_query = Some(query);
        self.completion_stale = self.completion.is_some();
        self.completion_loading = false;
        self.completion_empty = self.completion.is_none();
        self.completion_due_ms = Some(now_ms.saturating_add(COMPLETION_DEBOUNCE_MS));
    }

    /// Closes the menu and forgets the pending query.
    pub fn close_completion(&mut self) {
        self.completion = None;
        self.completion_query = None;
        self.completion_stale = false;
        self.completion_loading = false;
        self.completion_empty = false;
        self.completion_due_ms = None;
    }

    /// Applies the selected candidate to the input buffer; returns the
    /// applied label, or `None` when nothing is selected. A stale menu
    /// (its candidates answer an older query) never applies.
    pub fn apply_completion(&mut self) -> Option<String> {
        if self.completion_stale {
            return None;
        }
        let selected = self.completion.as_ref()?.selected_label()?.to_owned();
        let query = self.completion_query.clone()?;
        let replacement = match query.kind {
            CompletionKind::Command => format!("{selected} "),
            CompletionKind::File => format!("@{} ", mention_escape(&selected)),
            CompletionKind::Path => {
                if selected.ends_with('/') {
                    selected.clone()
                } else {
                    format!("{selected} ")
                }
            }
        };
        self.input
            .replace_range(query.start..query.end, &replacement);
        self.caret = query.start + replacement.len();
        self.close_completion();
        Some(selected)
    }

    /// Records one submitted prompt or command line in the prompt history
    /// (and in the attached workspace history store, when there is one).
    pub fn push_history(&mut self, line: String) {
        crate::history::record(self, line);
    }

    /// The INVALIDATION arm for a buffer EDIT inside the token the menu is
    /// completing: the query changed, so the open menu's rows answer an
    /// older query. The menu stays (marked stale) and the debounce re-arms
    /// against `now_ms` — wiping it here collapsed the layout twice per
    /// keystroke, the exact bounce this module exists to prevent.
    /// `invalidate_completion` remains the hard-close arm for edits that
    /// REPLACE the whole buffer (history jumps, submission) where no
    /// carry-over row is meaningful.
    pub const fn edit_invalidated_completion(&mut self, now_ms: i64) {
        if self.completion.is_some() {
            self.completion_stale = true;
        }
        if self.completion_query.is_some() {
            self.completion_loading = true;
            self.completion_empty = false;
        }
        self.completion_due_ms = Some(now_ms.saturating_add(COMPLETION_DEBOUNCE_MS));
    }

    /// Drops the open menu after an input edit (the next tick re-arms).
    pub fn invalidate_completion(&mut self) {
        self.completion = None;
        self.completion_query = None;
        self.completion_stale = false;
        self.completion_loading = false;
        self.completion_empty = false;
        self.completion_due_ms = None;
    }

    /// Marks one tool card settled (the first matching card in call order).
    fn settle_tool(&mut self, call_id: &str, text: &str, error: bool, at_ms: i64) {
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

    /// The elapsed duration of the active activity-row state (compaction
    /// takes precedence over a running turn, matching the renderer). `Some(0)`
    /// while active without a recorded start instant so the row always shows
    /// a duration.
    #[must_use]
    pub fn activity_elapsed_ms(&self, now_ms: i64) -> Option<u64> {
        let started = if self.compacting {
            Some(self.compact_started_ms.unwrap_or(now_ms))
        } else if self.running {
            Some(self.turn_started_ms.unwrap_or(now_ms))
        } else {
            None
        }?;
        Some(u64::try_from(now_ms.saturating_sub(started).max(0)).unwrap_or(u64::MAX))
    }

    /// Sets a transient toast shown for [`TOAST_DURATION_MS`] from `now_ms`.
    pub fn set_toast(&mut self, message: impl Into<String>, now_ms: i64) {
        self.toast = Some((message.into(), now_ms.saturating_add(TOAST_DURATION_MS)));
    }

    /// Whether a toast is still visible at `now_ms`.
    #[must_use]
    pub fn toast_text(&self, now_ms: i64) -> Option<&str> {
        self.toast
            .as_ref()
            .filter(|(_, expires)| now_ms < *expires)
            .map(|(message, _)| message.as_str())
    }

    /// Records one `agent/status` flip.
    pub fn apply_status(&mut self, status: &str) {
        self.running = status == "running";
        if !self.running {
            self.finish_stream();
        }
    }

    /// Drops the live stream buffer (settlement or turn end).
    pub fn finish_stream(&mut self) {
        self.stream = None;
    }

    /// The latest submitted plan in this session's timeline: the newest
    /// `exit_plan_mode` tool card whose arguments carry a non-empty
    /// Markdown `plan` with a level-one heading (the dsh `submittedPlan`
    /// projection).
    #[must_use]
    pub fn latest_plan(&self) -> Option<PlanPreview> {
        for block in self.blocks.iter().rev() {
            let Block::Tool(card) = block else {
                continue;
            };
            if card.name != "exit_plan_mode" {
                continue;
            }
            let Ok(arguments) = serde_json::from_str::<Value>(&card.arguments) else {
                continue;
            };
            let Some(markdown) = arguments
                .get("plan")
                .and_then(Value::as_str)
                .filter(|plan| !plan.trim().is_empty())
            else {
                continue;
            };
            let title = markdown.lines().find_map(|line| {
                let trimmed = line.trim_start();
                let rest = trimmed.strip_prefix('#')?;
                if rest.starts_with('#') {
                    return None;
                }
                let title = rest.trim_start();
                (!title.is_empty()).then(|| title.to_owned())
            });
            let Some(title) = title else {
                continue;
            };
            return Some(PlanPreview {
                title,
                markdown: markdown.to_owned(),
                scroll: 0,
            });
        }
        None
    }

    /// Scrolls the open plan preview by `delta` rows (saturating).
    pub fn scroll_plan_preview(&mut self, delta: i32) {
        let Some(preview) = self.plan_preview.as_mut() else {
            return;
        };
        let next = i32::from(preview.scroll).saturating_add(delta).max(0);
        preview.scroll = u16::try_from(next).unwrap_or(u16::MAX);
    }

    /// Adds one notice.
    pub fn notice(&mut self, text: impl Into<String>, level: Level) {
        self.blocks.push(Block::Notice(Notice {
            text: text.into(),
            level,
        }));
        self.scroll_to_bottom_if_following();
        self.mark_blocks_dirty();
    }

    /// Opens a picker overlay and retires the completion menu (the menu
    /// was a consequence of the editor text the command just consumed).
    pub fn open_picker(&mut self, picker: Picker) {
        self.completion = None;
        self.completion_query = None;
        self.completion_stale = false;
        self.completion_loading = false;
        self.completion_empty = false;
        self.completion_due_ms = None;
        self.picker = Some(picker);
        self.picker_hover = None;
    }

    /// Closes the open picker, if any.
    pub fn close_picker(&mut self) {
        self.picker = None;
        self.picker_hover = None;
    }

    /// Adds one steer notice (the dsh `Steer: {instruction}` row).
    pub fn steer(&mut self, text: impl Into<String>) {
        self.blocks.push(Block::Steer(text.into()));
        self.scroll_to_bottom_if_following();
        self.mark_blocks_dirty();
    }

    /// Records one `agent/error` message.
    pub fn apply_error(&mut self, message: impl Into<String>) {
        let message = message.into();
        self.failure = Some(message.clone());
        self.notice(message, Level::Error);
    }

    /// Queues one locally submitted prompt (steer mode, the legacy helper).
    pub fn enqueue(&mut self, id: &str, text: &str) {
        self.enqueue_with_mode(id, text, QueueMode::Steer);
    }

    /// Queues one locally submitted prompt with its full text and mode.
    pub fn enqueue_with_mode(&mut self, id: &str, text: &str, mode: QueueMode) {
        self.queue.push(QueuedPrompt {
            id: id.to_owned(),
            text: text.lines().next().unwrap_or("").to_owned(),
            full_text: text.to_owned(),
            mode,
            claimed: false,
        });
    }

    /// The live assistant text (the streaming render source).
    #[must_use]
    pub fn stream_text(&self) -> Option<&str> {
        self.stream
            .as_ref()
            .map(|stream| stream.text.as_str())
            .filter(|text| !text.is_empty())
    }

    /// The live reasoning text.
    #[must_use]
    pub fn stream_reasoning(&self) -> Option<&str> {
        self.stream
            .as_ref()
            .map(|stream| stream.reasoning.as_str())
            .filter(|text| !text.is_empty())
    }

    /// Whether one workflow run id was recorded in this session's durable log.
    #[must_use]
    pub fn owns_workflow_run(&self, id: &str) -> bool {
        self.workflow_owned.contains(id)
    }

    fn apply_workflow_record_start(&mut self, data: &serde_json::Map<String, Value>, at_ms: i64) {
        let Some(id) = data.get("runId").and_then(Value::as_str) else {
            return;
        };
        self.workflow_owned.insert(id.to_owned());
        let name = data
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .unwrap_or(id);
        let run = self.ensure_workflow_run(id, name, at_ms);
        if !name.is_empty() {
            name.clone_into(&mut run.name);
        }
        if run.status == "unknown" {
            "running".clone_into(&mut run.status);
        }
    }

    fn apply_workflow_record_end(&mut self, data: &serde_json::Map<String, Value>, at_ms: i64) {
        let Some(id) = data.get("runId").and_then(Value::as_str) else {
            return;
        };
        self.workflow_owned.insert(id.to_owned());
        let status = match data.get("stopReason").and_then(Value::as_str) {
            Some("completed") => "completed",
            Some("cancelled") => "cancelled",
            _ => "failed",
        };
        let run = self.ensure_workflow_run(id, id, at_ms);
        status.clone_into(&mut run.status);
        run.ended_ms = Some(at_ms);
        run.agents_running = 0;
    }

    fn apply_workflow_record_agent_start(
        &mut self,
        data: &serde_json::Map<String, Value>,
        at_ms: i64,
    ) {
        let Some(id) = data.get("runId").and_then(Value::as_str) else {
            return;
        };
        self.workflow_owned.insert(id.to_owned());
        let seq = data.get("seq").and_then(Value::as_u64);
        let label = data.get("label").and_then(Value::as_str).unwrap_or("agent");
        let run = self.ensure_workflow_run(id, id, at_ms);
        if let Some(seq) = seq
            && !run.agent_start_seqs.insert(seq)
        {
            return;
        }
        run.agents_started = run.agents_started.saturating_add(1);
        if seq.is_none_or(|seq| !run.agent_end_seqs.contains(&seq)) {
            run.agents_running = run.agents_running.saturating_add(1);
        }
        push_workflow_log(
            &mut run.log,
            format!("agent #{} {label} started", seq.unwrap_or(0)),
        );
    }

    fn apply_workflow_record_agent_end(
        &mut self,
        data: &serde_json::Map<String, Value>,
        at_ms: i64,
    ) {
        let Some(id) = data.get("runId").and_then(Value::as_str) else {
            return;
        };
        self.workflow_owned.insert(id.to_owned());
        let seq = data.get("seq").and_then(Value::as_u64);
        let outcome = data
            .get("outcome")
            .and_then(Value::as_str)
            .unwrap_or("completed");
        let run = self.ensure_workflow_run(id, id, at_ms);
        if let Some(seq) = seq
            && !run.agent_end_seqs.insert(seq)
        {
            return;
        }
        if seq.is_some_and(|seq| run.agent_start_seqs.contains(&seq)) {
            run.agents_running = run.agents_running.saturating_sub(1);
        }
        match outcome {
            "completed" => run.agents_done = run.agents_done.saturating_add(1),
            "failed" => run.agents_failed = run.agents_failed.saturating_add(1),
            _ => {}
        }
        push_workflow_log(
            &mut run.log,
            format!("agent #{} {outcome}", seq.unwrap_or(0)),
        );
    }

    /// Folds one kernel `workflow/*` event into the `/workflows` run list.
    #[expect(
        clippy::too_many_lines,
        reason = "one ordered match covers the six workflow event shapes"
    )]
    pub fn apply_workflow_event(&mut self, type_name: &str, payload: &Value, now_ms: i64) {
        let info = if type_name == "workflow/start" {
            payload
        } else {
            payload.get("info").unwrap_or(&Value::Null)
        };
        let Some(id) = info.get("id").and_then(Value::as_str) else {
            return;
        };
        let meta = info.get("meta").and_then(Value::as_object);
        let name = meta
            .and_then(|meta| meta.get("name"))
            .and_then(Value::as_str)
            .unwrap_or(id)
            .to_owned();
        match type_name {
            "workflow/start" => {
                if let Some(run) = self.workflows.iter_mut().find(|run| run.id == id) {
                    run.name = name;
                    if run.status == "unknown" {
                        "running".clone_into(&mut run.status);
                    }
                } else {
                    self.workflows.push(WorkflowRun {
                        id: id.to_owned(),
                        name,
                        status: "running".to_owned(),
                        started_ms: now_ms,
                        ended_ms: None,
                        phase_index: None,
                        phase_total: meta
                            .and_then(|meta| meta.get("phases"))
                            .and_then(Value::as_array)
                            .map(|phases| u64::try_from(phases.len()).unwrap_or(u64::MAX)),
                        phase_title: None,
                        agents_started: 0,
                        agents_done: 0,
                        agents_failed: 0,
                        agents_running: 0,
                        error: None,
                        log: Vec::new(),
                        agent_start_seqs: HashSet::new(),
                        agent_end_seqs: HashSet::new(),
                    });
                }
            }
            "workflow/phase" => {
                let title = payload
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let phases = meta
                    .and_then(|meta| meta.get("phases"))
                    .and_then(Value::as_array);
                let total = phases.map(|phases| u64::try_from(phases.len()).unwrap_or(u64::MAX));
                let index = phases.and_then(|phases| {
                    phases
                        .iter()
                        .position(|phase| {
                            phase.get("title").and_then(Value::as_str) == Some(title.as_str())
                        })
                        .map(|index| u64::try_from(index + 1).unwrap_or(u64::MAX))
                });
                let run = self.ensure_workflow_run(id, &name, now_ms);
                run.phase_title = (!title.is_empty()).then_some(title.clone());
                run.phase_index = index;
                run.phase_total = total;
                if !title.is_empty() {
                    push_workflow_log(&mut run.log, format!("▸ {title}"));
                }
            }
            "workflow/log" => {
                if let Some(message) = payload.get("message").and_then(Value::as_str) {
                    let run = self.ensure_workflow_run(id, &name, now_ms);
                    for line in message.lines() {
                        push_workflow_log(&mut run.log, line.to_owned());
                    }
                }
            }
            "workflow/agent-start" => {
                if let Some(agent) = payload.get("agent") {
                    let seq = agent.get("seq").and_then(Value::as_u64);
                    let label = agent
                        .get("label")
                        .and_then(Value::as_str)
                        .unwrap_or("agent");
                    let run = self.ensure_workflow_run(id, &name, now_ms);
                    if let Some(seq) = seq
                        && !run.agent_start_seqs.insert(seq)
                    {
                        return;
                    }
                    run.agents_started = run.agents_started.saturating_add(1);
                    if seq.is_none_or(|seq| !run.agent_end_seqs.contains(&seq)) {
                        run.agents_running = run.agents_running.saturating_add(1);
                    }
                    push_workflow_log(
                        &mut run.log,
                        format!("agent #{} {label} started", seq.unwrap_or(0)),
                    );
                }
            }
            "workflow/agent-end" => {
                if let Some(agent) = payload.get("agent") {
                    let seq = agent.get("seq").and_then(Value::as_u64);
                    let label = agent
                        .get("label")
                        .and_then(Value::as_str)
                        .unwrap_or("agent");
                    let outcome = agent
                        .get("outcome")
                        .and_then(Value::as_str)
                        .unwrap_or("completed");
                    let run = self.ensure_workflow_run(id, &name, now_ms);
                    if let Some(seq) = seq
                        && !run.agent_end_seqs.insert(seq)
                    {
                        return;
                    }
                    if seq.is_some_and(|seq| run.agent_start_seqs.contains(&seq)) {
                        run.agents_running = run.agents_running.saturating_sub(1);
                    }
                    match outcome {
                        "completed" => run.agents_done = run.agents_done.saturating_add(1),
                        "failed" => run.agents_failed = run.agents_failed.saturating_add(1),
                        _ => {}
                    }
                    push_workflow_log(
                        &mut run.log,
                        format!("agent #{} {label} {outcome}", seq.unwrap_or(0)),
                    );
                }
            }
            "workflow/end" => {
                let result = payload.get("result").cloned().unwrap_or(Value::Null);
                let stop = result
                    .get("stopReason")
                    .and_then(Value::as_str)
                    .unwrap_or("completed");
                let status = match stop {
                    "completed" => "completed",
                    "cancelled" => "cancelled",
                    _ => "failed",
                };
                let error = result
                    .get("error")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let started = result
                    .get("agentsStarted")
                    .and_then(Value::as_u64)
                    .and_then(|count| u32::try_from(count).ok());
                let run = self.ensure_workflow_run(id, &name, now_ms);
                status.clone_into(&mut run.status);
                run.ended_ms = Some(now_ms);
                run.agents_running = 0;
                if let Some(started) = started {
                    run.agents_started = started;
                }
                run.error = error;
            }
            _ => {}
        }
    }

    fn ensure_workflow_run(&mut self, id: &str, name: &str, now_ms: i64) -> &mut WorkflowRun {
        if let Some(index) = self.workflows.iter().position(|run| run.id == id) {
            return &mut self.workflows[index];
        }
        self.workflows.push(WorkflowRun {
            id: id.to_owned(),
            name: name.to_owned(),
            status: "running".to_owned(),
            started_ms: now_ms,
            ended_ms: None,
            phase_index: None,
            phase_total: None,
            phase_title: None,
            agents_started: 0,
            agents_done: 0,
            agents_failed: 0,
            agents_running: 0,
            error: None,
            log: Vec::new(),
            agent_start_seqs: HashSet::new(),
            agent_end_seqs: HashSet::new(),
        });
        self.workflows.last_mut().expect("the run was just pushed")
    }

    /// The workflow run indices in display order: running first by start
    /// order, terminal runs after by end time descending.
    #[must_use]
    pub fn workflow_sorted_indices(&self) -> Vec<usize> {
        let mut indices: Vec<usize> = (0..self.workflows.len()).collect();
        indices.sort_by(|&left, &right| {
            let left_run = &self.workflows[left];
            let right_run = &self.workflows[right];
            let left_live = left_run.status == "running";
            let right_live = right_run.status == "running";
            right_live
                .cmp(&left_live)
                .then_with(|| {
                    if left_live {
                        left_run.started_ms.cmp(&right_run.started_ms)
                    } else {
                        right_run
                            .ended_ms
                            .unwrap_or(i64::MIN)
                            .cmp(&left_run.ended_ms.unwrap_or(i64::MIN))
                    }
                })
                .then_with(|| left.cmp(&right))
        });
        indices
    }

    /// Advances the running clocks: an unresolved card on a running agent
    /// flips from queued to running on the first tick that observes it.
    pub fn tick(&mut self, now_ms: i64) -> bool {
        if !self.running {
            return false;
        }
        let mut changed = false;
        for block in &mut self.blocks {
            if let Block::Tool(card) = block
                && card.finished_ms.is_none()
                && card.started_ms.is_none()
            {
                card.started_ms = Some(now_ms);
                changed = true;
            }
        }
        if changed {
            self.mark_blocks_dirty();
        }
        changed
    }

    /// Accumulates one call's usage into the session totals, the running
    /// turn's output count, and the prompt-side context footprint (the
    /// closest observable context usage).
    fn apply_usage(&mut self, usage: &fr_wire::call_config::TokenUsage) {
        self.usage_in = self.usage_in.saturating_add(usage.input_tokens);
        self.usage_out = self.usage_out.saturating_add(usage.output_tokens);
        self.turn_out = self.turn_out.saturating_add(usage.output_tokens);
        let cache_read = usage.cache_read_tokens.unwrap_or(0);
        let cache_write = usage.cache_write_tokens.unwrap_or(0);
        self.usage_cache_read = self.usage_cache_read.saturating_add(cache_read);
        self.usage_cache_write = self.usage_cache_write.saturating_add(cache_write);
        self.ctx_used = usage
            .input_tokens
            .saturating_add(cache_read)
            .saturating_add(cache_write);
    }

    /// Settles the running turn's output-token rate at its end.
    #[expect(
        clippy::cast_precision_loss,
        reason = "token counts and millisecond spans observable here are far below \
                  2^52; the f64 division mirrors the display arithmetic"
    )]
    fn end_turn(&mut self, ended_ms: i64) {
        if let Some(started) = self.turn_started_ms {
            let elapsed_ms = ended_ms.saturating_sub(started).max(1);
            self.last_tok_per_sec = Some(self.turn_out as f64 / (elapsed_ms as f64 / 1000.0));
        }
        self.turn_started_ms = None;
        self.turn_out = 0;
    }

    /// The context-window percentage, when both the usage and the
    /// route's declared window are known; a route without a declared
    /// window hides the segment rather than rendering a fabricated
    /// default.
    #[expect(
        clippy::cast_precision_loss,
        reason = "context windows are far below 2^52 tokens; the f64 ratio \
                  only feeds the display formatter"
    )]
    #[must_use]
    pub fn context_percent(&self) -> Option<f64> {
        let used = self.context_used_tokens()?;
        if self.ctx_window == 0 || used == 0 {
            return None;
        }
        Some(100.0 * used as f64 / self.ctx_window as f64)
    }

    /// The footer's context numerator: the token-meter measurement when
    /// available, else the `contextPressure` projection, else the provider
    /// prompt-side usage fallback.
    #[must_use]
    pub fn context_used_tokens(&self) -> Option<u64> {
        self.ctx_measured
            .or(self.ctx_projected)
            .or(self.ctx_pressure)
            .or_else(|| (self.ctx_used != 0).then_some(self.ctx_used))
    }

    /// The steady-state prompt-cache hit percentage (cached reads over
    /// cached plus uncached input); `None` before any usage lands.
    #[expect(
        clippy::cast_precision_loss,
        reason = "token counts are far below 2^52; the f64 ratio only feeds \
                  the display formatter"
    )]
    #[must_use]
    pub fn cache_hit_percent(&self) -> Option<f64> {
        let denominator = self.usage_cache_read.saturating_add(self.usage_in);
        if denominator == 0 {
            return None;
        }
        Some(100.0 * self.usage_cache_read as f64 / denominator as f64)
    }

    /// The output-token rate: live while a turn runs (the running turn's
    /// tokens over its elapsed time), the settled figure afterwards.
    #[expect(
        clippy::cast_precision_loss,
        reason = "token counts and millisecond spans observable here are far \
                  below 2^52; the f64 division mirrors the display arithmetic"
    )]
    #[must_use]
    pub fn tok_per_sec(&self, now_ms: i64) -> Option<f64> {
        if self.running {
            let started = self.turn_started_ms?;
            let elapsed_ms = now_ms.saturating_sub(started).max(1);
            return Some(self.turn_out as f64 / (elapsed_ms as f64 / 1000.0));
        }
        self.last_tok_per_sec
    }

    /// Records one `subagent/start` edge for a child this session owns:
    /// the fixed card row appears (dsh lifecycle edges; the tool call's
    /// lifetime ends at activation, so it can never anchor the row).
    pub fn apply_subagent_start(&mut self, payload: &Value) {
        let Some(id) = payload
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        else {
            return;
        };
        self.cleared_subagents.remove(id);
        // Only this session's direct children belong on its card; the
        // bus also carries grandchildren's edges.
        if payload.get("parent").and_then(Value::as_str) != Some(self.session_id.as_str()) {
            return;
        }
        let catalog = self.subagents.iter().find(|row| row.id == id);
        let label = catalog
            .and_then(|row| row.label.clone())
            .unwrap_or_default();
        let task = self.delegation_task(&label).unwrap_or_default();
        let started_ms = catalog
            .map(|row| row.created_at)
            .filter(|created| *created > 0)
            .map_or(0, |created| i64::try_from(created).unwrap_or(0));
        let row = DelegationRow {
            id: id.to_owned(),
            label,
            task,
            started_ms,
        };
        match self.delegations.iter_mut().find(|entry| entry.id == id) {
            Some(existing) => *existing = row,
            None => self.delegations.push(row),
        }
        let progress = self.subagent_progress.entry(id.to_owned()).or_default();
        "starting".clone_into(&mut progress.activity);
        if started_ms > 0 {
            progress.updated_ms = started_ms;
        }
        let root = self.session_id.clone();
        let lineage = self.subagent_lineage.entry(id.to_owned()).or_default();
        lineage.parent.get_or_insert(root);
        if lineage.depth == 0 {
            lineage.depth = 1;
        }
        "running".clone_into(&mut lineage.status);
        lineage.detail = None;
    }

    /// Retires one `subagent/end` edge's row.
    pub fn apply_subagent_end(&mut self, payload: &Value) {
        let Some(id) = payload.get("id").and_then(Value::as_str) else {
            return;
        };
        self.delegations.retain(|row| row.id != id);
        let reason = payload
            .get("stopReason")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if let Some(progress) = self.subagent_progress.get_mut(id) {
            progress.activity = reason.as_deref().map_or_else(
                || "finished".to_owned(),
                |reason| format!("finished: {}", truncate_activity(reason, 24)),
            );
        }
        let status = match reason.as_deref().unwrap_or("completed") {
            "completed" => "done",
            "aborted" | "cancelled" | "canceled" | "interrupted" => "stopped",
            // error/failed/max-tokens/refusal and unknown spellings never
            // render as a successful completion.
            _ => "failed",
        };
        let lineage = self.subagent_lineage.entry(id.to_owned()).or_default();
        status.clone_into(&mut lineage.status);
        lineage.detail = reason;
    }

    /// Applies one `listDescendants` entry list, merging nested children and
    /// refreshing their tree status/parent links.
    #[expect(
        clippy::too_many_lines,
        reason = "the flat descendants merge, terminal-status preservation and tree reorder stay one ordered pass"
    )]
    pub fn apply_descendant_rows(&mut self, entries: &[Value]) -> bool {
        let mut changed = false;
        let root = self.session_id.clone();
        for entry in entries {
            let Some(id) = entry.get("id").and_then(Value::as_str) else {
                continue;
            };
            if self.cleared_subagents.contains(id) {
                continue;
            }
            let kind = entry.get("kind").and_then(Value::as_str).unwrap_or("child");
            let parent = entry
                .get("parent")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| {
                    self.subagent_lineage
                        .get(id)
                        .and_then(|row| row.parent.clone())
                })
                .or_else(|| (id != root).then(|| root.clone()));
            let depth = entry
                .get("depth")
                .and_then(Value::as_u64)
                .and_then(|value| usize::try_from(value).ok())
                .unwrap_or_else(|| {
                    if parent.as_deref() == Some(root.as_str()) {
                        1
                    } else {
                        2
                    }
                });
            let (status, detail, label) = if kind == "diagnostic" {
                let reason = entry
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("unavailable");
                (
                    "failed".to_owned(),
                    Some(reason.to_owned()),
                    Some(format!("{id} ({reason})")),
                )
            } else {
                let catalog = entry
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("inactive");
                let existing = self.subagent_lineage.get(id);
                // The catalog only knows running/inactive; preserve the
                // terminal lifecycle state and stop detail set by events.
                let (status, detail) = if catalog == "running" {
                    ("running".to_owned(), None)
                } else if let Some(lineage) = existing
                    && matches!(lineage.status.as_str(), "done" | "failed" | "stopped")
                {
                    (lineage.status.clone(), lineage.detail.clone())
                } else {
                    (catalog.to_owned(), None)
                };
                (
                    status,
                    detail,
                    entry
                        .get("label")
                        .and_then(Value::as_str)
                        .filter(|label| !label.is_empty())
                        .map(str::to_owned),
                )
            };
            if let Some(row) = self.subagents.iter_mut().find(|row| row.id == id) {
                if let Some(label) = label
                    && row.label.as_deref() != Some(label.as_str())
                {
                    row.label = Some(label);
                    changed = true;
                }
                if kind == "diagnostic" && row.mode != "diagnostic" {
                    "diagnostic".clone_into(&mut row.mode);
                    changed = true;
                }
            } else {
                self.subagents.push(SubagentRow {
                    id: id.to_owned(),
                    label,
                    mode: if kind == "diagnostic" {
                        "diagnostic".to_owned()
                    } else {
                        "nested".to_owned()
                    },
                    created_at: 0,
                });
                changed = true;
            }
            let lineage = self.subagent_lineage.entry(id.to_owned()).or_default();
            if lineage.parent != parent
                || lineage.depth != depth
                || lineage.status != status
                || lineage.detail != detail
            {
                lineage.parent = parent;
                lineage.depth = depth;
                lineage.status = status;
                lineage.detail = detail;
                changed = true;
            }
        }
        if changed {
            self.reorder_subagents();
            self.subagent_selected = self
                .subagent_selected
                .min(self.subagents.len().saturating_sub(1));
        }
        changed
    }

    fn reorder_subagents(&mut self) {
        fn visit(
            parent: &str,
            by_parent: &mut HashMap<Option<String>, Vec<SubagentRow>>,
            ordered: &mut Vec<SubagentRow>,
            visited: &mut std::collections::HashSet<String>,
        ) {
            if let Some(children) = by_parent.remove(&Some(parent.to_owned())) {
                for child in children {
                    if visited.insert(child.id.clone()) {
                        let id = child.id.clone();
                        ordered.push(child);
                        visit(&id, by_parent, ordered, visited);
                    }
                }
            }
        }
        let root = self.session_id.clone();
        let rows = std::mem::take(&mut self.subagents);
        let mut by_parent: HashMap<Option<String>, Vec<SubagentRow>> = HashMap::new();
        for row in rows {
            let parent = self
                .subagent_lineage
                .get(&row.id)
                .and_then(|lineage| lineage.parent.clone());
            by_parent.entry(parent).or_default().push(row);
        }
        let mut ordered = Vec::new();
        let mut visited = std::collections::HashSet::new();
        visit(&root, &mut by_parent, &mut ordered, &mut visited);
        let mut remaining: Vec<SubagentRow> = by_parent
            .into_values()
            .flatten()
            .filter(|row| visited.insert(row.id.clone()))
            .collect();
        ordered.append(&mut remaining);
        self.subagents = ordered;
    }

    /// The lineage metadata for one subagent row.
    #[must_use]
    pub fn subagent_lineage(&self, id: &str) -> Option<&SubagentLineage> {
        self.subagent_lineage.get(id)
    }

    /// The effective lifecycle word for one subagent row.
    #[must_use]
    pub fn subagent_effective_status(&self, id: &str) -> String {
        if self.delegations.iter().any(|row| row.id == id) {
            return "running".to_owned();
        }
        self.subagent_lineage
            .get(id)
            .map(|lineage| lineage.status.clone())
            .filter(|status| !status.is_empty())
            .unwrap_or_else(|| "inactive".to_owned())
    }

    /// Whether one subagent is currently running.
    #[must_use]
    pub fn subagent_is_running(&self, id: &str) -> bool {
        self.subagent_effective_status(id) == "running"
    }

    /// The start timestamp for elapsed display, when known.
    #[must_use]
    pub fn subagent_started_ms(&self, id: &str) -> i64 {
        if let Some(delegation) = self.delegations.iter().find(|row| row.id == id)
            && delegation.started_ms > 0
        {
            return delegation.started_ms;
        }
        self.subagents
            .iter()
            .find(|row| row.id == id)
            .filter(|row| row.created_at > 0)
            .and_then(|row| i64::try_from(row.created_at).ok())
            .unwrap_or(0)
    }

    /// Number of descendants below one subagent row.
    #[must_use]
    pub fn subagent_descendant_count(&self, id: &str) -> usize {
        let mut count = 0_usize;
        let mut stack: Vec<String> = self
            .subagent_lineage
            .iter()
            .filter(|(_, lineage)| lineage.parent.as_deref() == Some(id))
            .map(|(child, _)| child.clone())
            .collect();
        let mut seen = std::collections::HashSet::new();
        while let Some(child) = stack.pop() {
            if !seen.insert(child.clone()) {
                continue;
            }
            count += 1;
            stack.extend(
                self.subagent_lineage
                    .iter()
                    .filter(|(_, lineage)| lineage.parent.as_deref() == Some(child.as_str()))
                    .map(|(next, _)| next.clone()),
            );
        }
        count
    }

    /// All descendant ids below one subagent row.
    fn subagent_descendant_ids(&self, id: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut stack: Vec<String> = self
            .subagent_lineage
            .iter()
            .filter(|(_, lineage)| lineage.parent.as_deref() == Some(id))
            .map(|(child, _)| child.clone())
            .collect();
        let mut seen = std::collections::HashSet::new();
        while let Some(child) = stack.pop() {
            if !seen.insert(child.clone()) {
                continue;
            }
            out.push(child.clone());
            stack.extend(
                self.subagent_lineage
                    .iter()
                    .filter(|(_, lineage)| lineage.parent.as_deref() == Some(child.as_str()))
                    .map(|(next, _)| next.clone()),
            );
        }
        out
    }

    /// Removes one finished subagent row (with a finished subtree); returns
    /// false while it or any descendant is still running.
    pub fn clear_finished_subagent(&mut self, id: &str) -> bool {
        if self.subagent_is_running(id) {
            return false;
        }
        let descendants = self.subagent_descendant_ids(id);
        if descendants
            .iter()
            .any(|child| self.subagent_is_running(child))
        {
            return false;
        }
        self.subagents
            .retain(|row| row.id != id && !descendants.contains(&row.id));
        self.subagent_lineage.remove(id);
        self.cleared_subagents.insert(id.to_owned());
        for child in descendants {
            self.subagent_lineage.remove(&child);
            self.cleared_subagents.insert(child);
        }
        self.subagent_selected = self
            .subagent_selected
            .min(self.subagents.len().saturating_sub(1));
        true
    }

    /// Removes all finished subagent rows (whole finished subtrees).
    pub fn clear_finished_subagents(&mut self) {
        loop {
            let before = self.subagents.len();
            let ids: Vec<String> = self.subagents.iter().map(|row| row.id.clone()).collect();
            for id in ids {
                let _ = self.clear_finished_subagent(&id);
            }
            if self.subagents.len() == before {
                break;
            }
        }
        self.subagent_selected = self
            .subagent_selected
            .min(self.subagents.len().saturating_sub(1));
    }

    /// The display label for one subagent (label, else short id).
    #[must_use]
    pub fn subagent_display_name(&self, id: &str) -> String {
        self.subagents
            .iter()
            .find(|row| row.id == id)
            .and_then(|row| row.label.clone())
            .filter(|label| !label.is_empty())
            .unwrap_or_else(|| id.to_owned())
    }

    /// The live progress record for one child session, when any event has
    /// been observed for it.
    #[must_use]
    pub fn subagent_progress(&self, id: &str) -> Option<&SubagentProgress> {
        self.subagent_progress.get(id)
    }

    /// The live progress record for one subagent tool card, joined through
    /// the activation result text (`started subagent <id>`) or JSON value.
    #[must_use]
    pub fn subagent_progress_for_card(&self, card: &ToolCard) -> Option<&SubagentProgress> {
        if !matches!(card.name.as_str(), "subagent" | "subagent_fork") {
            return None;
        }
        let id = subagent_id_in_result(card.result.as_deref()?)?;
        self.subagent_progress.get(&id)
    }

    /// Folds one event emitted by a known child session into that child's
    /// progress record. Foreign sessions are ignored so another window's
    /// stream can never leak into this parent's panel.
    pub fn apply_child_event(&mut self, session_id: &str, event: &SessionEvent) {
        let known = self.subagents.iter().any(|row| row.id == session_id)
            || self.delegations.iter().any(|row| row.id == session_id);
        if !known {
            return;
        }
        let progress = self
            .subagent_progress
            .entry(session_id.to_owned())
            .or_default();
        match &event.data {
            SessionEventData::TurnStart(_) => {
                progress.turns = progress.turns.saturating_add(1);
                "running".clone_into(&mut progress.activity);
                progress.updated_ms = event.time;
            }
            SessionEventData::UserMessage(message) => {
                let text = message_text(message);
                if !text.trim().is_empty() {
                    progress.activity = format!("prompt: {}", truncate_activity(&text, 40));
                    progress.updated_ms = event.time;
                }
            }
            SessionEventData::AssistantMessage(data) => {
                if let Some(usage) = &data.usage {
                    progress.input_tokens =
                        progress.input_tokens.saturating_add(usage.input_tokens);
                    progress.output_tokens =
                        progress.output_tokens.saturating_add(usage.output_tokens);
                    progress.cache_read_tokens = progress
                        .cache_read_tokens
                        .saturating_add(usage.cache_read_tokens.unwrap_or(0));
                    progress.cache_write_tokens = progress
                        .cache_write_tokens
                        .saturating_add(usage.cache_write_tokens.unwrap_or(0));
                }
                let text = assistant_visible_text(&data.message);
                let reasoning = assistant_visible_reasoning(&data.message);
                progress.activity = if !text.trim().is_empty() {
                    format!("assistant: {}", truncate_activity(&text, 40))
                } else if !reasoning.trim().is_empty() {
                    "thinking".to_owned()
                } else {
                    "assistant".to_owned()
                };
                progress.updated_ms = event.time;
            }
            SessionEventData::ToolCall(call) => {
                progress.activity = child_tool_activity(&call.name, &call.arguments);
                progress.updated_ms = event.time;
            }
            SessionEventData::ToolResult(data) => {
                progress.activity = if data.error.is_some() {
                    "tool error".to_owned()
                } else {
                    "tool result".to_owned()
                };
                progress.updated_ms = event.time;
            }
            SessionEventData::TurnEnd(_) => {
                "idle".clone_into(&mut progress.activity);
                progress.updated_ms = event.time;
            }
            SessionEventData::Unknown(unknown) if unknown.type_name == "compaction/start" => {
                "compacting".clone_into(&mut progress.activity);
                progress.updated_ms = event.time;
            }
            SessionEventData::Unknown(unknown) if unknown.type_name == "compaction/end" => {
                "idle".clone_into(&mut progress.activity);
                progress.updated_ms = event.time;
            }
            _ => {}
        }
    }

    /// The `subagent/start` payload's prompt join: the delegation tool
    /// call whose model-written description names this child (catalog
    /// labels and tool descriptions are the same model output). The
    /// prompt is optional — a resumed catalog may have no tool card.
    fn delegation_task(&self, label: &str) -> Option<String> {
        self.blocks.iter().rev().find_map(|block| {
            let Block::Tool(card) = block else {
                return None;
            };
            if !matches!(card.name.as_str(), "subagent" | "subagent_fork") {
                return None;
            }
            let arguments: Value = serde_json::from_str(&card.arguments).ok()?;
            if arguments.get("description").and_then(Value::as_str)? != label {
                return None;
            }
            arguments
                .get("prompt")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
    }

    /// The running delegation rows, newest first — the fixed subagent
    /// card's row set.
    #[must_use]
    pub fn running_delegations(&self) -> Vec<DelegationRow> {
        self.delegations.iter().rev().cloned().collect()
    }

    /// The current tool-card state for rendering.
    #[must_use]
    pub fn tool_status(&self, card: &ToolCard, now_ms: i64) -> ToolStatus {
        if let Some(error) = card.error {
            let started = card.started_ms.unwrap_or(card.created_ms);
            let elapsed =
                u64::try_from(card.finished_ms.unwrap_or(now_ms) - started).unwrap_or_default();
            return if error {
                ToolStatus::Err(elapsed)
            } else {
                ToolStatus::Ok(elapsed)
            };
        }
        if card.started_ms.is_some() {
            ToolStatus::Running
        } else {
            ToolStatus::Queued
        }
    }

    /// Scrolls by a delta, pausing auto-follow when leaving the bottom.
    pub fn scroll_by(&mut self, delta: i32) {
        if self.selection.is_some_and(|selection| !selection.dragging) {
            self.selection = None;
            self.selection_armed = None;
        }
        let next = i64::try_from(self.scroll)
            .unwrap_or(i64::MAX)
            .saturating_add(i64::from(delta))
            .max(0);
        self.scroll = usize::try_from(next)
            .unwrap_or(usize::MAX)
            .min(self.max_scroll);
        self.follow = self.scroll >= self.max_scroll;
    }

    /// Toggles one timeline block's expanded state (a pointer click or a
    /// per-block key action). Non-expandable blocks are ignored.
    pub fn toggle_timeline_block(&mut self, block_index: usize) {
        let Some(block) = self.blocks.get_mut(block_index) else {
            return;
        };
        match block {
            Block::Tool(card) => card.expanded = !card.expanded,
            Block::Context(card) => card.expanded = !card.expanded,
            Block::TaskNotification(notice) => notice.expanded = !notice.expanded,
            Block::Reasoning(_) => {
                let current = self
                    .reasoning_overrides
                    .get(&block_index)
                    .copied()
                    .unwrap_or(self.show_reasoning);
                self.reasoning_overrides.insert(block_index, !current);
                self.timeline_cache.valid = false;
            }
            _ => return,
        }
        self.mark_blocks_dirty();
    }

    /// The global Ctrl+O toggle over Tool/Context cards: expands every card
    /// when any is collapsed, otherwise collapses every card. When the
    /// timeline has no cards it falls back to toggling the latest Reasoning
    /// block (the previous single-card behaviour). Returns the new expanded
    /// state for a toast when at least one card existed.
    pub fn toggle_tool_cards(&mut self) -> Option<bool> {
        let mut found = false;
        let mut any_collapsed = false;
        for block in &self.blocks {
            match block {
                Block::Tool(card) => {
                    found = true;
                    any_collapsed |= !card.expanded;
                }
                Block::Context(card) => {
                    found = true;
                    any_collapsed |= !card.expanded;
                }
                Block::TaskNotification(notice) => {
                    found = true;
                    any_collapsed |= !notice.expanded;
                }
                _ => {}
            }
        }
        if !found {
            if let Some(index) = self
                .blocks
                .iter()
                .rposition(|block| matches!(block, Block::Reasoning(_)))
            {
                self.toggle_timeline_block(index);
            }
            return None;
        }
        let expand = any_collapsed;
        for block in &mut self.blocks {
            match block {
                Block::Tool(card) => card.expanded = expand,
                Block::Context(card) => card.expanded = expand,
                Block::TaskNotification(notice) => notice.expanded = expand,
                _ => {}
            }
        }
        self.mark_blocks_dirty();
        Some(expand)
    }

    /// The interactive TUI settings rows with their current values.
    #[must_use]
    pub fn setting_entries(&self) -> Vec<SettingEntry> {
        vec![
            SettingEntry {
                key: "theme",
                label: "Theme",
                value: match self.theme {
                    crate::theme::Theme::Auto => "auto",
                    crate::theme::Theme::Dark => "dark",
                    crate::theme::Theme::Light => "light",
                }
                .to_owned(),
                description: "Terminal palette: auto (system), dark, or light",
            },
            SettingEntry {
                key: "tui-mode",
                label: "TUI mode",
                value: self.tui_mode.clone(),
                description: "Presentation mode: fullscreen (alternate screen) or regular",
            },
            SettingEntry {
                key: "show-reasoning",
                label: "Show reasoning",
                value: self.show_reasoning.to_string(),
                description: "Render model reasoning blocks in the timeline",
            },
            SettingEntry {
                key: "editor-padding-x",
                label: "Editor padding",
                value: self.editor_padding_x.to_string(),
                description: "Horizontal padding inside the composer (0..=3)",
            },
            SettingEntry {
                key: "output-pad",
                label: "Output padding",
                value: self.output_pad.to_string(),
                description: "Horizontal transcript padding (0 or 1)",
            },
            SettingEntry {
                key: "show-hardware-cursor",
                label: "Hardware cursor",
                value: self.show_hardware_cursor.to_string(),
                description: "Use the terminal cursor instead of a drawn block cursor",
            },
            SettingEntry {
                key: "autocomplete-max-visible",
                label: "Completion rows",
                value: self.autocomplete_max_visible.to_string(),
                description: "Maximum visible autocomplete rows (3..=20)",
            },
        ]
    }

    /// The settings rows surviving the overlay's current search filter.
    #[must_use]
    pub fn filtered_settings(&self) -> Vec<SettingEntry> {
        let filter = self
            .settings
            .as_ref()
            .map_or("", |overlay| overlay.filter.trim())
            .to_lowercase();
        self.setting_entries()
            .into_iter()
            .filter(|entry| {
                filter.is_empty()
                    || entry.label.to_lowercase().contains(&filter)
                    || entry.key.to_lowercase().contains(&filter)
                    || entry.value.to_lowercase().contains(&filter)
                    || entry.description.to_lowercase().contains(&filter)
            })
            .collect()
    }

    /// Applies one setting value in memory (the palette update/persist is
    /// the loop's job). Returns the effective typed value (clamped).
    pub fn apply_setting(
        &mut self,
        key: &str,
        value: &serde_json::Value,
    ) -> Option<serde_json::Value> {
        match key {
            "theme" => {
                let name = value.as_str()?;
                self.theme = crate::theme::Theme::parse(Some(name));
                Some(serde_json::json!(self.theme.spelling()))
            }
            "tui-mode" => {
                let mode = value.as_str()?;
                let normalized = match mode {
                    "regular" => "regular",
                    "fullscreen" => "fullscreen",
                    _ => return None,
                };
                normalized.clone_into(&mut self.tui_mode);
                Some(serde_json::json!(self.tui_mode))
            }
            "show-reasoning" => {
                let enabled = value.as_bool()?;
                self.show_reasoning = enabled;
                Some(serde_json::json!(enabled))
            }
            "editor-padding-x" => {
                let pad = u16::try_from(value.as_u64()?).ok()?.min(3);
                self.editor_padding_x = pad;
                Some(serde_json::json!(pad))
            }
            "output-pad" => {
                let pad = u16::try_from(value.as_u64()?).ok()?.min(1);
                self.output_pad = pad;
                Some(serde_json::json!(pad))
            }
            "show-hardware-cursor" => {
                let enabled = value.as_bool()?;
                self.show_hardware_cursor = enabled;
                Some(serde_json::json!(enabled))
            }
            "autocomplete-max-visible" => {
                let rows = u16::try_from(value.as_u64()?).ok()?.clamp(3, 20);
                self.autocomplete_max_visible = rows;
                Some(serde_json::json!(rows))
            }
            _ => None,
        }
    }

    /// Whether screen selection is allowed in the current UI state (no modal
    /// or overlay owns the screen).
    #[must_use]
    pub const fn selection_allowed(&self) -> bool {
        self.plan_preview.is_none()
            && self.file_preview.is_none()
            && self.job_output.is_none()
            && self.subagent_preview.is_none()
            && self.info_panel.is_none()
            && self.terminal.is_none()
            && self.picker.is_none()
            && self.approval.is_none()
            && self.question.is_none()
            && self.secret_prompt.is_none()
            && self.subagent_prompt.is_none()
            && self.settings.is_none()
            && !self.help
            && self.search.is_none()
            && self.rename_prompt.is_none()
            && self.completion.is_none()
    }

    /// The text covered by the active screen selection, read from the last
    /// drawn frame's cell symbols (trailing blanks trimmed per row).
    #[must_use]
    pub fn selected_text(&self) -> Option<String> {
        let selection = self.selection?;
        let (start, end) = selection.ordered();
        let mut lines = Vec::new();
        for row_index in start.row..=end.row {
            let Some(row) = self.frame_rows.get(usize::from(row_index)) else {
                continue;
            };
            if row.is_empty() {
                continue;
            }
            let first_column = if row_index == start.row {
                usize::from(start.column)
            } else {
                0
            };
            let last_column = if row_index == end.row {
                usize::from(end.column)
            } else {
                row.len().saturating_sub(1)
            };
            if last_column < first_column {
                continue;
            }
            let mut line = String::new();
            for cell in row.iter().take(last_column + 1).skip(first_column) {
                line.push_str(cell);
            }
            lines.push(line.trim_end().to_owned());
        }
        let text = lines.join("\n");
        if text.trim().is_empty() {
            None
        } else {
            Some(text)
        }
    }

    /// The last rendered timeline viewport height in rows.
    #[must_use]
    pub const fn timeline_viewport_height(&self) -> u16 {
        self.frame.timeline.height
    }

    /// Drops a finished screen selection before a non-drag viewport jump.
    fn clear_finished_selection(&mut self) {
        if self.selection.is_some_and(|selection| !selection.dragging) {
            self.selection = None;
            self.selection_armed = None;
        }
    }

    /// Scrolls to the transcript top (pausing auto-follow).
    pub fn scroll_to_top(&mut self) {
        self.clear_finished_selection();
        self.scroll = 0;
        self.follow = false;
    }

    /// Scrolls to the transcript bottom and re-arms auto-follow.
    pub fn scroll_to_bottom(&mut self) {
        self.clear_finished_selection();
        self.scroll = self.max_scroll;
        self.follow = true;
    }

    /// Maps a scrollbar offset within `span` rows onto the scroll range.
    pub fn scroll_to_fraction(&mut self, offset: usize, span: usize) {
        self.clear_finished_selection();
        if span == 0 {
            self.scroll_to_bottom();
            return;
        }
        let target = offset.min(span).saturating_mul(self.max_scroll) / span;
        self.scroll = target.min(self.max_scroll);
        self.follow = self.scroll >= self.max_scroll;
    }

    /// Re-arms auto-follow at the bottom after a content change.
    const fn scroll_to_bottom_if_following(&mut self) {
        if self.follow {
            self.scroll = self.max_scroll;
        }
    }
}

/// Derives the active completion query from the buffer and caret.
fn current_completion_query(model: &Model) -> Option<CompletionQuery> {
    if let Some(query) = slash_query(&model.input) {
        let trimmed = model.input.trim_start();
        let start = model.input.len() - trimmed.len();
        return Some(CompletionQuery {
            kind: CompletionKind::Command,
            query,
            start,
            end: model.input.len(),
        });
    }
    if let Some(mention) = at_mention_at(&model.input, model.caret)
        && mention.looks_like_a_path()
    {
        return Some(CompletionQuery {
            kind: CompletionKind::File,
            query: mention.path.clone(),
            start: mention.start,
            end: mention.end,
        });
    }
    let (query, start, end) = crate::complete::path_token_at(&model.input, model.caret)?;
    Some(CompletionQuery {
        kind: CompletionKind::Path,
        query,
        start,
        end,
    })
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
            ContentBlock::Known(KnownContentBlock::Text { text }) => parts.push(text.clone()),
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
fn format_attachment_bytes(bytes: u64) -> String {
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
fn assistant_visible_text(message: &Message) -> String {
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
fn assistant_visible_reasoning(message: &Message) -> String {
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
enum UserSplit {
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
fn split_user_message(message: &Message) -> UserSplit {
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
pub(crate) fn direct_user_prompt(message: &Message) -> Option<String> {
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
fn is_session_reference_text(text: &str) -> bool {
    text.starts_with("<session_reference id=\"")
        && text.trim_end().ends_with("</session_reference>")
}

/// Parses `[status: <word>[, <detail>]]` out of one tool-jobs notice text.
fn parse_notice_status(text: &str) -> Option<(String, Option<String>)> {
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
fn task_notification_of(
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
fn source_label(source: &MessageSource) -> String {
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
fn foreign_source_label(raw: Option<&serde_json::Map<String, serde_json::Value>>) -> String {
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
fn raw_message_text(raw: &serde_json::Map<String, serde_json::Value>) -> String {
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

/// Appends one workflow log line, keeping the newest 500 lines.
fn push_workflow_log(log: &mut Vec<String>, line: String) {
    const MAX_WORKFLOW_LOG_LINES: usize = 500;
    if log.len() >= MAX_WORKFLOW_LOG_LINES {
        let drop_count = log.len() + 1 - MAX_WORKFLOW_LOG_LINES;
        log.drain(..drop_count);
    }
    log.push(line);
}

/// Collapses whitespace and bounds a child activity label to `max_chars`
/// characters (display truncation remains the renderer's job).
fn truncate_activity(text: &str, max_chars: usize) -> String {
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

/// Extracts the child session identity from a subagent activation result
/// (`started subagent <id>` or the structured `{kind, subagentId}` value).
fn subagent_id_in_result(result: &str) -> Option<String> {
    for line in result.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("started subagent ")
            && let Some(id) = rest.split_whitespace().next().filter(|id| !id.is_empty())
        {
            return Some(id.to_owned());
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let id = value
            .get("subagentId")
            .or_else(|| value.pointer("/value/subagentId"))
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty());
        if let Some(id) = id {
            return Some(id.to_owned());
        }
    }
    None
}

/// One concise activity label for a child tool call's arguments.
fn child_tool_activity(name: &str, arguments: &str) -> String {
    let parsed: Value = serde_json::from_str(arguments).unwrap_or(Value::Null);
    let key = match name {
        "bash" | "pwsh" => Some("command"),
        "read" | "read_image" | "write" | "edit" => Some("file_path"),
        "grep" | "glob" => Some("pattern"),
        _ => None,
    };
    let value = key
        .and_then(|key| parsed.get(key).and_then(Value::as_str))
        .or_else(|| parsed.get("path").and_then(Value::as_str))
        .or_else(|| {
            parsed
                .as_object()
                .and_then(|map| map.values().find_map(Value::as_str))
        });
    match value {
        Some(text) if !text.trim().is_empty() => {
            format!("{name}: {}", truncate_activity(text, 48))
        }
        _ => name.to_owned(),
    }
}

/// The call id of one tool result message's source, when present.
#[must_use]
pub fn tool_call_id_of(message: &Message) -> Option<&ToolCallId> {
    let Message::Known(message) = message else {
        return None;
    };
    match message.as_ref() {
        KnownMessage::Tool {
            source,
            tool_call_id,
            ..
        } => {
            let _ = source;
            Some(tool_call_id)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{Block, Model, ToolCard};
    use fr_wire::content::RawObject;
    use fr_wire::event::{SessionEvent, SessionEventData, ToolCallData, event_type};
    use fr_wire::ids::ToolCallId;
    use serde_json::json;

    fn event(seq: u64, data: SessionEventData) -> SessionEvent {
        SessionEvent {
            seq: fr_wire::ids::SessionSeq::new(seq).expect("seq in range"),
            time: i64::try_from(seq).unwrap_or(0),
            data,
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        }
    }

    /// One durable `agent/inbox/spliced` event over its wire payload.
    fn spliced(seq: u64, data: &serde_json::Value) -> SessionEvent {
        event(
            seq,
            SessionEventData::Unknown(fr_wire::event::UnknownEventData {
                type_name: "agent/inbox/spliced".to_owned(),
                data: data.as_object().expect("splice payload").clone(),
            }),
        )
    }

    /// One direct-user message envelope with the given id and text.
    fn user_message(id: &str, text: &str) -> fr_wire::message::Message {
        fr_wire::message::Message::Known(Box::new(fr_wire::message::KnownMessage::User {
            id: fr_wire::ids::MessageId::new(id),
            content: vec![fr_wire::content::ContentBlock::Known(
                fr_wire::content::KnownContentBlock::Text {
                    text: text.to_owned(),
                },
            )],
            source: fr_wire::message::MessageSource::Known(
                fr_wire::message::KnownMessageSource::User {
                    extra: fr_wire::content::RawObject::new(),
                },
            ),
            extra: fr_wire::content::RawObject::new(),
        }))
    }

    /// One turn/end event with the given reason.
    fn turn_end(seq: u64, reason: fr_wire::event::TurnEndReason) -> SessionEvent {
        event(
            seq,
            SessionEventData::TurnEnd(fr_wire::event::TurnEndData {
                turn: 1,
                reason,
                extra: RawObject::new(),
            }),
        )
    }

    #[test]
    fn tool_calls_fold_into_cards_and_results_settle_them() {
        let mut model = Model::new("s", "/w");
        model.apply_event(&event(
            1,
            SessionEventData::ToolCall(ToolCallData {
                turn: 1,
                step: 1,
                call_id: ToolCallId("c1".to_owned()),
                name: "bash".to_owned(),
                arguments: "{\"command\":\"ls\"}".to_owned(),
                extra: RawObject::new(),
            }),
        ));
        let Block::Tool(card) = &model.blocks[0] else {
            panic!("tool block");
        };
        assert_eq!(
            model.tool_status(card, card.created_ms),
            super::ToolStatus::Queued
        );
        assert_eq!(card.name, "bash");
    }

    #[test]
    fn unknown_command_events_fold_into_command_rows() {
        let mut model = Model::new("s", "/w");
        let run = SessionEventData::Unknown(fr_wire::event::UnknownEventData {
            type_name: "command/run".to_owned(),
            data: json!({"commandId": "cmd-1", "name": "compact"})
                .as_object()
                .expect("object")
                .clone(),
        });
        model.apply_event(&event(1, run));
        let done = SessionEventData::Unknown(fr_wire::event::UnknownEventData {
            type_name: "command/done".to_owned(),
            data: json!({"commandId": "cmd-1", "kind": "success", "text": "No compactable history yet."})
                .as_object()
                .expect("object")
                .clone(),
        });
        model.apply_event(&event(2, done));
        assert!(matches!(model.blocks[0], Block::Command { .. }));
        // The outcome renders once, inside the command row — not also as a
        // standalone notice (the dsh command node carries its own outcome).
        assert_eq!(model.blocks.len(), 1, "the done text is not duplicated");
        assert!(
            matches!(
                &model.blocks[0],
                Block::Command { done: Some(notice), .. }
                    if notice.text == "No compactable history yet."
            ),
            "the success text lands in the command row"
        );
    }

    #[test]
    fn goal_change_events_drive_the_footer_phase() {
        fn goal_change(seq: u64, operation: &str, phase: Option<&str>) -> SessionEvent {
            let data = phase.map_or_else(
                || {
                    json!({
                        "kind": "goal/change",
                        "version": 1,
                        "operation": operation,
                        "cleared": { "id": "g1", "revision": seq },
                        "clearedAt": seq,
                    })
                },
                |phase| {
                    json!({
                        "kind": "goal/change",
                        "version": 1,
                        "operation": operation,
                        "goal": {
                            "id": "g1",
                            "revision": seq,
                            "objective": "ship",
                            "phase": phase,
                            "maxGoalRounds": 5,
                        },
                        "roundsStarted": 0,
                        "createdAt": 1,
                        "updatedAt": seq,
                    })
                },
            );
            event(
                seq,
                SessionEventData::Unknown(fr_wire::event::UnknownEventData {
                    type_name: "goal/change".to_owned(),
                    data: data.as_object().expect("change payload").clone(),
                }),
            )
        }

        let mut model = Model::new("s", "/w");
        model.apply_event(&goal_change(1, "create", Some("active")));
        assert_eq!(model.goal_phase.as_deref(), Some("active"));
        model.apply_event(&goal_change(2, "pause", Some("paused")));
        assert_eq!(model.goal_phase.as_deref(), Some("paused"));
        model.apply_event(&goal_change(3, "resume", Some("active")));
        assert_eq!(model.goal_phase.as_deref(), Some("active"));
        model.apply_event(&goal_change(4, "complete", Some("complete")));
        assert_eq!(model.goal_phase.as_deref(), Some("complete"));
        model.apply_event(&goal_change(5, "clear", None));
        assert_eq!(model.goal_phase, None, "clear removes the footer phase");

        let events = [
            goal_change(1, "create", Some("active")),
            goal_change(2, "pause", Some("paused")),
        ];
        model.resync(&events).expect("resync");
        assert_eq!(
            model.goal_phase.as_deref(),
            Some("paused"),
            "a log replay re-derives the footer phase"
        );
    }

    #[test]
    fn compaction_lifecycle_toggles_the_compacting_flag() {
        let mut model = Model::new("s", "/w");
        assert!(!model.compacting);
        let start = SessionEventData::Unknown(fr_wire::event::UnknownEventData {
            type_name: "compaction/start".to_owned(),
            data: json!({"compactionId": "c1", "turn": null})
                .as_object()
                .expect("object")
                .clone(),
        });
        model.apply_event(&event(1, start));
        assert!(model.compacting, "an open transaction flags compacting");
        assert_eq!(
            model.activity_elapsed_ms(60_001),
            Some(60_000),
            "the activity clock starts at compaction/start"
        );
        let end = SessionEventData::Unknown(fr_wire::event::UnknownEventData {
            type_name: "compaction/end".to_owned(),
            data: json!({"compactionId": "c1", "turn": null})
                .as_object()
                .expect("object")
                .clone(),
        });
        model.apply_event(&event(2, end));
        assert!(!model.compacting, "the end event clears the flag");
        assert_eq!(
            model.activity_elapsed_ms(60_001),
            None,
            "the end event clears the activity clock"
        );
        // A resync replay re-derives the flag from the durable log.
        model.apply_event(&event(
            3,
            SessionEventData::Unknown(fr_wire::event::UnknownEventData {
                type_name: "compaction/start".to_owned(),
                data: json!({"compactionId": "c2", "turn": null})
                    .as_object()
                    .expect("object")
                    .clone(),
            }),
        ));
        assert!(model.compacting);
        model.reset_log_derived();
        assert!(!model.compacting, "the reset clears lifecycle state");
    }

    #[test]
    fn event_type_names_are_available_for_producers() {
        // The model folds by the wire names; the constant table stays the
        // single source (a typo would surface here).
        assert_eq!(event_type::TOOL_CALL, "tool/call");
    }

    #[test]
    fn injected_context_folds_into_a_collapsed_context_card() {
        let mut model = Model::new("s", "/w");
        model.enqueue("m-1", "queued one");
        let message =
            fr_wire::message::Message::Known(Box::new(fr_wire::message::KnownMessage::User {
                id: fr_wire::ids::MessageId::new("m-1"),
                content: vec![fr_wire::content::ContentBlock::Known(
                    fr_wire::content::KnownContentBlock::Text {
                        text:
                            "Current runtime context. This snapshot supersedes earlier snapshots."
                                .to_owned(),
                    },
                )],
                source: fr_wire::message::MessageSource::Other(
                    json!({"kind": "runtime-context", "form": "snapshot"})
                        .as_object()
                        .expect("object")
                        .clone(),
                ),
                extra: fr_wire::content::RawObject::new(),
            }));
        model.apply_event(&event(1, SessionEventData::UserMessage(message)));
        assert!(
            model
                .blocks
                .iter()
                .all(|block| !matches!(block, Block::User(_))),
            "an injected context message never renders as a user prompt"
        );
        let Block::Context(card) = &model.blocks[0] else {
            panic!("context block");
        };
        assert_eq!(card.label, "runtime-context");
        assert!(!card.expanded, "context cards start collapsed");
        assert_eq!(model.queue.len(), 1, "the queued preview survives");
    }

    #[test]
    fn a_direct_prompt_folds_into_a_user_block_and_pops_the_queue() {
        let mut model = Model::new("s", "/w");
        model.enqueue("m-2", "queued one");
        let message =
            fr_wire::message::Message::Known(Box::new(fr_wire::message::KnownMessage::User {
                id: fr_wire::ids::MessageId::new("m-2"),
                content: vec![fr_wire::content::ContentBlock::Known(
                    fr_wire::content::KnownContentBlock::Text {
                        text: "hello".to_owned(),
                    },
                )],
                source: fr_wire::message::MessageSource::Known(
                    fr_wire::message::KnownMessageSource::User {
                        extra: fr_wire::content::RawObject::new(),
                    },
                ),
                extra: fr_wire::content::RawObject::new(),
            }));
        model.apply_event(&event(1, SessionEventData::UserMessage(message)));
        assert_eq!(model.blocks, vec![Block::User("hello".to_owned())]);
        assert!(model.queue.is_empty(), "the queued preview is consumed");
    }

    /// The preview retires through the durable inbox splices: a claim
    /// marks the row, an admission retires it, a turn end retires a
    /// claim it never admitted (the failing pre-request turn), and a
    /// canceled splice retires its row at once. Foreign inbox messages
    /// ride the same mirror without touching the preview (the mirror
    /// maps positions back to ids, so a removal never guesses by text).
    #[test]
    fn claimed_preview_rows_clear_when_the_turn_ends_without_admission() {
        let mut model = Model::new("s", "/w");
        model.enqueue("m-1", "hello");
        model.enqueue("m-2", "later");
        model.apply_event(&spliced(
            1,
            &json!({"target": "next-turn", "start": 0, "inserted": [{"id": "m-1"}]}),
        ));
        model.apply_event(&spliced(
            2,
            &json!({"target": "next-turn", "start": 1, "inserted": [{"id": "m-2"}]}),
        ));
        model.apply_event(&spliced(
            3,
            &json!({"target": "next-turn", "start": 0, "removedCount": 1, "inserted": []}),
        ));
        assert!(model.queue[0].claimed, "the claim marks the row");
        assert!(!model.queue[1].claimed, "an unclaimed row stays queued");

        let reason: fr_wire::event::TurnEndReason = serde_json::from_value(json!({
            "kind": "error",
            "error": {"message": "boom", "code": "UNKNOWN"},
        }))
        .expect("turn end reason");
        model.apply_event(&turn_end(4, reason));
        assert_eq!(model.queue.len(), 1, "the dead claim leaves the preview");
        assert_eq!(model.queue[0].id, "m-2");

        // A claim followed by admission retires the row at the admission.
        model.apply_event(&spliced(
            5,
            &json!({"target": "next-turn", "start": 0, "removedCount": 1, "inserted": []}),
        ));
        assert!(model.queue[0].claimed);
        model.apply_event(&event(
            6,
            SessionEventData::UserMessage(user_message("m-2", "later")),
        ));
        assert!(model.queue.is_empty(), "the admission consumes the preview");

        // A canceled removal retires its row immediately.
        model.enqueue("m-3", "gone");
        model.apply_event(&spliced(
            7,
            &json!({"target": "next-turn", "start": 0, "inserted": [{"id": "m-3"}]}),
        ));
        model.apply_event(&spliced(
            8,
            &json!({"target": "next-turn", "start": 0, "removedCount": 1,
                   "inserted": [], "outcome": "canceled"}),
        ));
        assert!(
            model.queue.is_empty(),
            "a canceled splice drops the preview row"
        );

        // A foreign message (no preview row) never shrinks the preview.
        model.enqueue("m-4", "mine");
        model.apply_event(&spliced(
            9,
            &json!({"target": "next-turn", "start": 0, "inserted": [{"id": "notice-1"}]}),
        ));
        model.apply_event(&spliced(
            10,
            &json!({"target": "next-turn", "start": 0, "removedCount": 1, "inserted": []}),
        ));
        assert_eq!(model.queue.len(), 1, "a claimed notice never pops a row");
        assert!(!model.queue[0].claimed);

        // A replace-in-place splice reinserts the same id: the row stays
        // queued (the replacement updates a pending submission in place).
        model.enqueue("m-5", "pending");
        model.apply_event(&spliced(
            11,
            &json!({"target": "next-turn", "start": 0, "inserted": [{"id": "m-5"}]}),
        ));
        model.apply_event(&spliced(
            12,
            &json!({"target": "next-turn", "start": 0, "removedCount": 1,
                   "inserted": [{"id": "m-5"}]}),
        ));
        assert!(!model.queue[1].claimed, "a replace keeps the row queued");
    }

    #[test]
    fn resync_rebuilds_the_transcript_without_double_counting() {
        use fr_wire::event::TurnStartData;
        let events = vec![
            event(
                0,
                SessionEventData::TurnStart(TurnStartData {
                    turn: 1,
                    extra: RawObject::new(),
                }),
            ),
            event(1, SessionEventData::UserMessage(user_message("u-1", "hi"))),
            turn_end(
                2,
                fr_wire::event::TurnEndReason::Known(fr_wire::event::TurnEndReasonKind::Completed),
            ),
        ];
        let mut model = Model::new("s", "/w");
        model.input = "in-progress draft".to_owned();
        model.history.push("earlier".to_owned());
        // Park the view off the bottom (auto-follow disarmed) so the scroll
        // offset must survive the replay rather than snapping to the tail.
        model.follow = false;
        model.scroll = 3;
        // Fold the first two events, then resync over the whole log: the
        // transcript must not duplicate the user block, and UI-local state
        // (input, scroll, history) must survive.
        model.apply_event(&events[0]);
        model.apply_event(&events[1]);
        assert_eq!(model.blocks, vec![Block::User("hi".to_owned())]);
        model.resync(&events).expect("resync");
        assert_eq!(
            model.blocks,
            vec![Block::User("hi".to_owned())],
            "the user block is rebuilt once, not appended twice"
        );
        assert_eq!(model.input, "in-progress draft", "local input survives");
        assert_eq!(model.scroll, 3, "scroll offset survives");
        assert_eq!(
            model.history,
            vec!["earlier".to_owned()],
            "history survives"
        );
        assert_eq!(model.turn, 1, "the turn counter is rebuilt from the log");
        assert!(!model.running, "the closed turn leaves the model idle");
    }

    #[test]
    fn assistant_tool_call_blocks_stay_out_of_the_prose() {
        let mut model = Model::new("s", "/w");
        let message =
            fr_wire::message::Message::Known(Box::new(fr_wire::message::KnownMessage::Assistant {
                id: fr_wire::ids::MessageId::new("m-3"),
                content: vec![
                    fr_wire::content::ContentBlock::Known(
                        fr_wire::content::KnownContentBlock::Text {
                            text: "Running the check now.".to_owned(),
                        },
                    ),
                    fr_wire::content::ContentBlock::Known(
                        fr_wire::content::KnownContentBlock::ToolCall {
                            id: fr_wire::ids::ToolCallId("c-1".to_owned()),
                            name: "bash".to_owned(),
                            arguments: "{}".to_owned(),
                        },
                    ),
                ],
                source: fr_wire::message::MessageSource::Known(
                    fr_wire::message::KnownMessageSource::Model {
                        provider: "deepseek-official".to_owned(),
                        model: "deepseek-flash".to_owned(),
                        replay_state: None,
                        extra: fr_wire::content::RawObject::new(),
                    },
                ),
                extra: fr_wire::content::RawObject::new(),
            }));
        model.apply_event(&event(
            1,
            SessionEventData::AssistantMessage(fr_wire::event::AssistantMessageData {
                turn: 1,
                step: 1,
                message,
                stream: Vec::new(),
                usage: None,
                interrupted: None,
                extra: RawObject::new(),
            }),
        ));
        assert_eq!(
            model.blocks,
            vec![Block::Assistant("Running the check now.".to_owned())],
            "tool calls belong to the tool cards, not the prose"
        );
    }

    /// The agent-preset selection folds last-wins into the footer fact;
    /// a permission preset and an agent preset are independent facts.
    #[test]
    fn agent_preset_selection_folds_and_moves_the_footer_segment() {
        let mut model = Model::new("s", "/w");
        assert!(model.agent_preset.is_none());
        model.apply_event(&event(
            1,
            SessionEventData::Unknown(fr_wire::event::UnknownEventData {
                type_name: "agent-preset/selected".to_owned(),
                data: serde_json::json!({ "agentPreset": "standard" })
                    .as_object()
                    .expect("payload")
                    .clone(),
            }),
        ));
        assert_eq!(model.agent_preset.as_deref(), Some("standard"));
        // Last wins, and the permission preset is untouched.
        model.apply_event(&event(
            2,
            SessionEventData::Unknown(fr_wire::event::UnknownEventData {
                type_name: "agent-preset/selected".to_owned(),
                data: serde_json::json!({ "agentPreset": "ptc" })
                    .as_object()
                    .expect("payload")
                    .clone(),
            }),
        ));
        assert_eq!(model.agent_preset.as_deref(), Some("ptc"));
        assert_eq!(model.preset, "workspace-write");
    }

    #[test]
    fn the_latest_submitted_plan_wins_and_malformed_cards_are_ignored() {
        let mut model = Model::new("s", "/tmp");
        model.blocks.push(Block::Tool(ToolCard {
            call_id: "c1".to_owned(),
            name: "exit_plan_mode".to_owned(),
            arguments: serde_json::json!({
                "plan": "# First plan\n\n- step one",
            })
            .to_string(),
            created_ms: 1,
            started_ms: None,
            finished_ms: None,
            error: None,
            result: None,
            expanded: false,
        }));
        let first = model.latest_plan().expect("first plan");
        assert_eq!(first.title, "First plan");
        assert!(first.markdown.contains("- step one"));
        // A newer malformed call (no level-one heading, no plan string, or
        // invalid JSON) never shadows the last valid plan.
        for arguments in [
            serde_json::json!({"plan": "no heading"}).to_string(),
            serde_json::json!({"plan": "## second level"}).to_string(),
            serde_json::json!({"plan": 3}).to_string(),
            "not json".to_owned(),
        ] {
            model.blocks.push(Block::Tool(ToolCard {
                call_id: "c2".to_owned(),
                name: "exit_plan_mode".to_owned(),
                arguments,
                created_ms: 2,
                started_ms: None,
                finished_ms: None,
                error: None,
                result: None,
                expanded: false,
            }));
            assert_eq!(
                model.latest_plan().expect("the valid plan survives").title,
                "First plan"
            );
        }
        // A newer valid plan replaces it.
        model.blocks.push(Block::Tool(ToolCard {
            call_id: "c3".to_owned(),
            name: "exit_plan_mode".to_owned(),
            arguments: serde_json::json!({"plan": "# Second plan\ntext"}).to_string(),
            created_ms: 3,
            started_ms: None,
            finished_ms: None,
            error: None,
            result: None,
            expanded: false,
        }));
        assert_eq!(model.latest_plan().expect("latest").title, "Second plan");
    }
    #[test]
    fn retry_and_compaction_events_feed_the_status_border() {
        let mut model = Model::new("s", "/work");
        let mut retry = event(
            10,
            SessionEventData::Unknown(fr_wire::event::UnknownEventData {
                type_name: "llm/retry".to_owned(),
                data: json!({
                    "retryId": "r1",
                    "turn": 1,
                    "step": 1,
                    "provider": "p",
                    "mode": "normal",
                    "policyKey": "k",
                    "retry": 2,
                    "maxRetries": 5,
                    "delayMs": 4000.0,
                    "failure": {}
                })
                .as_object()
                .expect("retry payload")
                .clone(),
            }),
        );
        retry.time = 1_000;
        model.apply_event(&retry);
        let status = model.retry.expect("retry status");
        assert_eq!(status.attempt, 2);
        assert_eq!(status.max, Some(5));
        assert_eq!(status.retry_at_ms, 5_000);
        assert!(
            model.blocks.is_empty(),
            "the retry wait is status-only, not a transcript notice"
        );
        model.apply_event(&event(
            11,
            SessionEventData::Unknown(fr_wire::event::UnknownEventData {
                type_name: "llm/retry-started".to_owned(),
                data: json!({"retryId": "r1", "turn": 1, "step": 1, "retry": 2})
                    .as_object()
                    .expect("started payload")
                    .clone(),
            }),
        ));
        assert!(model.retry.is_none(), "retry-started clears the wait");
        model.apply_event(&event(
            12,
            SessionEventData::Unknown(fr_wire::event::UnknownEventData {
                type_name: "compaction/start".to_owned(),
                data: json!({"compactionId": "c1", "turn": null, "reason": "threshold"})
                    .as_object()
                    .expect("compaction payload")
                    .clone(),
            }),
        ));
        assert!(model.compacting);
        assert_eq!(model.compaction_reason.as_deref(), Some("threshold"));
        model.apply_event(&event(
            13,
            SessionEventData::Unknown(fr_wire::event::UnknownEventData {
                type_name: "compaction/end".to_owned(),
                data: json!({"compactionId": "c1", "turn": null})
                    .as_object()
                    .expect("compaction payload")
                    .clone(),
            }),
        ));
        assert!(!model.compacting);
        assert!(model.compaction_reason.is_none());
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "the scenario builds a tool call, a usage-bearing assistant message and a foreign event"
    )]
    fn child_session_events_fold_into_live_progress_and_usage() {
        let mut model = Model::new("s", "/w");
        model.subagents.push(super::SubagentRow {
            id: "child-1".to_owned(),
            label: Some("worker".to_owned()),
            mode: "continuable".to_owned(),
            created_at: 1,
        });
        model.apply_subagent_start(&json!({
            "id": "child-1",
            "parent": "s",
            "local": true,
        }));
        assert_eq!(
            model
                .subagent_progress("child-1")
                .map(|row| row.activity.as_str()),
            Some("starting")
        );
        model.apply_child_event(
            "child-1",
            &event(
                1,
                SessionEventData::ToolCall(ToolCallData {
                    turn: 1,
                    step: 1,
                    call_id: ToolCallId("c1".to_owned()),
                    name: "bash".to_owned(),
                    arguments: json!({"command": "cargo test -p fr-tui"}).to_string(),
                    extra: RawObject::new(),
                }),
            ),
        );
        let progress = model.subagent_progress("child-1").expect("child progress");
        assert!(
            progress.activity.contains("bash: cargo test -p fr-tui"),
            "{}",
            progress.activity
        );
        let message =
            fr_wire::message::Message::Known(Box::new(fr_wire::message::KnownMessage::Assistant {
                id: fr_wire::ids::MessageId::new("m-1"),
                content: vec![fr_wire::content::ContentBlock::Known(
                    fr_wire::content::KnownContentBlock::Text {
                        text: "all green".to_owned(),
                    },
                )],
                source: fr_wire::message::MessageSource::Known(
                    fr_wire::message::KnownMessageSource::Model {
                        provider: "deepseek-official".to_owned(),
                        model: "deepseek-flash".to_owned(),
                        replay_state: None,
                        extra: RawObject::new(),
                    },
                ),
                extra: RawObject::new(),
            }));
        model.apply_child_event(
            "child-1",
            &event(
                2,
                SessionEventData::AssistantMessage(fr_wire::event::AssistantMessageData {
                    turn: 1,
                    step: 1,
                    message,
                    stream: Vec::new(),
                    usage: Some(fr_wire::call_config::TokenUsage {
                        input_tokens: 120,
                        output_tokens: 30,
                        cache_read_tokens: Some(40),
                        cache_write_tokens: Some(7),
                        ..fr_wire::call_config::TokenUsage::default()
                    }),
                    interrupted: None,
                    extra: RawObject::new(),
                }),
            ),
        );
        let progress = model.subagent_progress("child-1").expect("child progress");
        assert_eq!(progress.input_tokens, 120);
        assert_eq!(progress.output_tokens, 30);
        assert_eq!(progress.cache_read_tokens, 40);
        assert_eq!(progress.cache_write_tokens, 7);
        assert!(
            progress.activity.contains("assistant: all green"),
            "{}",
            progress.activity
        );
        // A foreign session's event never enters this parent's progress map.
        model.apply_child_event(
            "foreign",
            &event(
                3,
                SessionEventData::TurnEnd(fr_wire::event::TurnEndData {
                    turn: 1,
                    reason: fr_wire::event::TurnEndReason::Known(
                        fr_wire::event::TurnEndReasonKind::Completed,
                    ),
                    extra: RawObject::new(),
                }),
            ),
        );
        assert!(model.subagent_progress("foreign").is_none());
        model.apply_subagent_end(&json!({
            "id": "child-1",
            "parent": "s",
            "stopReason": "completed",
        }));
        assert_eq!(model.running_delegations().len(), 0);
        assert!(
            model
                .subagent_progress("child-1")
                .expect("child progress")
                .activity
                .contains("finished: completed")
        );
    }

    #[test]
    fn subagent_progress_for_card_joins_text_and_json_activation_results() {
        let mut model = Model::new("s", "/w");
        model.subagents.push(super::SubagentRow {
            id: "child-1".to_owned(),
            label: Some("worker".to_owned()),
            mode: "continuable".to_owned(),
            created_at: 1,
        });
        model.apply_subagent_start(&json!({
            "id": "child-1",
            "parent": "s",
            "local": true,
        }));
        model.apply_child_event(
            "child-1",
            &event(
                1,
                SessionEventData::ToolCall(ToolCallData {
                    turn: 1,
                    step: 1,
                    call_id: ToolCallId("c1".to_owned()),
                    name: "bash".to_owned(),
                    arguments: json!({"command": "ls"}).to_string(),
                    extra: RawObject::new(),
                }),
            ),
        );
        let mut card = super::ToolCard {
            call_id: "call-1".to_owned(),
            name: "subagent".to_owned(),
            arguments: "{}".to_owned(),
            created_ms: 1,
            started_ms: None,
            finished_ms: None,
            error: None,
            result: Some("started subagent child-1".to_owned()),
            expanded: false,
        };
        assert_eq!(
            model
                .subagent_progress_for_card(&card)
                .map(|progress| progress.activity.as_str()),
            Some("bash: ls")
        );
        card.result = Some(json!({"kind": "activation", "subagentId": "child-1"}).to_string());
        assert!(model.subagent_progress_for_card(&card).is_some());
        card.result = Some(json!({"value": {"subagentId": "child-1"}}).to_string());
        assert!(model.subagent_progress_for_card(&card).is_some());
        card.name = "bash".to_owned();
        assert!(model.subagent_progress_for_card(&card).is_none());
    }
    #[test]
    fn plain_transcript_strips_terminal_control_bytes() {
        let mut model = Model::new("s", "/work");
        model.blocks.push(Block::User("hello".to_owned()));
        model.blocks.push(Block::Tool(crate::model::ToolCard {
            call_id: "c1".to_owned(),
            name: "bash".to_owned(),
            arguments: "echo".to_owned(),
            created_ms: 0,
            started_ms: Some(0),
            finished_ms: Some(1),
            error: Some(false),
            result: Some("out\x1b]52;c;AAAA\x07".to_owned()),
            expanded: false,
        }));
        let transcript = model.plain_transcript();
        assert!(
            !transcript.contains("\x1b]52"),
            "tool output must not inject terminal escapes: {transcript:?}"
        );
        assert!(transcript.contains("out]52;c;AAAA"), "{transcript:?}");
        assert!(
            transcript.contains("\x1b]133;A\x07› hello"),
            "{transcript:?}"
        );
    }
    #[test]
    fn descendant_refresh_preserves_terminal_status_and_cleared_rows() {
        let mut model = Model::new("s", "/w");
        model.apply_descendant_rows(&[json!({
            "kind":"child","id":"c1","label":"research","status":"running",
            "parent":"s","depth":1
        })]);
        model.apply_subagent_start(&json!({"id":"c1","parent":"s"}));
        model.apply_subagent_end(&json!({
            "id":"c1","parent":"s","stopReason":"error"
        }));
        assert_eq!(model.subagent_effective_status("c1"), "failed");
        assert_eq!(
            model
                .subagent_lineage("c1")
                .and_then(|lineage| lineage.detail.as_deref()),
            Some("error")
        );
        model.apply_descendant_rows(&[json!({
            "kind":"child","id":"c1","label":"research","status":"inactive",
            "parent":"s","depth":1
        })]);
        assert_eq!(model.subagent_effective_status("c1"), "failed");
        assert!(model.clear_finished_subagent("c1"));
        assert_eq!(model.subagents.len(), 0);
        assert!(!model.apply_descendant_rows(&[json!({
            "kind":"child","id":"c1","label":"research","status":"inactive",
            "parent":"s","depth":1
        })]));
        assert_eq!(model.subagents.len(), 0);

        model.apply_descendant_rows(&[json!({
            "kind":"child","id":"c2","label":"worker","status":"running",
            "parent":"s","depth":1
        })]);
        model.apply_subagent_end(&json!({
            "id":"c2","parent":"s","stopReason":"max-tokens"
        }));
        assert_eq!(model.subagent_effective_status("c2"), "failed");
    }

    #[test]
    fn workflow_records_and_kernel_events_do_not_double_count_agents() {
        let mut model = Model::new("s", "/w");
        let start = json!({"runId": "wf-1", "name": "audit"});
        model.apply_workflow_record_start(start.as_object().expect("start map"), 1_000);
        model.apply_workflow_event(
            "workflow/start",
            &json!({"id": "wf-1", "meta": {"name": "audit"}}),
            1_000,
        );
        let record_start = json!({"runId": "wf-1", "seq": 1, "label": "one"});
        model.apply_workflow_record_agent_start(record_start.as_object().expect("map"), 2_000);
        model.apply_workflow_event(
            "workflow/agent-start",
            &json!({
                "info": {"id": "wf-1", "meta": {"name": "audit"}},
                "agent": {"seq": 1, "label": "one"},
            }),
            2_000,
        );
        let record_end = json!({"runId": "wf-1", "seq": 1, "outcome": "completed"});
        model.apply_workflow_record_agent_end(record_end.as_object().expect("map"), 3_000);
        model.apply_workflow_event(
            "workflow/agent-end",
            &json!({
                "info": {"id": "wf-1", "meta": {"name": "audit"}},
                "agent": {"seq": 1, "label": "one", "outcome": "completed"},
            }),
            3_000,
        );
        let run = &model.workflows[0];
        assert_eq!(run.agents_started, 1);
        assert_eq!(run.agents_done, 1);
        assert_eq!(run.agents_running, 0);
        assert_eq!(run.log.len(), 2, "each edge logs once: {:?}", run.log);
        assert!(run.log[0].contains("agent #1") && run.log[0].contains("started"));
        assert!(run.log[1].contains("agent #1") && run.log[1].contains("completed"));
    }

    #[test]
    fn workflow_agent_end_before_start_does_not_desync_running_count() {
        let mut model = Model::new("s", "/w");
        let start = json!({"runId": "wf-1", "name": "audit"});
        model.apply_workflow_record_start(start.as_object().expect("start map"), 1_000);
        let record_end = json!({"runId": "wf-1", "seq": 1, "outcome": "completed"});
        model.apply_workflow_record_agent_end(record_end.as_object().expect("map"), 2_000);
        let record_start = json!({"runId": "wf-1", "seq": 1, "label": "one"});
        model.apply_workflow_record_agent_start(record_start.as_object().expect("map"), 3_000);
        let run = &model.workflows[0];
        assert_eq!(run.agents_started, 1);
        assert_eq!(run.agents_done, 1);
        assert_eq!(run.agents_running, 0);
        assert_eq!(run.log.len(), 2);
    }

    #[test]
    fn workflow_agent_events_without_seq_do_not_collide() {
        let mut model = Model::new("s", "/w");
        let start = json!({"runId": "wf-1", "name": "audit"});
        model.apply_workflow_record_start(start.as_object().expect("start map"), 1_000);
        for label in ["one", "two"] {
            let record = json!({"runId": "wf-1", "label": label});
            model.apply_workflow_record_agent_start(record.as_object().expect("map"), 2_000);
        }
        let run = &model.workflows[0];
        assert_eq!(run.agents_started, 2);
        assert_eq!(run.agents_running, 2);
        assert_eq!(run.log.len(), 2);
    }
}
