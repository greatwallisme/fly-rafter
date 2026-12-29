//! Surface retention selection and the shared log-recorded compaction
//! transaction (dsh compaction-basic/src/region.ts 1:1).
//!
//! The dsh module runs against a live in-process `Session`; fr runs against
//! the [`SessionView`] seam the engine shell implements (the session
//! snapshot plus the append service face, Q107-A). The summarizer hook and
//! the summary-error recovery hook ride [`RegionDeps`]; the recovery hook
//! forwards to the kernel `compaction/summary-error` waterfall with the
//! identity `false` fallback at 17f.
//!
//! Documented structurals: dsh checks the abort signal at four points of
//! the transaction (`throwIfAborted`); fr has no abort carrier at this
//! layer — the only yield point inside the transaction is the summarize
//! hook, whose own cancellation rides the 17f wiring, so those checks land
//! there.

use crate::meter::{MeterSurfaceNode, SurfaceMeasurement};
use fr_session::derive_event_message;
use fr_wire::event_type;
use fr_wire::message::{KnownMessage, MessageSource};
use fr_wire::{
    ContentBlock, EpochHeader, FileAttachmentRef, Message, MessageId, RawObject, ReplaceOp,
    ReplaceTag, SessionEvent, SessionEventData, SessionSeq, SurfaceOp,
};
use serde::Serialize;
use uuid::Uuid;

use crate::brand::CompactionId;
use crate::checkpoint::compact_checkpoint_source;
use crate::prompts_v4::OMISSION_NOTE;
use crate::pruner::{PruneConfig, prune_content};
use crate::recent_messages::recent_messages;
use crate::summarizer::{
    CompactionFailure, QuoteOptions, SummarizationInput, SummaryResult, frame_summary,
};
use crate::tool_pairing::{
    balance_cache, tool_pairing_balanced_after, tool_pairing_balanced_before,
};
use crate::types::{
    CompactionEndData, CompactionResult, CompactionStartData, CompactionSummaryData,
    ManualCompactionError, ManualCompactionErrorCode, ShadowedRange, ToolResultLimits,
};

/// The session read-and-append face the compaction transaction consumes
/// (dsh live `Session`; the Q107-A read face over the wire).
///
/// The implementing shell keeps the view consistent with its own appends:
/// every append reflects in [`events`](Self::events),
/// [`surface_nodes`](Self::surface_nodes), and
/// [`replace_generation`](Self::replace_generation) for subsequent reads
/// inside the same transaction.
pub trait SessionView {
    /// The durable log, in ascending seq order.
    fn events(&self) -> &[SessionEvent];

    /// The current surface node seqs, in surface order.
    fn surface_nodes(&self) -> &[SessionSeq];

    /// The surface rewrite generation (bumped by every replacement).
    fn replace_generation(&self) -> u64;

    /// The latest durable `request/header` snapshot, when one exists.
    fn request_header(&self) -> Option<&EpochHeader>;

    /// The context window of the latest durable `request/context` snapshot,
    /// when one exists (dsh `session.requestContext()?.contextWindow`).
    fn request_context_window(&self) -> Option<i64> {
        self.events()
            .iter()
            .rev()
            .find_map(|event| match &event.data {
                SessionEventData::RequestContext(data) => Some(
                    data.context_window
                        .map(|window| i64::try_from(window).unwrap_or(i64::MAX)),
                ),
                _ => None,
            })
            .flatten()
    }

    /// The projected message for one event seq, when a committed
    /// message projection replaced it (the dsh `projectedMessages`
    /// lookup; the derive faces consult it before the raw event).
    fn projected_message(&self, seq: SessionSeq) -> Option<&fr_wire::message::Message> {
        let _ = seq;
        None
    }

    /// Append one event and reflect it in the view.
    ///
    /// # Errors
    ///
    /// Returns the session admission diagnostic verbatim when the store
    /// refuses the event.
    fn append(&mut self, request: AppendRequest<'_>) -> Result<SessionEvent, String>;
}

/// The summary-error recovery hook's seam: `true` re-prepares and
/// retries; the view rides the call so a durable recovery reflects in
/// the transaction's own view.
pub type RecoverHook<'a> =
    &'a mut dyn FnMut(&CompactionFailure, &[SessionSeq], &mut dyn SessionView) -> bool;

/// One decoded append: type key, raw data object, and the optional surface
/// metadata (the session-service append wire face).
#[derive(Debug, Clone)]
pub struct AppendRequest<'a> {
    /// The wire event type name.
    pub type_name: &'a str,
    /// The data object exactly as stored.
    pub data: serde_json::Value,
    /// How the event joins the surface, when it produces a message.
    pub surface_op: Option<SurfaceOp>,
    /// Complete set of earlier source-event seqs this event cites.
    pub source_event_seqs: Option<Vec<SessionSeq>>,
}

/// The conversation meter face the transaction consumes (dsh `TokenMeter`
/// reads through `ctx.tokenMeter`).
pub trait MeterView {
    /// Measure the session through the replay fold.
    ///
    /// # Errors
    ///
    /// Returns the meter diagnostic verbatim.
    fn measure(&self, session: &dyn SessionView) -> Result<SurfaceMeasurement, String>;

    /// Measure the session against one proposed request header (dsh
    /// `tokenMeter.measure(session, requestHeader?)`). The default ignores
    /// the override and measures the session's own header.
    ///
    /// # Errors
    ///
    /// Returns the meter diagnostic verbatim.
    fn measure_with_header(
        &self,
        session: &dyn SessionView,
        header: Option<&EpochHeader>,
    ) -> Result<SurfaceMeasurement, String> {
        let _ = header;
        self.measure(session)
    }

    /// Price one message under the fixed heuristic (the checkpoint shrink
    /// gate's unit).
    fn estimate_message(&self, message: &Message) -> u64;
}

/// The conversation meter plus the dynamically dispatched summarizer hook
/// (dsh `RegionDependencies`).
pub struct RegionDeps<'a> {
    /// The effective token meter.
    pub meter: &'a dyn MeterView,
    /// The summarizer hook — the engine's sole customization point.
    pub summarize:
        &'a mut dyn FnMut(&SummarizationInput) -> Result<SummaryResult, CompactionFailure>,
    /// The summary-error recovery hook; returns whether the failure was
    /// durably recovered and the summarizer should re-prepare and
    /// retry. The view rides the call so a durable recovery (the
    /// image-offload decision) reflects in the transaction's own view
    /// before the re-prepare.
    pub recover: RecoverHook<'a>,
    /// Renders one uploaded file as the handle text a model request sends
    /// for it (dsh `fileText`).
    pub file_text: &'a dyn Fn(&FileAttachmentRef) -> String,
}

impl std::fmt::Debug for RegionDeps<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegionDeps").finish_non_exhaustive()
    }
}

/// One validated inclusive span of current surface positions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceSelection {
    /// Inclusive first surface-node seq.
    pub start: SessionSeq,
    /// Inclusive last surface-node seq.
    pub end: SessionSeq,
    /// Position of `start` on the current surface.
    pub start_idx: usize,
    /// Position of `end` on the current surface.
    pub end_idx: usize,
    /// The shadowed surface nodes, in surface order.
    pub shadowed_seqs: Vec<SessionSeq>,
}

