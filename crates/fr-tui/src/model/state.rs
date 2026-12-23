use super::{
    ApprovalDialog, CellRect, CompletionQuery, DelegationRow, FilePreview, JobOutputPreview,
    JobRow, PreviewSearch, QuestionDialog, RenamePrompt, Selection, SelectionPoint,
    SettingsOverlay, StreamCache, SubagentDelivery, SubagentLineage, SubagentPreview,
    SubagentProgress, SubagentPrompt, SubagentRow, TimelineCache, WorkflowOverlay, WorkflowRun,
    format_task_notification_lines,
};
use crate::complete::CompletionState;
use crate::picker::Picker;
use serde_json::Value;
use std::collections::BTreeMap;
use std::collections::HashMap;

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

/// Applies a signed row delta to an unsigned scroll offset.
#[must_use]
pub fn scroll_delta(scroll: usize, delta: i32) -> usize {
    if delta < 0 {
        scroll.saturating_sub(usize::try_from(delta.unsigned_abs()).unwrap_or(usize::MAX))
    } else {
        scroll.saturating_add(usize::try_from(delta).unwrap_or(usize::MAX))
    }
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
    pub scroll: usize,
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
    pub scroll: usize,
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
    /// A dim one-line digest of the IDE selection that rode the prompt.
    IdeSummary(String),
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
pub(super) fn retry_delay_ms(delay_ms: f64) -> i64 {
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
pub(super) const fn event_epoch_ms(value: f64) -> i64 {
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

/// One task-list row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoRow {
    /// The task content.
    pub content: String,
    /// The status word (`pending`/`in_progress`/`completed`).
    pub status: String,
}

/// The interactive rectangles and effective scroll offsets of the last frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameGeometry {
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
pub struct BlockHit {
    /// The `blocks` index of the block.
    pub block_index: usize,
    /// The visible screen rows the block occupies.
    pub rect: CellRect,
}

/// One interactive row in the question dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuestionHit {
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
pub struct QuestionHitRow {
    /// Absolute screen row.
    pub row: u16,
    /// The action that row activates.
    pub hit: QuestionHit,
}

/// One undo/redo snapshot of the composer buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputSnapshot {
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
pub enum EditAction {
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
pub enum JumpDirection {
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
    pub(super) workflow_owned: std::collections::HashSet<String>,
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
    pub(super) compact_started_ms: Option<i64>,
    /// The queued prompts (FIFO preview).
    pub queue: Vec<QueuedPrompt>,
    /// The pending-inbox mirror: per splice target, the message ids the
    /// durable `agent/inbox/spliced` fold leaves pending. A removal
    /// splice reports only counts and positions, so the mirror is what
    /// maps a claim back to the preview rows it consumed.
    pub(super) inbox_mirror: HashMap<String, Vec<String>>,
    /// The scroll offset (rows).
    pub scroll: usize,
    /// Whether auto-follow is armed.
    pub follow: bool,
    /// The last measured maximum scroll (set by the renderer each frame).
    pub max_scroll: usize,
    /// The input buffer.
    pub input: String,
    /// The display-only IDE selection pill shown before the input (never
    /// part of `input`).
    pub ide_pill: Option<String>,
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
    pub(super) history_resync: bool,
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
    pub(super) todo_collapsed_by_user: bool,
    /// The durable direct-child catalog (Ctrl+R subagent panel).
    pub subagents: Vec<SubagentRow>,
    /// Parent/depth/status metadata for each subagent row.
    pub(super) subagent_lineage: HashMap<String, SubagentLineage>,
    /// Subagent ids the operator cleared locally (not re-added by refresh).
    pub(super) cleared_subagents: std::collections::HashSet<String>,
    /// The running delegations (the fixed card; `subagent/start` adds,
    /// `subagent/end` retires).
    pub(super) delegations: Vec<DelegationRow>,
    /// Live child progress keyed by child session id.
    pub(super) subagent_progress: HashMap<String, SubagentProgress>,
    /// Parent-to-child delivery history keyed by child session id.
    pub(super) subagent_deliveries: HashMap<String, Vec<SubagentDelivery>>,
    /// Whether the subagent panel is open.
    pub subagent_panel: bool,
    /// The highlighted Ctrl+R row.
    pub subagent_selected: usize,
    /// The subagent id whose interrupt is awaiting a second confirmation.
    pub subagent_interrupt_confirm: Option<String>,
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
    pub(super) completion_due_ms: Option<i64>,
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
    pub(super) turn_started_ms: Option<i64>,
    /// The output tokens produced by the running turn.
    pub(super) turn_out: u64,
    /// The settled output-token rate of the most recent turn.
    pub(super) last_tok_per_sec: Option<f64>,
    /// The last `agent/error` message, cleared by a later turn end.
    pub failure: Option<String>,
    /// Settled OSC 7501 outcome (`done`/`error`) of the most recent turn.
    pub(crate) program_outcome: Option<crate::env::ProgramStatusState>,
    /// Forces one OSC 7501 re-report after the terminal state is reset.
    pub(crate) force_program_status_repaint: bool,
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
            ide_pill: None,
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
            subagent_deliveries: HashMap::new(),
            subagent_panel: false,
            subagent_selected: 0,
            subagent_interrupt_confirm: None,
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
            program_outcome: None,
            force_program_status_repaint: false,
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
                Block::IdeSummary(text) => {
                    out.push_str("  ");
                    out.push_str(&sanitized(text, false));
                    out.push('\n');
                }
            }
        }
        out
    }
    /// Toggles the task panel (`Ctrl+T`), remembering an explicit collapse.
    pub const fn toggle_task_panel(&mut self) {
        if self.todos.is_empty() {
            return;
        }
        self.task_panel = !self.task_panel;
        self.todo_collapsed_by_user = !self.task_panel;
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
    /// Adds one notice.
    pub fn notice(&mut self, text: impl Into<String>, level: Level) {
        self.blocks.push(Block::Notice(Notice {
            text: text.into(),
            level,
        }));
        self.scroll_to_bottom_if_following();
        self.mark_blocks_dirty();
    }
    /// Records one `agent/error` message.
    pub fn apply_error(&mut self, message: impl Into<String>) {
        let message = message.into();
        self.failure = Some(message.clone());
        self.program_outcome = Some(crate::env::ProgramStatusState::Error);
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
    pub(super) fn apply_usage(&mut self, usage: &fr_wire::call_config::TokenUsage) {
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
    pub(super) fn end_turn(&mut self, ended_ms: i64) {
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
    /// The last rendered timeline viewport height in rows.
    #[must_use]
    pub const fn timeline_viewport_height(&self) -> u16 {
        self.frame.timeline.height
    }
    /// Drops a finished screen selection before a non-drag viewport jump.
    pub(super) fn clear_finished_selection(&mut self) {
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
    pub(super) const fn scroll_to_bottom_if_following(&mut self) {
        if self.follow {
            self.scroll = self.max_scroll;
        }
    }
}