/// A selection with its priced snapshot and the replay input built from it.
#[derive(Debug, Clone)]
pub struct PreparedCompaction {
    /// The validated span.
    pub selection: SurfaceSelection,
    /// The priced snapshot the preparation measured.
    pub measurement: SurfaceMeasurement,
    /// The selected nodes, in surface order.
    pub selected_nodes: Vec<MeterSurfaceNode>,
    /// Heuristic total of the selected span (the shadow-price protocol's
    /// replacement price).
    pub shadowed_token_count: u64,
    /// Route-priced total of the selected span; the shrink comparison's
    /// unit.
    pub shadowed_route_token_count: u64,
    /// Members of `shadowed_seqs` the summary request left out.
    pub omitted_seqs: Vec<SessionSeq>,
    /// The character budgets the summary request cut long tool results
    /// down to, when any was cut.
    pub tool_result_limits: Option<ToolResultLimits>,
    /// The selected seqs the summary request actually carries.
    pub input_seqs: Vec<SessionSeq>,
    /// Per-selected-node input price (after any shortening).
    pub node_tokens: Vec<u64>,
    /// Fixed input price of the system head and tool schemas.
    pub fixed_tokens: u64,
    /// The estimate scale applied to the fixed and node prices.
    pub input_scale: f64,
    /// The replay input built from the selection.
    pub input: SummarizationInput,
}

/// The carried-over facts of a previous preparation (dsh `previous`).
#[derive(Debug, Clone, Default)]
struct PreviousCompaction {
    omitted_seqs: Vec<SessionSeq>,
    tool_result_limits: Option<ToolResultLimits>,
    input_scale: Option<f64>,
}

/// A summarization result paired with its framed checkpoint message.
#[derive(Debug, Clone)]
pub struct SummarizedCompaction {
    /// The prepared selection the summary was built from.
    pub prepared: PreparedCompaction,
    /// The summarizer's result.
    pub result: SummaryResult,
    /// The framed replacement user message.
    pub checkpoint_message: Message,
}

/// Whose bracket the transaction writes (dsh `options.owner`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BracketOwner {
    /// Derive a numbered owner from the open turn.
    CurrentTurn,
    /// Write a standalone bracket between turns.
    Standalone,
}

/// The surface relationship that must survive summarization (dsh
/// `options.stability`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StabilityRule {
    /// Reject a summary prepared against any earlier surface generation.
    WholeSurface,
    /// Require only that the selected span remain the same present,
    /// contiguous, equally priced, balanced replacement target.
    SelectedSpan,
}

/// The transaction options (dsh `CompactionTransactionOptions`).
pub struct TransactionOptions<'a> {
    /// Whose bracket to write.
    pub owner: BracketOwner,
    /// The stability rule.
    pub stability: StabilityRule,
    /// Optional durability checkpoint after a successfully closed bracket.
    pub flush: Option<&'a mut dyn FnMut() -> Result<(), String>>,
    /// Manual command that initiated this transaction, when present.
    pub source_command_id: Option<String>,
    /// Recent-dialogue budget a checkpoint may quote.
    pub quote_tokens: i64,
    /// Whether to place the quoted dialogue before the summary.
    pub quote_before_summary: bool,
    /// Whether to record tool calls whose result is an error.
    pub include_failed_tool_calls: bool,
    /// Optional pressure limit the framed checkpoint must stay below.
    pub checkpoint_limit_tokens: Option<i64>,
    /// Most times one compaction drops its oldest messages from a summary
    /// request that did not fit.
    pub max_summary_omissions: i64,
    /// Budgets for cutting long tool results in a summary request that did
    /// not fit and in the quoted dialogue.
    pub tool_result_limits: ToolResultLimits,
}

impl std::fmt::Debug for TransactionOptions<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TransactionOptions")
            .field("owner", &self.owner)
            .field("stability", &self.stability)
            .field("flush", &self.flush.as_ref().map(|_| ()))
            .field("source_command_id", &self.source_command_id)
            .field("quote_tokens", &self.quote_tokens)
            .field("quote_before_summary", &self.quote_before_summary)
            .field("include_failed_tool_calls", &self.include_failed_tool_calls)
            .field("checkpoint_limit_tokens", &self.checkpoint_limit_tokens)
            .field("max_summary_omissions", &self.max_summary_omissions)
            .field("tool_result_limits", &self.tool_result_limits)
            .finish()
    }
}

/// The open-turn, unmatched-compaction, and seed-boundary state at
/// transaction entry (dsh `CompactionEntryState`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompactionEntryState {
    /// The open turn ordinal, when the log ends inside a turn.
    pub open_turn: Option<u64>,
    /// The latest unmatched `compaction/start` seq, when the log ends
    /// inside a compaction bracket.
    pub unmatched_start_seq: Option<SessionSeq>,
    /// The newest constructor-seed boundary seq, when one exists.
    pub latest_end_seed_seq: Option<SessionSeq>,
}

/// The failure face of the compaction transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompactionError {
    /// The classified manual-compaction failure: entry `busy` rejections,
    /// the in-transaction manual classification, and the persistence face.
    Manual(ManualCompactionError),
    /// A failure carrying its in-transaction classification — verbatim on
    /// the automatic path, classified into
    /// [`CompactionError::Manual`] on the manual path.
    Failure(CompactionFailure),
}

/// The bracket identity carried through every lifecycle event (dsh
/// `lifecycle`).
struct BracketLifecycle<'a> {
    compaction_id: &'a CompactionId,
    source_command_id: Option<&'a str>,
    turn: Option<u64>,
}

impl std::fmt::Debug for BracketLifecycle<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BracketLifecycle")
            .field("compaction_id", &self.compaction_id.0)
            .field("source_command_id", &self.source_command_id)
            .field("turn", &self.turn)
            .finish()
    }
}

/// The in-transaction stage a failure happened at (dsh
/// `TransactionFailure.stage`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Summary,
    Commit,
}

/// The committed body of one compaction, awaiting its close event (dsh
/// `Omit<CompactionResult, 'endSeq'>`).
struct PendingResult {
    compaction_id: CompactionId,
    source_command_id: Option<String>,
    start_seq: SessionSeq,
    summary_seq: SessionSeq,
    end_seq: SessionSeq,
    summary: Vec<ContentBlock>,
    shadowed_range: ShadowedRange,
    shadowed_seqs: Vec<SessionSeq>,
    shadowed_token_count: u64,
}

/// Mint one implementation-compaction identity (dsh
/// `CompactionId(randomUUID())`).
#[must_use]
pub fn mint_compaction_id() -> CompactionId {
    CompactionId(Uuid::new_v4().to_string())
}

/// Find one event by seq in the seq-ordered durable log.
pub(crate) fn event_at(events: &[SessionEvent], seq: SessionSeq) -> Option<&SessionEvent> {
    let index = events.binary_search_by_key(&seq, |event| event.seq).ok()?;
    Some(&events[index])
}

/// The `system/message` holding surface node 0, or `None` when another
/// message-producing event starts the surface.
fn system_head(events: &[SessionEvent], head_seq: SessionSeq) -> Option<&SessionEvent> {
    let head = event_at(events, head_seq)?;
    (head.event_type() == event_type::SYSTEM_MESSAGE).then_some(head)
}

/// Whether the event is an assistant message the model request carries (dsh
/// `isAssistantReply`). A step that stops at its output cap before any
/// content leaves one the request omits; that message answers no input and
/// reads no tool result.
fn is_assistant_reply(event: &SessionEvent) -> bool {
    event.event_type() == event_type::ASSISTANT_MESSAGE && derive_event_message(event).is_some()
}

/// Whether the event is a compaction checkpoint user message.
fn is_compact_checkpoint_event(event: &SessionEvent) -> bool {
    let SessionEventData::UserMessage(Message::Known(known)) = &event.data else {
        return false;
    };
    let KnownMessage::User { source, .. } = known.as_ref() else {
        return false;
    };
    match source {
        MessageSource::Other(raw) => {
            raw.get("kind").and_then(serde_json::Value::as_str) == Some("compact-checkpoint")
        }
        MessageSource::Known(_) => false,
    }
}

/// Index of the assistant message whose tool results no later assistant
/// message has read, or `None` when the surface does not end in such a step
/// (dsh `unreadStepIndex`). A step with a tool call still lacking its result
/// does not count.
fn unread_step_index(
    session: &dyn SessionView,
    surface_nodes: &[SessionSeq],
) -> Result<Option<usize>, String> {
    let assistant_idx = surface_nodes
        .iter()
        .rposition(|seq| event_at(session.events(), *seq).is_some_and(is_assistant_reply));
    let result_idx = surface_nodes.iter().rposition(|seq| {
        event_at(session.events(), *seq)
            .is_some_and(|event| event.event_type() == event_type::TOOL_RESULT)
    });
    let (Some(assistant_idx), Some(result_idx)) = (assistant_idx, result_idx) else {
        return Ok(None);
    };
    if result_idx < assistant_idx {
        return Ok(None);
    }
    let balance = balance_cache(
        None,
        session.replace_generation(),
        surface_nodes,
        session.events(),
    )?;
    Ok(tool_pairing_balanced_after(&balance, surface_nodes[result_idx])?.then_some(assistant_idx))
}

/// Resolve the answered history (dsh `selectCompactableRange`).
///
/// The range runs from the first non-system surface node through the last
/// assistant message and its tool results, never splitting an assistant
/// tool-call/result pair. Later nodes are input no response has answered yet
/// and stay behind the checkpoint; an assistant message the model request
/// omits is no response. With `keep_unread`, tool results that no assistant
/// message has followed stay behind it too, together with the assistant
/// message that called them. A positive `retain_tokens` keeps the newest
/// surface nodes, whole, until their route price reaches it.
///
/// A `system/message` at surface node 0 is never inside the range; without
/// one the range starts at node 0.
///
/// # Errors
///
/// Returns the dsh verbatim failure when the priced surface does not match
/// the current session surface, or when the tool-pairing fold rejects the
/// log.
pub fn select_compactable_range(
    session: &dyn SessionView,
    measurement: &SurfaceMeasurement,
    retain_tokens: u64,
    keep_unread: bool,
) -> Result<Option<(SessionSeq, SessionSeq)>, String> {
    let priced_nodes = &measurement.nodes;
    if priced_nodes.is_empty() {
        return Ok(None);
    }
    let surface_nodes = session.surface_nodes();
    if surface_nodes.len() != priced_nodes.len()
        || surface_nodes
            .iter()
            .zip(priced_nodes.iter())
            .any(|(seq, node)| seq.get() != node.seq)
    {
        return Err(
            "compaction: token-meter surface does not match the current session surface".to_owned(),
        );
    }
    let first_idx = usize::from(system_head(session.events(), surface_nodes[0]).is_some());

    let unread_idx = if keep_unread {
        unread_step_index(session, surface_nodes)?
    } else {
        None
    };
    let mut keep_from_idx = surface_nodes.len();
    let mut retained = 0u64;
    while keep_from_idx > first_idx
        && (keep_from_idx > unread_idx.unwrap_or(surface_nodes.len()) || retained < retain_tokens)
    {
        keep_from_idx -= 1;
        retained += priced_nodes[keep_from_idx].tokens;
    }
    let balance = balance_cache(
        None,
        session.replace_generation(),
        surface_nodes,
        session.events(),
    )?;
    while keep_from_idx > first_idx {
        let seq = surface_nodes[keep_from_idx - 1];
        let answered = event_at(session.events(), seq).is_some_and(|event| {
            is_assistant_reply(event)
                || event.event_type() == event_type::TOOL_RESULT
                || (keep_from_idx == unread_idx.unwrap_or(usize::MAX)
                    && !(event.event_type() == event_type::USER_MESSAGE
                        && is_compact_checkpoint_event(event)))
        });
        if answered && tool_pairing_balanced_after(&balance, seq)? {
            break;
        }
        keep_from_idx -= 1;
    }
    if keep_from_idx <= first_idx {
        return Ok(None);
    }

    Ok(Some((
        surface_nodes[first_idx],
        surface_nodes[keep_from_idx - 1],
    )))
}

/// Validate one requested surface-position span before the transaction
/// begins (dsh `validateSurfaceRegion`).
///
/// # Errors
///
/// Returns the dsh verbatim failure for missing or reversed boundaries and
/// unbalanced cuts.
pub fn validate_surface_region(
    session: &dyn SessionView,
    start: SessionSeq,
    end: SessionSeq,
) -> Result<SurfaceSelection, String> {
    let nodes = session.surface_nodes();
    let start_idx = nodes.iter().position(|seq| *seq == start);
    let end_idx = nodes.iter().position(|seq| *seq == end);
    let Some(start_idx) = start_idx else {
        return Err(format!(
            "compactRegion: start seq {} not found in surface",
            start.get()
        ));
    };
    let Some(end_idx) = end_idx else {
        return Err(format!(
            "compactRegion: end seq {} not found in surface",
            end.get()
        ));
    };
    if start_idx > end_idx {
        return Err(format!(
            "compactRegion: start seq {} (position {start_idx}) is after end seq {} \
             (position {end_idx}) on the surface",
            start.get(),
            end.get()
        ));
    }
    let balance = balance_cache(None, session.replace_generation(), nodes, session.events())?;
    if !tool_pairing_balanced_before(&balance, nodes[start_idx])? {
        return Err(format!(
            "compactRegion: start seq {} is not a balanced boundary (would split a \
             step's tool-call/result pair)",
            start.get()
        ));
    }
    if !tool_pairing_balanced_after(&balance, nodes[end_idx])? {
        return Err(format!(
            "compactRegion: end seq {} is not a balanced boundary (would split a \
             step, or the step is still open)",
            end.get()
        ));
    }
    Ok(SurfaceSelection {
        start,
        end,
        start_idx,
        end_idx,
        shadowed_seqs: nodes[start_idx..=end_idx].to_vec(),
    })
}

/// Recheck the durable compaction lock after an asynchronous policy
/// decision (dsh `assertNoActiveCompaction`).
///
/// # Errors
///
/// Returns the busy classification when an unmatched marker is still
/// active.
pub fn assert_no_active_compaction(
    session: &dyn SessionView,
    stage: &str,
) -> Result<(), ManualCompactionError> {
    let entry = inspect_compaction_entry_state(session.events());
    assert_compaction_inactive(&entry, stage)
}

/// Reject a durable unmatched compaction marker unless a later
/// constructor-seed boundary proves that its owner belongs to an earlier
/// session lifecycle (dsh `assertCompactionInactive`).
fn assert_compaction_inactive(
    entry: &CompactionEntryState,
    stage: &str,
) -> Result<(), ManualCompactionError> {
    let stale_owner = entry
        .latest_end_seed_seq
        .is_some_and(|seed| entry.unmatched_start_seq.is_some_and(|start| seed > start));
    if entry.unmatched_start_seq.is_none() || stale_owner {
        return Ok(());
    }
    Err(ManualCompactionError::new(
        ManualCompactionErrorCode::Busy,
        format!(
            "{stage}: compaction already in progress; the session compaction lock is \
             already active"
        ),
    ))
}

/// Inspect open-turn, unmatched-compaction, and latest seed-boundary state
/// independently (dsh `inspectCompactionEntryState`).
#[must_use]
pub fn inspect_compaction_entry_state(events: &[SessionEvent]) -> CompactionEntryState {
    let mut state = CompactionEntryState {
        open_turn: None,
        unmatched_start_seq: None,
        latest_end_seed_seq: None,
    };
    let mut open_turn_known = false;
    let mut compaction_known = false;
    for event in events.iter().rev() {
        if state.latest_end_seed_seq.is_none() && event.event_type() == event_type::SESSION_END_SEED
        {
            state.latest_end_seed_seq = Some(event.seq);
        }
        if !compaction_known {
            if event.event_type() == crate::types::event_type::START {
                state.unmatched_start_seq = Some(event.seq);
                compaction_known = true;
            } else if event.event_type() == crate::types::event_type::END {
                compaction_known = true;
            }
        }
        if !open_turn_known {
            match &event.data {
                fr_wire::SessionEventData::TurnStart(data) => {
                    state.open_turn = Some(data.turn);
                    open_turn_known = true;
                }
                fr_wire::SessionEventData::TurnEnd(_) => open_turn_known = true,
                _ => {}
            }
        }
        if open_turn_known && compaction_known && state.latest_end_seed_seq.is_some() {
            break;
        }
    }
    state
}

/// Run the single compaction transaction over one selected positional span
/// (dsh `compactSurfaceRegion`).
///
/// Selection and validation are read-only. Idle/log validation and
/// `compaction/start` are synchronously adjacent, so the durable opening
/// marker is the compaction lock before summarization runs. Every later
/// failure makes exactly one `compaction/end` attempt; a failed close
/// deliberately leaves the unmatched start detectable.
///
/// # Errors
///
/// Returns [`CompactionError::Manual`] for the entry `busy` faces and the
/// classified manual path, and [`CompactionError::Failure`] for the entry
/// validation and the automatic in-transaction failures (rethrown
/// verbatim).
pub fn compact_surface_region(
    deps: &mut RegionDeps<'_>,
    session: &mut dyn SessionView,
    start: SessionSeq,
    end: SessionSeq,
    options: &mut TransactionOptions<'_>,
) -> Result<CompactionResult, CompactionError> {
    let selection = validate_surface_region(session, start, end)
        .map_err(|message| CompactionError::Failure(CompactionFailure::Other(message)))?;
    let entry = inspect_compaction_entry_state(session.events());
    assert_compaction_inactive(&entry, "compaction").map_err(CompactionError::Manual)?;

    let owner = resolve_owner(options.owner, entry.open_turn)?;

    let compaction_id = mint_compaction_id();
    let start_data = CompactionStartData {
        compaction_id: compaction_id.clone(),
        source_command_id: options.source_command_id.clone(),
        turn: owner,
    };
    let start_event = append_typed(
        session,
        crate::types::event_type::START,
        encode(&start_data)
            .map_err(|message| CompactionError::Failure(CompactionFailure::Other(message)))?,
        None,
        None,
    )
    .map_err(|message| CompactionError::Failure(CompactionFailure::Other(message)))?;

    let mut closed = false;
    let mut pending: Option<PendingResult> = None;
    let mut failure: Option<(CompactionFailure, Stage)> = None;
    let lifecycle = BracketLifecycle {
        compaction_id: &compaction_id,
        source_command_id: options.source_command_id.as_deref(),
        turn: owner,
    };
    match run_body(
        deps,
        session,
        &selection,
        &lifecycle,
        start_event.seq,
        options,
    ) {
        Ok(body) => {
            closed = true;
            pending = Some(body);
        }
        Err((error, stage, close_attempted)) => {
            if close_attempted {
                failure = Some((error, stage));
            } else {
                // Exactly one close attempt: a failed close deliberately
                // leaves the unmatched start detectable.
                match close_bracket_with_failure(
                    session,
                    &compaction_id,
                    options.source_command_id.as_deref(),
                    owner,
                    &error,
                ) {
                    Ok(()) => {
                        closed = true;
                        failure = Some((error, stage));
                    }
                    Err(close_error) => {
                        failure = Some((CompactionFailure::Other(close_error), Stage::Commit));
                    }
                }
            }
        }
    }

    let flush_failure = closed && options.flush.as_mut().is_some_and(|flush| flush().is_err());

    if let Some((error, stage)) = failure {
        return match options.owner {
            BracketOwner::CurrentTurn => Err(CompactionError::Failure(error)),
            BracketOwner::Standalone => {
                Err(CompactionError::Manual(throw_manual_failure(&error, stage)))
            }
        };
    }
    if flush_failure {
        return Err(CompactionError::Manual(ManualCompactionError::new(
            ManualCompactionErrorCode::Persistence,
            "manual compaction durability checkpoint failed",
        )));
    }
    let body = pending.ok_or_else(|| {
        CompactionError::Failure(CompactionFailure::Other(
            "compaction committed without a result".to_owned(),
        ))
    })?;
    Ok(CompactionResult {
        compaction_id: body.compaction_id,
        source_command_id: body.source_command_id,
        start_seq: body.start_seq,
        summary_seq: body.summary_seq,
        end_seq: body.end_seq,
        summary: body.summary,
        shadowed_range: body.shadowed_range,
        shadowed_seqs: body.shadowed_seqs,
        shadowed_token_count: body.shadowed_token_count,
    })
}

/// Resolve the bracket owner from the requested face and the open turn
/// (dsh's owner branch).
fn resolve_owner(
    requested: BracketOwner,
    open_turn: Option<u64>,
) -> Result<Option<u64>, CompactionError> {
    match requested {
        BracketOwner::Standalone => {
            if open_turn.is_some() {
                return Err(CompactionError::Manual(ManualCompactionError::new(
                    ManualCompactionErrorCode::Busy,
                    "manual compaction: the session already has an open turn",
                )));
            }
            Ok(None)
        }
        BracketOwner::CurrentTurn => open_turn.map_or_else(
            || {
                Err(CompactionError::Failure(CompactionFailure::Other(
                    "compactRegion: no open turn — automatic compaction events must \
                     be enclosed in a turn"
                        .to_owned(),
                )))
            },
            |turn| Ok(Some(turn)),
        ),
    }
}

/// Append the error-bearing close event (dsh's catch-block close attempt).
fn close_bracket_with_failure(
    session: &mut dyn SessionView,
    compaction_id: &CompactionId,
    source_command_id: Option<&str>,
    turn: Option<u64>,
    error: &CompactionFailure,
) -> Result<(), String> {
    let end_data = CompactionEndData {
        compaction_id: compaction_id.clone(),
        source_command_id: source_command_id.map(str::to_owned),
        turn,
        error: Some(error.message().to_owned()),
    };
    append_typed(
        session,
        crate::types::event_type::END,
        encode(&end_data)?,
        None,
        None,
    )
    .map(|_| ())
}

/// Run the prepare → summarize → stability → commit body (dsh's try block).
///
/// Returns `(failure, stage, close_attempted)`; `close_attempted` marks the
/// failures that happened after the body's own `compaction/end` attempt, so
/// the caller does not close twice.
fn run_body(
    deps: &mut RegionDeps<'_>,
    session: &mut dyn SessionView,
    selection: &SurfaceSelection,
    lifecycle: &BracketLifecycle<'_>,
    start_seq: SessionSeq,
    options: &TransactionOptions<'_>,
) -> Result<PendingResult, (CompactionFailure, Stage, bool)> {
    let prepared = prepare_compaction(
        deps,
        session,
        selection.clone(),
        &PreviousCompaction::default(),
    )
    .map_err(|failure| (failure, Stage::Summary, false))?;
    let summarized = summarize_compaction(
        deps,
        session,
        prepared,
        lifecycle.compaction_id,
        lifecycle.source_command_id,
        options,
    )
    .map_err(|(failure, stage)| (failure, stage, false))?;
    assert_stable(options.stability, deps.meter, session, &summarized.prepared)
        .map_err(|failure| (failure, Stage::Summary, false))?;
    let mut pending = commit_compaction_body(
        session,
        start_seq,
        lifecycle.compaction_id,
        lifecycle.source_command_id,
        &summarized,
    )
    .map_err(|message| (CompactionFailure::Other(message), Stage::Commit, false))?;
    let end_data = CompactionEndData {
        compaction_id: lifecycle.compaction_id.clone(),
        source_command_id: lifecycle.source_command_id.map(str::to_owned),
        turn: lifecycle.turn,
        error: None,
    };
    let end_event = append_typed(
        session,
        crate::types::event_type::END,
        encode(&end_data)
            .map_err(|message| (CompactionFailure::Other(message), Stage::Commit, true))?,
        None,
        None,
    )
    .map_err(|message| (CompactionFailure::Other(message), Stage::Commit, true))?;
    pending.end_seq = end_event.seq;
    Ok(pending)
}

/// Classify one closed manual attempt without weakening cancellation
/// precedence (dsh `throwManualFailure`).
fn throw_manual_failure(failure: &CompactionFailure, stage: Stage) -> ManualCompactionError {
    if stage == Stage::Commit {
        return ManualCompactionError::new(
            ManualCompactionErrorCode::Commit,
            "manual compaction did not commit cleanly",
        );
    }
    match failure {
        CompactionFailure::SurfaceChanged(_) => ManualCompactionError::new(
            ManualCompactionErrorCode::Changed,
            "the compacted history changed during manual compaction",
        ),
        _ => ManualCompactionError::new(
            ManualCompactionErrorCode::Summary,
            "manual compaction could not produce a smaller summary",
        ),
    }
}

/// Widens one measured surface seq back into its validated session seq.
fn seq_of(value: u64) -> SessionSeq {
    SessionSeq::new(value).unwrap_or_default()
}

/// Estimated price of the omission note message (dsh `OMISSION_NOTE_TOKENS`).
fn omission_note_tokens() -> u64 {
    let utf16 = u64::try_from(OMISSION_NOTE.chars().map(char::len_utf16).sum::<usize>())
        .unwrap_or(u64::MAX);
    utf16.div_ceil(4).saturating_add(8)
}

/// Estimated price of one header's tool schemas (dsh `estimateToolsTokens`).
fn estimate_tools_tokens(header: Option<&EpochHeader>) -> u64 {
    let Some(tools) = header.and_then(|header| header.tools.as_deref()) else {
        return 0;
    };
    if tools.is_empty() {
        return 0;
    }
    let utf16 = u64::try_from(
        serde_json::to_string(tools)
            .unwrap_or_default()
            .chars()
            .map(char::len_utf16)
            .sum::<usize>(),
    )
    .unwrap_or(u64::MAX);
    utf16.div_ceil(4).saturating_add(4)
}

/// Estimated input of a summary request carrying nodes priced `node_tokens`
/// in total (dsh `inputTokens`).
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "dsh computes this in JS Numbers (f64) and ceils it; the budgets stay far below 2^53"
)]
fn input_tokens(prepared: &PreparedCompaction, node_tokens: u64) -> i64 {
    (prepared.input_scale * (prepared.fixed_tokens + node_tokens) as f64).ceil() as i64
}

/// The tool result at `seq` with its text cut to `limits`, or `None` when
/// the node is no tool result or is within them (dsh `shortenedResult`).
fn shortened_result(
    session: &dyn SessionView,
    seq: SessionSeq,
    limits: ToolResultLimits,
) -> Option<Message> {
    let event = event_at(session.events(), seq)?;
    if event.event_type() != event_type::TOOL_RESULT {
        return None;
    }
    let message = session
        .projected_message(seq)
        .or_else(|| derive_event_message(event))?;
    let Message::Known(known) = message else {
        return None;
    };
    let KnownMessage::Tool {
        id,
        content,
        source,
        tool_call_id,
        is_error,
        extra,
    } = known.as_ref()
    else {
        return None;
    };
    let config = PruneConfig {
        threshold_chars: limits.threshold_chars,
        head_chars: limits.head_chars,
        tail_chars: limits.tail_chars,
    };
    let pruned = prune_content(content, &config).ok().flatten()?;
    Some(Message::Known(Box::new(KnownMessage::Tool {
        id: id.clone(),
        content: pruned,
        source: source.clone(),
        tool_call_id: tool_call_id.clone(),
        is_error: *is_error,
        extra: extra.clone(),
    })))
}

/// Snapshot pricing and replay input for a validated surface range (dsh
/// `prepareCompaction`).
#[expect(
    clippy::too_many_lines,
    reason = "the dsh prepareCompaction port keeps its pricing, shortening, and replay-input assembly in one ordered function"
)]
fn prepare_compaction(
    deps: &RegionDeps<'_>,
    session: &dyn SessionView,
    selection: SurfaceSelection,
    previous: &PreviousCompaction,
) -> Result<PreparedCompaction, CompactionFailure> {
    let measurement = deps
        .meter
        .measure(session)
        .map_err(CompactionFailure::Other)?;
    let selected_nodes = measurement.nodes[selection.start_idx..=selection.end_idx].to_vec();
    if selected_nodes.len() != selection.shadowed_seqs.len()
        || selected_nodes
            .iter()
            .zip(selection.shadowed_seqs.iter())
            .any(|(node, seq)| node.seq != seq.get())
    {
        return Err(CompactionFailure::SurfaceChanged(
            "compaction: selected surface changed before summarization began".to_owned(),
        ));
    }
    let omitted_seqs = previous.omitted_seqs.clone();
    let omitted: std::collections::HashSet<SessionSeq> = omitted_seqs.iter().copied().collect();
    let input_seqs: Vec<SessionSeq> = selection
        .shadowed_seqs
        .iter()
        .copied()
        .filter(|seq| !omitted.contains(seq))
        .collect();

    let mut shortened: std::collections::HashMap<SessionSeq, Message> =
        std::collections::HashMap::new();
    let node_tokens: Vec<u64> = selected_nodes
        .iter()
        .map(|node| {
            let cut = if omitted.contains(&(seq_of(node.seq))) {
                None
            } else {
                previous
                    .tool_result_limits
                    .and_then(|limits| shortened_result(session, seq_of(node.seq), limits))
            };
            cut.map_or(node.tokens, |message| {
                shortened.insert(seq_of(node.seq), message.clone());
                node.tokens
                    .saturating_sub(node.heuristic_tokens)
                    .saturating_add(deps.meter.estimate_message(&message))
            })
        })
        .collect();
    let tools_tokens = estimate_tools_tokens(session.request_header());
    let head = measurement.nodes.first();
    let fixed_tokens = tools_tokens
        + head.map_or(0, |head| {
            if system_head(session.events(), seq_of(head.seq)).is_some() {
                head.tokens
            } else {
                0
            }
        });
    #[expect(
        clippy::cast_precision_loss,
        reason = "dsh computes the scale in JS Numbers (f64); the budgets stay far below 2^53"
    )]
    let input_scale = previous.input_scale.unwrap_or_else(|| {
        let denominator = tools_tokens.saturating_add(measurement.surface_tokens);
        if denominator == 0 {
            1.0
        } else {
            (measurement.total_tokens as f64 / denominator as f64).max(1.0)
        }
    });
    let replay = build_summarization_input(session, &input_seqs, &shortened);
    let region_at = usize::from(matches!(
        replay.messages.first(),
        Some(Message::Known(known)) if matches!(known.as_ref(), KnownMessage::System { .. })
    ));
    let noted = !omitted_seqs.is_empty()
        && !matches!(
            replay.messages.get(region_at),
            Some(Message::Known(known)) if matches!(known.as_ref(), KnownMessage::User { .. })
        );
    let mut messages = replay.messages;
    if noted {
        messages.insert(
            region_at,
            Message::Known(Box::new(KnownMessage::User {
                id: MessageId::new(Uuid::new_v4().to_string()),
                content: vec![ContentBlock::Known(fr_wire::KnownContentBlock::Text {
                    text: OMISSION_NOTE.to_owned(),
                })],
                source: MessageSource::Other({
                    let mut raw = RawObject::new();
                    raw.insert("kind".to_owned(), serde_json::json!("user"));
                    raw
                }),
                extra: RawObject::new(),
            })),
        );
    }
    let mut prepared = PreparedCompaction {
        selection,
        measurement,
        selected_nodes,
        shadowed_token_count: 0,
        shadowed_route_token_count: 0,
        omitted_seqs,
        tool_result_limits: (!shortened.is_empty())
            .then_some(previous.tool_result_limits)
            .flatten(),
        input_seqs,
        node_tokens,
        fixed_tokens,
        input_scale,
        input: SummarizationInput {
            tools: replay.tools,
            messages,
            input_tokens: 0,
        },
    };
    prepared.shadowed_token_count = prepared
        .selected_nodes
        .iter()
        .map(|node| node.heuristic_tokens)
        .sum();
    prepared.shadowed_route_token_count =
        prepared.selected_nodes.iter().map(|node| node.tokens).sum();
    let omitted_set: std::collections::HashSet<SessionSeq> =
        prepared.omitted_seqs.iter().copied().collect();
    let node_total = prepared
        .selected_nodes
        .iter()
        .zip(prepared.node_tokens.iter())
        .map(|(node, tokens)| {
            if omitted_set.contains(&seq_of(node.seq)) {
                0
            } else {
                *tokens
            }
        })
        .sum::<u64>()
        .saturating_add(if noted { omission_note_tokens() } else { 0 });
    prepared.input.input_tokens = input_tokens(&prepared, node_total);
    Ok(prepared)
}

/// Input budget for the next request after a failure for lack of space (dsh
/// `inputLimit`): the budget the summarizer reported, or half of the
/// estimate a provider rejected, which reports none.
fn input_limit(error: &CompactionFailure, prepared: &PreparedCompaction) -> Option<i64> {
    match error {
        CompactionFailure::SummaryTooLarge {
            input_budget_tokens,
            ..
        } => Some(*input_budget_tokens),
        CompactionFailure::Llm {
            code: Some(code), ..
        } if code == fr_llm::error::CONTEXT_WINDOW_EXCEEDED_CODE => {
            Some(prepared.input.input_tokens / 2)
        }
        _ => None,
    }
}

/// The oldest selected nodes to leave out so that the newest ones fit
/// `limit_tokens` (dsh `oldestToOmit`).
fn oldest_to_omit(
    session: &dyn SessionView,
    prepared: &PreparedCompaction,
    limit_tokens: i64,
) -> Result<Option<Vec<SessionSeq>>, String> {
    let nodes = &prepared.selected_nodes;
    let Some(first) = nodes.first() else {
        return Ok(None);
    };
    let lead = usize::from(
        event_at(session.events(), seq_of(first.seq)).is_some_and(is_compact_checkpoint_event),
    );
    let mut kept_tokens = if lead == 0 {
        omission_note_tokens()
    } else {
        prepared.node_tokens[0]
    };
    let balance = balance_cache(
        None,
        session.replace_generation(),
        session.surface_nodes(),
        session.events(),
    )?;
    let mut keep_from: Option<usize> = None;
    for index in (lead..nodes.len()).rev() {
        kept_tokens = kept_tokens.saturating_add(prepared.node_tokens[index]);
        if input_tokens(prepared, kept_tokens) > limit_tokens {
            break;
        }
        if index == lead || tool_pairing_balanced_after(&balance, seq_of(nodes[index - 1].seq))? {
            keep_from = Some(index);
        }
    }
    match keep_from {
        None => Ok(None),
        Some(index) if index == lead => Ok(None),
        Some(index) => Ok(Some(
            nodes[lead..index]
                .iter()
                .map(|node| seq_of(node.seq))
                .collect(),
        )),
    }
}

/// Prepare the request again without its oldest nodes (dsh
/// `withOldestOmitted`). `None` when that drops no more than before.
fn with_oldest_omitted(
    deps: &RegionDeps<'_>,
    session: &dyn SessionView,
    prepared: &PreparedCompaction,
    limit_tokens: i64,
) -> Result<Option<PreparedCompaction>, CompactionFailure> {
    let Some(omitted_seqs) =
        oldest_to_omit(session, prepared, limit_tokens).map_err(CompactionFailure::Other)?
    else {
        return Ok(None);
    };
    if omitted_seqs.len() <= prepared.omitted_seqs.len() {
        return Ok(None);
    }
    let selection =
        validate_surface_region(session, prepared.selection.start, prepared.selection.end)
            .map_err(CompactionFailure::Other)?;
    prepare_compaction(
        deps,
        session,
        selection,
        &PreviousCompaction {
            omitted_seqs,
            tool_result_limits: prepared.tool_result_limits,
            input_scale: Some(prepared.input_scale),
        },
    )
    .map(Some)
}

/// Run the summarizer, its recovery loop, the omission loop, and the shrink
/// gate (dsh `summarizeCompaction`).
#[expect(
    clippy::too_many_lines,
    reason = "the dsh summarizeCompaction port keeps its recovery, omission, quote, and shrink-gate loop in one ordered function"
)]
fn summarize_compaction(
    deps: &mut RegionDeps<'_>,
    session: &mut dyn SessionView,
    prepared: PreparedCompaction,
    compaction_id: &CompactionId,
    source_command_id: Option<&str>,
    options: &TransactionOptions<'_>,
) -> Result<SummarizedCompaction, (CompactionFailure, Stage)> {
    let mut prepared = prepared;
    let mut tool_result_limits = Some(options.tool_result_limits);
    let mut omissions_left = options.max_summary_omissions;
    let result = loop {
        match (deps.summarize)(&prepared.input) {
            Ok(result) => break result,
            Err(error) => {
                // dsh rethrows an aborted signal before the stability
                // check; the abort carrier lands with the 17f wiring.
                assert_stable(options.stability, deps.meter, session, &prepared)
                    .map_err(|failure| (failure, Stage::Summary))?;
                if (deps.recover)(&error, &prepared.input_seqs, session) {
                    let selection = validate_surface_region(
                        session,
                        prepared.selection.start,
                        prepared.selection.end,
                    )
                    .map_err(|message| (CompactionFailure::Other(message), Stage::Summary))?;
                    prepared = prepare_compaction(
                        deps,
                        session,
                        selection,
                        &PreviousCompaction {
                            omitted_seqs: prepared.omitted_seqs.clone(),
                            tool_result_limits: prepared.tool_result_limits,
                            input_scale: Some(prepared.input_scale),
                        },
                    )
                    .map_err(|failure| (failure, Stage::Summary))?;
                    continue;
                }
                let Some(limit_tokens) = input_limit(&error, &prepared) else {
                    return Err((error, Stage::Summary));
                };
                let mut smaller: Option<PreparedCompaction> = None;
                if let Some(limits) = tool_result_limits.take() {
                    let selection = validate_surface_region(
                        session,
                        prepared.selection.start,
                        prepared.selection.end,
                    )
                    .map_err(|message| (CompactionFailure::Other(message), Stage::Summary))?;
                    let shortened = prepare_compaction(
                        deps,
                        session,
                        selection,
                        &PreviousCompaction {
                            omitted_seqs: prepared.omitted_seqs.clone(),
                            tool_result_limits: Some(limits),
                            input_scale: Some(prepared.input_scale),
                        },
                    )
                    .map_err(|failure| (failure, Stage::Summary))?;
                    if shortened.input.input_tokens < prepared.input.input_tokens {
                        smaller = Some(shortened);
                    }
                }
                if smaller.is_none() && omissions_left > 0 {
                    omissions_left -= 1;
                    smaller = with_oldest_omitted(deps, session, &prepared, limit_tokens)
                        .map_err(|failure| (failure, Stage::Summary))?;
                }
                let Some(smaller) = smaller else {
                    return Err((error, Stage::Summary));
                };
                prepared = smaller;
            }
        }
    };
    let source_value = staged(encode(&compact_checkpoint_source(
        compaction_id.clone(),
        source_command_id.map(str::to_owned),
    )))?;
    let serde_json::Value::Object(source_map) = source_value else {
        return Err((
            CompactionFailure::Other(
                "the checkpoint source must serialize to an object".to_owned(),
            ),
            Stage::Summary,
        ));
    };
    let frame = |recent: Option<&str>| -> Message {
        Message::Known(Box::new(KnownMessage::User {
            id: MessageId::new(Uuid::new_v4().to_string()),
            content: frame_summary(
                &result.summary,
                recent,
                QuoteOptions {
                    quote_before_summary: options.quote_before_summary,
                    include_failed_tool_calls: options.include_failed_tool_calls,
                },
            ),
            source: MessageSource::Other(source_map.clone()),
            extra: RawObject::new(),
        }))
    };
    let replaced = build_summarization_input(
        session,
        &prepared.selection.shadowed_seqs,
        &std::collections::HashMap::new(),
    )
    .messages;
    let quote = |budget_tokens: i64| -> Option<String> {
        recent_messages(
            &replaced,
            u64::try_from(budget_tokens.max(0)).unwrap_or(0),
            &|message| deps.meter.estimate_message(message),
            deps.file_text,
            options.tool_result_limits,
            options.include_failed_tool_calls,
        )
    };
    let recent = quote(options.quote_tokens);
    let mut checkpoint_message = frame(recent.as_deref());
    let mut framed_summary_token_count = deps.meter.estimate_message(&checkpoint_message);
    let limit_tokens = u64::try_from(options.checkpoint_limit_tokens.unwrap_or(i64::MAX))
        .unwrap_or(u64::MAX)
        .min(prepared.shadowed_route_token_count);
    if recent.is_some() && framed_summary_token_count >= limit_tokens {
        checkpoint_message = frame(None);
        framed_summary_token_count = deps.meter.estimate_message(&checkpoint_message);
        let remaining = limit_tokens.saturating_sub(framed_summary_token_count);
        let shorter = quote(i64::try_from(remaining / 2).unwrap_or(i64::MAX));
        if let Some(shorter) = shorter {
            let shortened = frame(Some(&shorter));
            let shortened_token_count = deps.meter.estimate_message(&shortened);
            if shortened_token_count < limit_tokens {
                checkpoint_message = shortened;
                framed_summary_token_count = shortened_token_count;
            }
        }
    }
    if framed_summary_token_count >= prepared.shadowed_route_token_count {
        return Err((
            CompactionFailure::Other(format!(
                "summary is not smaller than the shadowed content \
                 ({framed_summary_token_count} estimated framed tokens >= {})",
                prepared.shadowed_route_token_count
            )),
            Stage::Summary,
        ));
    }
    Ok(SummarizedCompaction {
        prepared,
        result,
        checkpoint_message,
    })
}

/// Reject a summary prepared against any earlier surface relationship (dsh
/// `assertWholeSurfaceUnchanged` / `assertSelectedSpanStable`).
fn assert_stable(
    rule: StabilityRule,
    meter: &dyn MeterView,
    session: &dyn SessionView,
    prepared: &PreparedCompaction,
) -> Result<(), CompactionFailure> {
    match rule {
        StabilityRule::WholeSurface => {
            let current = meter.measure(session).map_err(CompactionFailure::Other)?;
            if current.nodes != prepared.measurement.nodes {
                return Err(CompactionFailure::SurfaceChanged(
                    "compaction: session surface changed during summarization".to_owned(),
                ));
            }
        }
        StabilityRule::SelectedSpan => {
            let current =
                validate_surface_region(session, prepared.selection.start, prepared.selection.end)
                    .map_err(|_validation| {
                        CompactionFailure::SurfaceChanged(
                            "compaction: the selected span is no longer a valid replacement \
                     target"
                                .to_owned(),
                        )
                    })?;
            if current.shadowed_seqs != prepared.selection.shadowed_seqs {
                return Err(CompactionFailure::SurfaceChanged(
                    "compaction: the selected span changed during summarization".to_owned(),
                ));
            }
            let measured = meter
                .measure(session)
                .map_err(CompactionFailure::Other)?
                .nodes[current.start_idx..=current.end_idx]
                .to_vec();
            if measured != prepared.selected_nodes {
                return Err(CompactionFailure::SurfaceChanged(
                    "compaction: the selected span was rewritten during \
                     summarization"
                        .to_owned(),
                ));
            }
        }
    }
    Ok(())
}

/// Append one completed summary record and replacement body without
/// yielding (dsh `commitCompactionBody`).
fn commit_compaction_body(
    session: &mut dyn SessionView,
    start_seq: SessionSeq,
    compaction_id: &CompactionId,
    source_command_id: Option<&str>,
    summarized: &SummarizedCompaction,
) -> Result<PendingResult, String> {
    let selection = &summarized.prepared.selection;
    let result = &summarized.result;
    let summary_data = CompactionSummaryData {
        compaction_id: compaction_id.clone(),
        source_command_id: source_command_id.map(str::to_owned),
        summary: result.summary.clone(),
        shadowed_range: ShadowedRange {
            start: selection.start,
            end: selection.end,
        },
        shadowed_seqs: selection.shadowed_seqs.clone(),
        omitted_seqs: (!summarized.prepared.omitted_seqs.is_empty())
            .then(|| summarized.prepared.omitted_seqs.clone()),
        tool_result_limits: summarized.prepared.tool_result_limits,
        shadowed_token_count: summarized.prepared.shadowed_token_count,
        provider: result.provider.clone(),
        model: result.model.clone(),
        max_tokens: result.max_tokens,
        usage: result.usage,
        raw_output: result.raw_output.clone(),
        llm_stream_call: result.llm_stream_call.then_some(fr_wire::TrueOnly),
    };
    let summary_event = append_typed(
        session,
        crate::types::event_type::SUMMARY,
        encode(&summary_data)?,
        None,
        None,
    )?;
    session.append(AppendRequest {
        type_name: event_type::USER_MESSAGE,
        data: encode(&summarized.checkpoint_message)?,
        surface_op: Some(SurfaceOp::Replace(ReplaceOp {
            op: ReplaceTag,
            start_seq: selection.start,
            end_seq: selection.end,
        })),
        source_event_seqs: Some(
            [start_seq, summary_event.seq]
                .into_iter()
                .chain(selection.shadowed_seqs.iter().copied())
                .collect(),
        ),
    })?;
    Ok(PendingResult {
        compaction_id: compaction_id.clone(),
        source_command_id: source_command_id.map(str::to_owned),
        start_seq,
        summary_seq: summary_event.seq,
        end_seq: start_seq,
        summary: summarized.result.summary.clone(),
        shadowed_range: ShadowedRange {
            start: selection.start,
            end: selection.end,
        },
        shadowed_seqs: selection.shadowed_seqs.clone(),
        shadowed_token_count: summarized.prepared.shadowed_token_count,
    })
}

/// Reconstruct the last routed request's cacheable prefix for the shadowed
/// region (dsh `buildSummarizationInput`): the system prompt held by the
/// `system/message` at surface node 0, the header's tool schemas, then the
/// region's own derived messages in surface order. The summarizer appends
/// only the compaction instruction after this, so the call is a genuine
/// prefix of the conversation and reuses the provider's KV cache.
fn build_summarization_input(
    session: &dyn SessionView,
    shadowed_seqs: &[SessionSeq],
    shortened: &std::collections::HashMap<SessionSeq, Message>,
) -> SummarizationInput {
    let header = session.request_header();
    let system = session
        .surface_nodes()
        .first()
        .copied()
        .and_then(|head_seq| system_head(session.events(), head_seq))
        .and_then(|event| derive_event_message(event).cloned());
    let region_messages = shadowed_seqs
        .iter()
        .filter_map(|seq| {
            if let Some(message) = shortened.get(seq) {
                return Some(message.clone());
            }
            // The projected value wins (the dsh `deriveEventMessage`
            // consults the committed projections first), else the raw
            // event's own derivation.
            if let Some(projected) = session.projected_message(*seq) {
                return Some(projected.clone());
            }
            event_at(session.events(), *seq)
                .and_then(derive_event_message)
                .cloned()
        })
        .collect::<Vec<Message>>();
    let mut messages = Vec::with_capacity(region_messages.len() + 1);
    if let Some(system) = system {
        messages.push(system);
    }
    messages.extend(region_messages);
    SummarizationInput {
        tools: header.and_then(|header| header.tools.clone()),
        messages,
        input_tokens: 0,
    }
}

/// Serialize one event payload object.
fn encode<T: Serialize + ?Sized>(value: &T) -> Result<serde_json::Value, String> {
    serde_json::to_value(value).map_err(|error| format!("compaction event encode failed: {error}"))
}

fn staged(
    result: Result<serde_json::Value, String>,
) -> Result<serde_json::Value, (CompactionFailure, Stage)> {
    result.map_err(|message| (CompactionFailure::Other(message), Stage::Summary))
}

/// Append one typed event with optional surface metadata.
fn append_typed(
    session: &mut dyn SessionView,
    type_name: &str,
    data: serde_json::Value,
    surface_op: Option<SurfaceOp>,
    source_event_seqs: Option<Vec<SessionSeq>>,
) -> Result<SessionEvent, String> {
    session.append(AppendRequest {
        type_name,
        data,
        surface_op,
        source_event_seqs,
    })
}

#[cfg(test)]
mod tests;
