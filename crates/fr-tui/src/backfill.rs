// Rust guideline compliant 2026-11-13
//! Boot-time transcript backfill for adopted sessions (PRD 18.2
//! session-restore display; the dsh ui-tui boot `rebuildTranscript(true)`
//! replay, tui@7248b5ec8f index.ts:975-994).
//!
//! An adopted session boots with an empty timeline; this module reads the
//! session's full durable log through the live session-persistence
//! `SESSION_READ` face (the Q107-A wire read face) and folds it into the
//! model before any task submission or live event consumption. A stored
//! session not attached to this process (the `/resume` picker's target)
//! refuses the live face with `not live in this store`; that one refusal
//! falls back to the durable `PERSISTED_COLD_READ` face, mirroring the
//! session-title and session-query live-then-cold reads. Every append-origin event
//! stays visible — messages shadowed by a compaction checkpoint included,
//! the dsh `session.events` snapshot semantics — and replacement-surface
//! events render nothing through the gate that lives in
//! [`crate::model::Model::apply_event`], so the live listener and this
//! replay share one folding semantic. The replay-only discipline is the
//! orphan filter: a `tool/call` or `tool/result` whose call id no
//! append-origin assistant message advertises renders nothing (the dsh
//! `transcriptToolCallIds` pairing; live folding never applies it, because
//! only a loaded log can meet an orphan). The restored-goal fold strictly
//! decodes the goal-source user messages the dsh goal group logs
//! (packages/goal/goal/src/fold.ts); with no goal provider mounted, fr logs
//! never carry them and the restore notice is unreachable — a dormant seam
//! that activates when the goal feature lands (PRD 19.2 item 45 backlog).

use std::collections::HashSet;

use fr_wire::content::{ContentBlock, KnownContentBlock};
use fr_wire::event::{SessionEvent, SessionEventData, SurfaceOp};
use fr_wire::message::{KnownMessage, KnownMessageSource, Message, MessageSource};
use fr_wire::services::{llm, session_persistence, session_title};
use serde_json::{Map, Value, json};

use crate::model::{Block, Level, Model, Notice, tool_call_id_of};
use crate::plugin_shell::HostLink;

/// The goal-change record version this decoder accepts (the dsh
/// `GOAL_CHANGE_VERSION`, packages/goal/goal/src/runtime.ts).
pub(crate) const GOAL_CHANGE_VERSION: u64 = 1;

/// The dsh goal-source kind tag inside a user message source.
const GOAL_SOURCE_KIND: &str = "goal";

/// The marker wrapping the model-visible goal state payload.
const GOAL_STATE_TAG: &str = "<goal_state>";
/// The closing marker wrapping the model-visible goal state payload.
const GOAL_STATE_TAG_END: &str = "</goal_state>";

/// Reads one session's full log through the paged persistence read faces.
///
/// The live `SESSION_READ` face answers a session attached to this process
/// and refuses a detached stored session with the store's own
/// `is not live in this store` wording; only that refusal falls back to the
/// durable `PERSISTED_COLD_READ` face. Both reads page under the 16 MiB
/// ABI reply ceiling. Every other failure is fail-closed: the launch aborts
/// instead of entering the loop.
///
/// # Errors
///
/// Returns the `session cannot be loaded: ...` refusal text.
pub(crate) fn read_session_log(
    link: &HostLink,
    session_id: &str,
) -> Result<Vec<SessionEvent>, String> {
    read_session_log_data(link, session_id).map(|log| log.events)
}

/// One read session log plus the envelope metadata prompt import needs.
pub(crate) struct SessionLogRead {
    /// The complete durable event log in ascending order.
    pub(crate) events: Vec<SessionEvent>,
    /// Number of leading events inherited from a fork parent.
    pub(crate) inherited_event_count: usize,
    /// The header's recorded workspace cwd, when present.
    pub(crate) header_cwd: Option<String>,
}

/// Reads one session's full log and its envelope metadata.
///
/// # Errors
///
/// Returns the `session cannot be loaded: ...` refusal text.
pub(crate) fn read_session_log_data(
    link: &HostLink,
    session_id: &str,
) -> Result<SessionLogRead, String> {
    let fail = |error: String| format!("session cannot be loaded: {error}");
    let mut require = |method: u32, payload: &[u8]| {
        link.require(session_persistence::SERVICE_NAME, method, payload)
    };
    let log = match fr_wire::session_read::read_live_log(session_id, &mut require).map_err(fail)? {
        Some(log) => log,
        None => fr_wire::session_read::read_cold_log(session_id, &mut require)
            .map_err(fail)?
            .ok_or_else(|| fail("the read reply carries no events".to_owned()))?,
    };
    let inherited_event_count = usize::try_from(log.inherited_event_count).unwrap_or(usize::MAX);
    let header_cwd = log
        .header
        .as_ref()
        .and_then(|header| header.get("cwd"))
        .and_then(serde_json::Value::as_str)
        .filter(|cwd| !cwd.trim().is_empty())
        .map(str::to_owned);
    let events = log
        .events
        .into_iter()
        .map(|event| serde_json::from_value(event).map_err(|error| fail(error.to_string())))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(SessionLogRead {
        events,
        inherited_event_count,
        header_cwd,
    })
}

/// The registered provider route ids (the dsh `llm.listProviders` reply).
fn registered_providers(link: &HostLink) -> Result<Vec<String>, String> {
    let reply = link.require(
        llm::SERVICE_NAME,
        llm::METHOD_LIST_PROVIDERS,
        &json!({}).to_string().into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply).map_err(|error| error.to_string())?;
    Ok(value
        .get("providers")
        .and_then(Value::as_array)
        .map(|providers| {
            providers
                .iter()
                .filter_map(|provider| {
                    provider
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .collect()
        })
        .unwrap_or_default())
}

/// The folded session title, when the title service holds one (`{id}` →
/// `{snapshot}` or `{}`; the snapshot's `title` is the normalized text).
pub(crate) fn fetch_title(link: &HostLink, session_id: &str) -> Result<Option<String>, String> {
    let reply = link.require(
        session_title::SERVICE_NAME,
        session_title::METHOD_GET,
        &json!({ "id": session_id }).to_string().into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply).map_err(|error| error.to_string())?;
    Ok(value
        .get("snapshot")
        .and_then(|snapshot| snapshot.get("title"))
        .and_then(Value::as_str)
        .map(str::to_owned))
}

/// The route's declared metadata (`{provider, model}` → the
/// `RESOLVE_MODEL_INFO` reply document).
fn fetch_route_info(link: &HostLink, provider: &str, model_id: &str) -> Result<Value, String> {
    let reply = link.require(
        llm::SERVICE_NAME,
        llm::METHOD_RESOLVE_MODEL_INFO,
        &json!({ "provider": provider, "model": model_id })
            .to_string()
            .into_bytes(),
    )?;
    serde_json::from_slice(&reply).map_err(|error| error.to_string())
}

/// The declared context window in one route-info document.
fn context_window_of(value: &Value) -> Option<u64> {
    value
        .get("context")
        .and_then(|context| context.get("contextWindow"))
        .and_then(Value::as_u64)
}

/// The declared default reasoning effort in one route-info document.
fn default_effort_of(value: &Value) -> Option<String> {
    value
        .pointer("/reasoning/defaultEffort")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Resolves the route's declared context window (the footer `ctx %`
/// denominator) and default reasoning effort (the composer border colour and
/// footer `effort` segment) into the model, filling each missing value from
/// one metadata read. Degrades silently: a route that declares none keeps the
/// segment hidden rather than failing the boot or fabricating a default.
///
/// The effort resolution matters at boot and after `/clear`/`/model` without
/// an explicit effort: without it the model carries `None`, the border uses
/// the dim/none colour, and the default route looks colourless until the
/// operator picks an effort explicitly even though the adapter applies its
/// own default (for example `high`).
pub(crate) fn resolve_route_info(link: &HostLink, model: &mut Model) {
    if model.ctx_window != 0 && model.reasoning_effort.is_some() {
        return;
    }
    let (Some(provider), Some(model_id)) = (model.provider.clone(), model.model.clone()) else {
        return;
    };
    let Ok(value) = fetch_route_info(link, &provider, &model_id) else {
        return;
    };
    if model.ctx_window == 0
        && let Some(window) = context_window_of(&value)
    {
        model.ctx_window = window;
    }
    if model.reasoning_effort.is_none()
        && let Some(effort) = default_effort_of(&value)
    {
        model.reasoning_effort = Some(effort);
    }
}

/// Reads the `contextPressure` projection through the projections relay,
/// then materializes it with the token-meter owner's view. `None` when the
/// unit has not published a cell yet or either face refused.
pub(crate) fn fetch_context_pressure(
    link: &HostLink,
    session: &str,
) -> Option<(u64, Option<u64>, Option<u64>)> {
    use fr_wire::services::{session_projections, token_meter};
    let state_reply = link
        .require(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            &json!({ "id": session, "key": "contextPressure" })
                .to_string()
                .into_bytes(),
        )
        .ok()?;
    let state_value: Value = serde_json::from_slice(&state_reply).ok()?;
    let state = state_value.get("state").filter(|state| !state.is_null())?;
    let view_reply = link
        .require(
            token_meter::SERVICE_NAME,
            token_meter::METHOD_VIEW_CONTEXT_PRESSURE,
            &json!({ "state": state }).to_string().into_bytes(),
        )
        .ok()?;
    let view: Value = serde_json::from_slice(&view_reply).ok()?;
    let value = view.get("value").unwrap_or(&view);
    let pressure = value.get("pressureTokens").and_then(Value::as_u64);
    let projected = value.get("projectedTokens").and_then(Value::as_u64);
    let window = value.get("contextWindow").and_then(Value::as_u64);
    Some((pressure?, projected, window))
}

/// Reads the token-meter measurement total: the exact numerator automatic
/// compaction compares against its threshold. `None` when the service
/// refused or answered without `totalTokens`.
pub(crate) fn fetch_context_measure(link: &HostLink, session: &str) -> Option<u64> {
    let reply = link
        .require(
            fr_wire::services::token_meter::SERVICE_NAME,
            fr_wire::services::token_meter::METHOD_MEASURE,
            &json!({ "id": session, "includeNodes": false })
                .to_string()
                .into_bytes(),
        )
        .ok()?;
    let value: Value = serde_json::from_slice(&reply).ok()?;
    value.get("totalTokens").and_then(Value::as_u64)
}

/// Resolves the footer context numerator from the token-meter measurement,
/// falling back to the `contextPressure` projection when the measurement
/// face is unavailable. A missing projection leaves the provider-usage
/// fallback intact.
pub(crate) fn resolve_context_pressure(link: &HostLink, model: &mut Model) {
    if let Some(total) = fetch_context_measure(link, &model.session_id) {
        model.ctx_measured = Some(total);
        return;
    }
    if let Some((pressure, projected, window)) = fetch_context_pressure(link, &model.session_id) {
        model.ctx_pressure = Some(pressure);
        model.ctx_projected = projected;
        if model.ctx_window == 0
            && let Some(window) = window
        {
            model.ctx_window = window;
        }
    }
}

/// The latest logged model route: the last `request/header` config, else the
/// last committed assistant message's source route (the dsh `resumeRoute`).
#[must_use]
pub(crate) fn fold_route(events: &[SessionEvent]) -> Option<(String, String)> {
    let header = events.iter().rev().find_map(|event| match &event.data {
        SessionEventData::RequestHeader(data) => Some((
            data.header.config.provider.clone(),
            data.header.config.model.clone(),
        )),
        _ => None,
    });
    header.or_else(|| {
        events.iter().rev().find_map(|event| match &event.data {
            SessionEventData::AssistantMessage(data) => match &data.message {
                Message::Known(known) => match known.as_ref() {
                    KnownMessage::Assistant {
                        source:
                            MessageSource::Known(KnownMessageSource::Model {
                                provider, model, ..
                            }),
                        ..
                    } => Some((provider.clone(), model.clone())),
                    _ => None,
                },
                Message::Other(_) => None,
            },
            _ => None,
        })
    })
}

/// The call ids whose owning assistant message is append-origin (the dsh
/// `transcriptToolCallIds`, chat/helpers.ts:92): the replay-pairing set.
#[must_use]
pub(crate) fn transcript_call_ids(events: &[SessionEvent]) -> HashSet<String> {
    let mut ids = HashSet::new();
    for event in events {
        if !matches!(event.surface_op, Some(SurfaceOp::Append(_))) {
            continue;
        }
        let SessionEventData::AssistantMessage(data) = &event.data else {
            continue;
        };
        let Message::Known(known) = &data.message else {
            continue;
        };
        let KnownMessage::Assistant { content, .. } = known.as_ref() else {
            continue;
        };
        for block in content {
            if let ContentBlock::Known(KnownContentBlock::ToolCall { id, .. }) = block {
                ids.insert(id.0.clone());
            }
        }
    }
    ids
}

/// Whether one tool-traffic event is an orphan: its call id is not paired
/// with any append-origin assistant message.
fn is_orphan(event: &SessionEvent, paired: &HashSet<String>) -> bool {
    match &event.data {
        SessionEventData::ToolCall(data) => !paired.contains(&data.call_id.0),
        SessionEventData::ToolResult(data) => {
            !tool_call_id_of(&data.message).is_some_and(|id| paired.contains(&id.0))
        }
        _ => false,
    }
}

/// Replays one loaded log slice into the model: the boot backfill. The
/// replacement-surface gate is `Model::apply_event` itself; the orphan
/// filter is the replay-boundary discipline only.
///
/// # Errors
///
/// A malformed goal-source message fails the launch loudly (the dsh strict
/// goal fold semantics); the caller aborts the boot.
pub(crate) fn replay(model: &mut Model, events: &[SessionEvent]) -> Result<(), String> {
    let paired = transcript_call_ids(events);
    for event in events {
        if is_orphan(event, &paired) {
            continue;
        }
        model.apply_event(event);
    }
    if let Some(goal) = fold_goal(events)? {
        model.goal_phase = Some(goal.phase.as_str().to_owned());
        if goal.phase != GoalPhase::Complete {
            model.blocks.push(Block::Notice(Notice {
                text: format!(
                    "Goal restored ({}) with automatic continuation disarmed. \
                     Human confirmation is required; send “继续” or run /goal resume.",
                    goal.phase.as_str(),
                ),
                level: Level::Info,
            }));
        }
    }
    Ok(())
}

/// The adopted-session boot sequence: read the log, preflight the recorded
/// route against the registered providers, replay the transcript, and read
/// the session title. A fresh session (`None`) performs no read at all.
///
/// # Errors
///
/// Any read failure, unregistered route, or malformed goal record fails the
/// launch (the caller turns it into the stderr line and exit 1).
pub(crate) fn boot_backfill(
    link: &HostLink,
    model: &mut Model,
    session_id: Option<&str>,
) -> Result<(), String> {
    let Some(session_id) = session_id else {
        return Ok(());
    };
    let log = read_session_log_data(link, session_id)?;
    if let Some((provider, model_id)) = fold_route(&log.events) {
        let providers = registered_providers(link)?;
        if !providers.iter().any(|registered| registered == &provider) {
            return Err(format!(
                "session is complete, but route is currently unavailable ({provider}/{model_id})"
            ));
        }
        if let Ok(value) = fetch_route_info(link, &provider, &model_id)
            && let Some(window) = context_window_of(&value)
        {
            model.ctx_window = window;
        }
    }
    replay(model, &log.events)?;
    let initial_cwd = log.header_cwd.clone().unwrap_or_else(|| model.cwd.clone());
    crate::history::import_session(
        model,
        session_id,
        &log.events,
        &initial_cwd,
        log.inherited_event_count,
    );
    if let Some(title) = fetch_title(link, session_id)? {
        model.title = Some(title);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// The restored-goal fold: a strict port of the dsh goal replay decoder
// (packages/goal/goal/src/fold.ts at tui@7248b5ec8f). Goal state changes ride
// round-zero goal-sourced `user/message` events carrying the complete change
// in their source; positive rounds are admitted continuation prompts.
// Malformed records fail replay loudly instead of being skipped.
// ---------------------------------------------------------------------------

/// The four goal phases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GoalPhase {
    /// The goal is running.
    Active,
    /// The goal is paused by the user.
    Paused,
    /// The goal is blocked by a failure.
    Blocked,
    /// The goal reached its objective.
    Complete,
}

impl GoalPhase {
    /// The wire phase string.
    const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Blocked => "blocked",
            Self::Complete => "complete",
        }
    }

    /// Parses one wire phase string.
    fn parse(value: &str) -> Option<Self> {
        match value {
            "active" => Some(Self::Active),
            "paused" => Some(Self::Paused),
            "blocked" => Some(Self::Blocked),
            "complete" => Some(Self::Complete),
            _ => None,
        }
    }
}

/// The six snapshot operations (the dsh `GoalOperation` minus `clear`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GoalOperation {
    /// Establishes the first revision.
    Create,
    /// Replaces the objective or round budget in place.
    Edit,
    /// Active → paused.
    Pause,
    /// Any live phase → active, arming the next round.
    Resume,
    /// Any live phase → complete.
    Complete,
    /// Active → blocked with an explanation.
    Block,
}

impl GoalOperation {
    /// The wire operation string.
    const fn as_str(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Edit => "edit",
            Self::Pause => "pause",
            Self::Resume => "resume",
            Self::Complete => "complete",
            Self::Block => "block",
        }
    }

    /// Parses one snapshot-operation string (`clear` is handled separately).
    fn parse(value: &str) -> Option<Self> {
        match value {
            "create" => Some(Self::Create),
            "edit" => Some(Self::Edit),
            "pause" => Some(Self::Pause),
            "resume" => Some(Self::Resume),
            "complete" => Some(Self::Complete),
            "block" => Some(Self::Block),
            _ => None,
        }
    }
}

/// One decoded goal snapshot.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GoalSnapshot {
    /// Stable goal identity.
    id: String,
    /// Monotonic revision, starting at one.
    revision: u64,
    /// The normalized non-empty objective.
    objective: String,
    /// The current phase.
    phase: GoalPhase,
    /// The round budget.
    max_goal_rounds: u64,
    /// The blocker explanation, present exactly in the blocked phase.
    blocked_reason: Option<(String, String)>,
}

/// One decoded durable goal mutation.
#[derive(Debug, Clone, PartialEq)]
enum GoalChange {
    /// A complete snapshot change (create/edit/pause/resume/complete/block).
    Snapshot {
        /// The operation this change applies.
        operation: GoalOperation,
        /// The post-change snapshot.
        goal: GoalSnapshot,
        /// The rounds admitted when this change landed.
        rounds_started: u64,
        /// The goal's creation timestamp.
        created_at: u64,
        /// This change's timestamp.
        updated_at: u64,
    },
    /// The clear tombstone.
    Clear {
        /// The cleared goal id.
        id: String,
        /// The cleared goal revision.
        revision: u64,
        /// The clear timestamp.
        cleared_at: u64,
    },
}

impl GoalChange {
    /// The `(id, revision)` identity this change carries (the dsh
    /// `goalChangeRef`).
    fn reference(&self) -> (&str, u64) {
        match self {
            Self::Snapshot { goal, .. } => (&goal.id, goal.revision),
            Self::Clear { id, revision, .. } => (id, *revision),
        }
    }
}

/// The mutable replay accumulator (the dsh `GoalFoldState`).
#[derive(Debug, Default)]
struct GoalFoldState {
    /// The current snapshot, when a goal stands.
    goal: Option<GoalSnapshot>,
    /// Rounds admitted so far.
    rounds_started: u64,
    /// The current goal's creation timestamp.
    created_at: Option<u64>,
    /// The last change's timestamp.
    updated_at: Option<u64>,
    /// Every goal id ever created (no resurrection).
    seen_goal_ids: HashSet<String>,
}

/// Requires one JSON record.
fn as_record(value: &Value) -> Option<&Map<String, Value>> {
    value.as_object()
}

/// Requires one non-negative safe-integer field.
fn non_negative_int(record: &Map<String, Value>, key: &str, label: &str) -> Result<u64, String> {
    record
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("goal change {label} must be a non-negative safe integer"))
}

/// Requires one positive safe-integer field.
fn positive_int(record: &Map<String, Value>, key: &str, label: &str) -> Result<u64, String> {
    record
        .get(key)
        .and_then(Value::as_u64)
        .filter(|value| *value >= 1)
        .ok_or_else(|| format!("goal change {label} must be a positive safe integer"))
}

/// Requires one non-empty normalized string field.
fn normalized_string(
    record: &Map<String, Value>,
    key: &str,
    label: &str,
) -> Result<String, String> {
    let value = record
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("goal change {label} must be a non-empty string"))?;
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed != value {
        return Err(format!(
            "goal change {label} must be non-empty and normalized"
        ));
    }
    Ok(value.to_owned())
}

/// Requires one non-empty plain string field with a custom diagnostic.
fn non_empty_string(
    record: &Map<String, Value>,
    key: &str,
    message: &str,
) -> Result<String, String> {
    record
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| message.to_owned())
}

/// Whether one string is lower-kebab-case (the dsh
/// `^[a-z][a-z0-9]*(?:-[a-z0-9]+)*$`).
fn is_lower_kebab(value: &str) -> bool {
    let mut segments = value.split('-');
    let Some(first) = segments.next() else {
        return false;
    };
    if first.is_empty() || !first.chars().all(|c| c.is_ascii_lowercase()) {
        return false;
    }
    segments.all(|segment| {
        !segment.is_empty()
            && segment
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    })
}

/// Requires the record's key set to equal `expected` exactly (order-free).
fn exact_keys(record: &Map<String, Value>, expected: &[&str], message: &str) -> Result<(), String> {
    let mut actual: Vec<&str> = record.keys().map(String::as_str).collect();
    actual.sort_unstable();
    let mut expected: Vec<&str> = expected.to_vec();
    expected.sort_unstable();
    if actual == expected {
        Ok(())
    } else {
        Err(message.to_owned())
    }
}

/// Decodes one canonical blocker explanation.
fn decode_block_reason(record: &Map<String, Value>) -> Result<(String, String), String> {
    exact_keys(
        record,
        &["code", "message"],
        "goal change goal.blockedReason has an invalid shape",
    )?;
    let code = non_empty_string(
        record,
        "code",
        "goal change goal.blockedReason.code must be lower-kebab-case",
    )?;
    if !is_lower_kebab(&code) {
        return Err("goal change goal.blockedReason.code must be lower-kebab-case".to_owned());
    }
    let message = normalized_string(record, "message", "goal.blockedReason.message").map_err(
        |_diagnostic| {
            "goal change goal.blockedReason.message must be non-empty and normalized".to_owned()
        },
    )?;
    Ok((code, message))
}

/// Decodes one goal snapshot with the phase-dependent exact key set.
fn decode_snapshot(record: &Map<String, Value>) -> Result<GoalSnapshot, String> {
    let id = non_empty_string(
        record,
        "id",
        "goal change goal.id must be a non-empty string",
    )?;
    let objective =
        normalized_string(record, "objective", "goal.objective").map_err(|_diagnostic| {
            "goal change goal.objective must be non-empty and normalized".to_owned()
        })?;
    let phase = record
        .get("phase")
        .and_then(Value::as_str)
        .and_then(GoalPhase::parse)
        .ok_or_else(|| "goal change goal.phase is invalid".to_owned())?;
    let revision = positive_int(record, "revision", "goal.revision")?;
    let max_goal_rounds = positive_int(record, "maxGoalRounds", "goal.maxGoalRounds")?;
    let blocked_reason = if phase == GoalPhase::Blocked {
        exact_keys(
            record,
            &[
                "blockedReason",
                "id",
                "maxGoalRounds",
                "objective",
                "phase",
                "revision",
            ],
            "goal change goal has an invalid shape",
        )?;
        let reason = record
            .get("blockedReason")
            .and_then(as_record)
            .ok_or_else(|| "goal change goal.blockedReason has an invalid shape".to_owned())?;
        Some(decode_block_reason(reason)?)
    } else {
        exact_keys(
            record,
            &["id", "maxGoalRounds", "objective", "phase", "revision"],
            "goal change goal has an invalid shape",
        )?;
        None
    };
    Ok(GoalSnapshot {
        id,
        revision,
        objective,
        phase,
        max_goal_rounds,
        blocked_reason,
    })
}

/// Decodes one value that declares itself a goal change; unrelated values
/// return `None`, malformed changes fail loudly (the dsh `decodeGoalChange`).
fn decode_goal_change(value: &Value) -> Result<Option<GoalChange>, String> {
    let Some(record) = as_record(value) else {
        return Ok(None);
    };
    if record.get("kind").and_then(Value::as_str) != Some("goal/change") {
        return Ok(None);
    }
    if record.get("version").and_then(Value::as_u64) != Some(GOAL_CHANGE_VERSION) {
        let version = record
            .get("version")
            .map_or_else(|| "absent".to_owned(), Value::to_string);
        return Err(format!("unsupported goal change version {version}"));
    }
    if record.get("operation").and_then(Value::as_str) == Some("clear") {
        exact_keys(
            record,
            &["cleared", "clearedAt", "kind", "operation", "version"],
            "goal clear change has an invalid shape",
        )?;
        let cleared = record
            .get("cleared")
            .and_then(as_record)
            .ok_or_else(|| "goal clear tombstone has an invalid shape".to_owned())?;
        exact_keys(
            cleared,
            &["id", "revision"],
            "goal clear tombstone has an invalid shape",
        )?;
        let id = non_empty_string(
            cleared,
            "id",
            "goal clear tombstone id must be a non-empty string",
        )?;
        let revision = positive_int(cleared, "revision", "cleared.revision")?;
        let cleared_at = non_negative_int(record, "clearedAt", "clearedAt")?;
        return Ok(Some(GoalChange::Clear {
            id,
            revision,
            cleared_at,
        }));
    }
    let operation = record
        .get("operation")
        .and_then(Value::as_str)
        .and_then(GoalOperation::parse)
        .ok_or_else(|| "goal change operation is invalid".to_owned())?;
    exact_keys(
        record,
        &[
            "createdAt",
            "goal",
            "kind",
            "operation",
            "roundsStarted",
            "updatedAt",
            "version",
        ],
        "goal snapshot change has an invalid shape",
    )?;
    let created_at = non_negative_int(record, "createdAt", "createdAt")?;
    let updated_at = non_negative_int(record, "updatedAt", "updatedAt")?;
    if updated_at < created_at {
        return Err("goal change updatedAt cannot precede createdAt".to_owned());
    }
    let goal = record
        .get("goal")
        .and_then(as_record)
        .ok_or_else(|| "goal change goal must be a record".to_owned())?;
    let goal = decode_snapshot(goal)?;
    let rounds_started = non_negative_int(record, "roundsStarted", "roundsStarted")?;
    Ok(Some(GoalChange::Snapshot {
        operation,
        goal,
        rounds_started,
        created_at,
        updated_at,
    }))
}

/// Requires two snapshots to retain the fields only `edit` may replace.
fn require_same_definition(
    current: &GoalSnapshot,
    next: &GoalSnapshot,
    operation: GoalOperation,
) -> Result<(), String> {
    if next.objective != current.objective || next.max_goal_rounds != current.max_goal_rounds {
        return Err(format!(
            "goal {} cannot change objective or maxGoalRounds",
            operation.as_str()
        ));
    }
    Ok(())
}

/// Requires one exact next revision of the current goal.
fn require_next_revision(
    current: &GoalSnapshot,
    id: &str,
    revision: u64,
    operation: GoalOperation,
) -> Result<(), String> {
    if id != current.id || revision != current.revision + 1 {
        return Err(format!(
            "goal {} must advance the current goal by one revision",
            operation.as_str()
        ));
    }
    Ok(())
}

/// Validates one non-create snapshot operation against the projection.
fn validate_snapshot_transition(
    state: &GoalFoldState,
    current: &GoalSnapshot,
    operation: GoalOperation,
    next: &GoalSnapshot,
    rounds_started: u64,
    created_at: u64,
    updated_at: u64,
) -> Result<(), String> {
    require_next_revision(current, &next.id, next.revision, operation)?;
    let state_updated_at = state
        .updated_at
        .ok_or_else(|| "current goal fold lacks updatedAt".to_owned())?;
    if Some(created_at) != state.created_at
        || updated_at < state_updated_at
        || rounds_started != state.rounds_started
    {
        return Err(format!(
            "goal {} does not preserve the current counters and timestamps",
            operation.as_str()
        ));
    }
    match operation {
        GoalOperation::Edit => {
            if next.phase != current.phase || next.blocked_reason != current.blocked_reason {
                return Err("goal edit cannot change phase or blocked reason".to_owned());
            }
        }
        GoalOperation::Pause => {
            require_same_definition(current, next, GoalOperation::Pause)?;
            if current.phase != GoalPhase::Active || next.phase != GoalPhase::Paused {
                return Err("goal pause has an invalid phase transition".to_owned());
            }
        }
        GoalOperation::Resume => {
            require_same_definition(current, next, GoalOperation::Resume)?;
            let resumable = matches!(
                current.phase,
                GoalPhase::Active | GoalPhase::Paused | GoalPhase::Blocked
            );
            if !resumable
                || next.phase != GoalPhase::Active
                || state.rounds_started >= next.max_goal_rounds
            {
                return Err(
                    "goal resume has an invalid phase transition or exhausted round budget"
                        .to_owned(),
                );
            }
        }
        GoalOperation::Complete => {
            require_same_definition(current, next, GoalOperation::Complete)?;
            if current.phase == GoalPhase::Complete || next.phase != GoalPhase::Complete {
                return Err("goal complete has an invalid phase transition".to_owned());
            }
        }
        GoalOperation::Block => {
            require_same_definition(current, next, GoalOperation::Block)?;
            if current.phase != GoalPhase::Active || next.phase != GoalPhase::Blocked {
                return Err("goal block has an invalid phase transition".to_owned());
            }
        }
        GoalOperation::Create => {
            return Err("goal create cannot be validated as a current-goal transition".to_owned());
        }
    }
    Ok(())
}

/// Validates and applies one decoded change to the accumulator (the dsh
/// `applyGoalChange`).
fn apply_goal_change(state: &mut GoalFoldState, change: GoalChange) -> Result<(), String> {
    match change {
        GoalChange::Clear {
            id,
            revision,
            cleared_at,
        } => {
            let current = state
                .goal
                .as_ref()
                .ok_or_else(|| "goal clear requires a current goal".to_owned())?;
            require_next_revision(current, &id, revision, GoalOperation::Create).map_err(
                |_diagnostic| "goal clear must advance the current goal by one revision".to_owned(),
            )?;
            let updated_at = state
                .updated_at
                .ok_or_else(|| "current goal fold lacks updatedAt".to_owned())?;
            if cleared_at < updated_at {
                return Err(
                    "goal clear timestamp cannot precede the current goal update".to_owned(),
                );
            }
            state.goal = None;
            state.rounds_started = 0;
            state.created_at = None;
            state.updated_at = None;
        }
        GoalChange::Snapshot {
            operation,
            goal,
            rounds_started,
            created_at,
            updated_at,
        } => {
            if operation == GoalOperation::Create {
                let fresh = goal.revision == 1
                    && goal.phase == GoalPhase::Active
                    && rounds_started == 0
                    && !state
                        .goal
                        .as_ref()
                        .is_some_and(|current| current.phase != GoalPhase::Complete)
                    && !state.seen_goal_ids.contains(&goal.id);
                if !fresh {
                    return Err(
                        "goal create requires a fresh active revision-one goal with zero rounds"
                            .to_owned(),
                    );
                }
                state.seen_goal_ids.insert(goal.id.clone());
            } else {
                let current = state.goal.as_ref().ok_or_else(|| {
                    format!("goal {} requires a current goal", operation.as_str())
                })?;
                validate_snapshot_transition(
                    state,
                    current,
                    operation,
                    &goal,
                    rounds_started,
                    created_at,
                    updated_at,
                )?;
            }
            state.goal = Some(goal);
            state.rounds_started = rounds_started;
            state.created_at = Some(created_at);
            state.updated_at = Some(updated_at);
        }
    }
    Ok(())
}

/// The model-visible payload a goal change renders into the transcript.
#[must_use]
fn rendered_goal_payload(change: &GoalChange) -> Value {
    match change {
        GoalChange::Clear {
            id,
            revision,
            cleared_at,
        } => json!({
            "cleared": { "id": id, "revision": revision },
            "clearedAt": cleared_at,
        }),
        GoalChange::Snapshot {
            goal,
            rounds_started,
            created_at,
            updated_at,
            ..
        } => json!({
            "goal": snapshot_payload(goal),
            "roundsStarted": rounds_started,
            "createdAt": created_at,
            "updatedAt": updated_at,
        }),
    }
}

/// The wire payload of one snapshot (camelCase; the blocked reason present
/// exactly in the blocked phase).
fn snapshot_payload(goal: &GoalSnapshot) -> Value {
    let mut payload = Map::new();
    payload.insert("id".to_owned(), json!(goal.id));
    payload.insert("revision".to_owned(), json!(goal.revision));
    payload.insert("objective".to_owned(), json!(goal.objective));
    payload.insert("phase".to_owned(), json!(goal.phase.as_str()));
    payload.insert("maxGoalRounds".to_owned(), json!(goal.max_goal_rounds));
    if let Some((code, message)) = &goal.blocked_reason {
        payload.insert(
            "blockedReason".to_owned(),
            json!({ "code": code, "message": message }),
        );
    }
    Value::Object(payload)
}

/// Whether one user message's content is exactly the rendered goal state
/// block for `change` (the structured twin of the dsh stringify comparison:
/// key-order-free, value-exact).
fn goal_content_matches(message: &Message, change: &GoalChange) -> bool {
    let Message::Known(known) = message else {
        return false;
    };
    let [ContentBlock::Known(KnownContentBlock::Text { text })] = known.content() else {
        return false;
    };
    let Some(inner) = text
        .strip_prefix(GOAL_STATE_TAG)
        .and_then(|rest| rest.strip_suffix(GOAL_STATE_TAG_END))
    else {
        return false;
    };
    matches!(
        serde_json::from_str::<Value>(inner),
        Ok(logged) if logged == rendered_goal_payload(change)
    )
}

/// The raw source map of one user message: the untagged fallback source of a
/// known envelope, or the `source` field of a foreign envelope.
fn user_source_record(message: &Message) -> Option<&Map<String, Value>> {
    match message {
        Message::Known(known) => match known.as_ref() {
            KnownMessage::User {
                source: MessageSource::Other(map),
                ..
            } => Some(map),
            _ => None,
        },
        Message::Other(raw) => raw.get("source").and_then(Value::as_object),
    }
}

/// The first content block's text of one user message (the dsh
/// `const [block] = event.data.content` probe).
fn first_user_text(message: &Message) -> Option<&str> {
    let Message::Known(known) = message else {
        return None;
    };
    match known.content().first()? {
        ContentBlock::Known(KnownContentBlock::Text { text }) => Some(text),
        _ => None,
    }
}

/// The non-goal-source probe: a `<goal_state>`-led body without a goal
/// source fails the attribution check (the dsh decodeGoalEvent mismatch arm).
fn goal_attribution_probe(message: &Message, seq: u64) -> Result<(), String> {
    if first_user_text(message).is_some_and(|text| text.starts_with(GOAL_STATE_TAG)) {
        return Err(format!(
            "goal change at session event {seq} has mismatched source attribution"
        ));
    }
    Ok(())
}

/// Applies one session event to the goal accumulator (the dsh
/// `applyGoalEvent`): round-zero goal sources fold their change, positive
/// rounds must be the next admitted round of the active goal, and a
/// `<goal_state>` body without a goal source fails the attribution check.
fn apply_goal_event(state: &mut GoalFoldState, event: &SessionEvent) -> Result<(), String> {
    let SessionEventData::UserMessage(message) = &event.data else {
        return Ok(());
    };
    let Some(source) = user_source_record(message) else {
        return goal_attribution_probe(message, event.seq.get());
    };
    if source.get("kind").and_then(Value::as_str) != Some(GOAL_SOURCE_KIND) {
        return goal_attribution_probe(message, event.seq.get());
    }
    let goal_id = non_empty_string(source, "goalId", "goal message source is invalid")?;
    let revision = source
        .get("revision")
        .and_then(Value::as_u64)
        .filter(|value| *value >= 1)
        .ok_or_else(|| "goal message source is invalid".to_owned())?;
    let round = source
        .get("round")
        .and_then(Value::as_u64)
        .ok_or_else(|| "goal message source is invalid".to_owned())?;
    if round == 0 {
        let decoded = source
            .get("change")
            .ok_or_else(|| {
                format!(
                    "goal change at session event {} lacks source change data",
                    event.seq.get()
                )
            })
            .and_then(decode_goal_change)?;
        let Some(change) = decoded else {
            return Err(format!(
                "goal change at session event {} lacks source change data",
                event.seq.get()
            ));
        };
        let (change_id, change_revision) = change.reference();
        if goal_id != change_id || revision != change_revision {
            return Err(format!(
                "goal change at session event {} has mismatched source attribution",
                event.seq.get()
            ));
        }
        if !goal_content_matches(message, &change) {
            return Err(format!(
                "goal change at session event {} has mismatched model-visible content",
                event.seq.get()
            ));
        }
        apply_goal_change(state, change)
    } else {
        let Some(current) = state.goal.as_ref() else {
            return Err(format!(
                "goal round at session event {} is not the next admitted round of the active goal",
                event.seq.get()
            ));
        };
        if current.phase != GoalPhase::Active
            || goal_id != current.id
            || revision != current.revision
            || round != state.rounds_started + 1
            || round > current.max_goal_rounds
        {
            return Err(format!(
                "goal round at session event {} is not the next admitted round of the active goal",
                event.seq.get()
            ));
        }
        state.rounds_started = round;
        Ok(())
    }
}

/// Folds the durable goal projection from a log slice (the dsh `foldGoal`).
/// `Ok(None)` leaves no current goal.
///
/// # Errors
///
/// A malformed or misattributed goal record fails replay loudly.
pub(crate) fn fold_goal(events: &[SessionEvent]) -> Result<Option<GoalSnapshot>, String> {
    let mut state = GoalFoldState::default();
    for event in events {
        apply_goal_event(&mut state, event)?;
    }
    Ok(state.goal)
}

#[cfg(test)]
mod tests {
    use super::{fold_goal, fold_route, rendered_goal_payload, replay, transcript_call_ids};
    use crate::model::{Block, Model};
    use fr_wire::content::{ContentBlock, KnownContentBlock, RawObject};
    use fr_wire::event::{
        AppendOp, AssistantMessageData, EpochHeader, ReplaceOp, ReplaceTag, RequestHeaderData,
        RequestHeaderReason, SessionEvent, SessionEventData, SurfaceOp, ToolCallData,
        ToolResultData, UnknownEventData,
    };
    use fr_wire::ids::{MessageId, SessionSeq, ToolCallId};
    use fr_wire::message::{KnownMessage, KnownMessageSource, Message, MessageSource};
    use serde_json::{Value, json};

    fn seq(value: u64) -> SessionSeq {
        SessionSeq::new(value).expect("seq")
    }

    fn message_id(sequence: u64) -> MessageId {
        MessageId::new(format!("m{sequence}"))
    }

    fn event(sequence: u64, data: SessionEventData) -> SessionEvent {
        SessionEvent {
            seq: seq(sequence),
            time: 0,
            data,
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        }
    }

    fn appended(sequence: u64, data: SessionEventData) -> SessionEvent {
        let mut built = event(sequence, data);
        built.surface_op = Some(SurfaceOp::Append(AppendOp));
        built
    }

    fn text_block(text: &str) -> ContentBlock {
        ContentBlock::Known(KnownContentBlock::Text {
            text: text.to_owned(),
        })
    }

    fn user_prompt(sequence: u64, text: &str) -> SessionEventData {
        SessionEventData::UserMessage(Message::Known(Box::new(KnownMessage::User {
            id: message_id(sequence),
            content: vec![text_block(text)],
            source: MessageSource::Known(KnownMessageSource::User {
                extra: RawObject::new(),
            }),
            extra: RawObject::new(),
        })))
    }

    fn assistant_message(sequence: u64, calls: &[&str]) -> SessionEventData {
        let mut content = vec![text_block("answer")];
        for call in calls {
            content.push(ContentBlock::Known(KnownContentBlock::ToolCall {
                id: ToolCallId((*call).to_owned()),
                name: "bash".to_owned(),
                arguments: "{}".to_owned(),
            }));
        }
        SessionEventData::AssistantMessage(AssistantMessageData {
            turn: 1,
            step: 1,
            message: Message::Known(Box::new(KnownMessage::Assistant {
                id: message_id(sequence),
                content,
                source: MessageSource::Known(KnownMessageSource::Model {
                    provider: "deepseek-official".to_owned(),
                    model: "deepseek-flash".to_owned(),
                    replay_state: None,
                    extra: RawObject::new(),
                }),
                extra: RawObject::new(),
            })),
            stream: Vec::new(),
            usage: None,
            interrupted: None,
            extra: RawObject::new(),
        })
    }

    fn tool_call(_sequence: u64, call: &str) -> SessionEventData {
        SessionEventData::ToolCall(ToolCallData {
            turn: 1,
            step: 1,
            call_id: ToolCallId(call.to_owned()),
            name: "bash".to_owned(),
            arguments: "{}".to_owned(),
            extra: RawObject::new(),
        })
    }

    fn tool_result(sequence: u64, call: &str) -> SessionEventData {
        SessionEventData::ToolResult(ToolResultData {
            turn: 1,
            step: 1,
            message: Message::Known(Box::new(KnownMessage::Tool {
                id: message_id(sequence),
                content: vec![text_block("ok")],
                source: MessageSource::Known(KnownMessageSource::Tool {
                    call_id: ToolCallId(call.to_owned()),
                    extra: RawObject::new(),
                }),
                tool_call_id: ToolCallId(call.to_owned()),
                is_error: None,
                extra: RawObject::new(),
            })),
            error: None,
            meta: None,
            extra: RawObject::new(),
        })
    }

    fn goal_change_value() -> Value {
        json!({
            "kind": "goal/change",
            "version": 1,
            "operation": "create",
            "goal": {
                "id": "g1",
                "revision": 1,
                "objective": "ship",
                "phase": "active",
                "maxGoalRounds": 3,
            },
            "roundsStarted": 0,
            "createdAt": 10,
            "updatedAt": 10,
        })
    }

    /// The model-visible body: the dsh `renderGoalChange` payload subset,
    /// not the whole change record.
    fn goal_body(change: &Value) -> String {
        let payload = if change["operation"] == "clear" {
            json!({"cleared": change["cleared"], "clearedAt": change["clearedAt"]})
        } else {
            json!({
                "goal": change["goal"],
                "roundsStarted": change["roundsStarted"],
                "createdAt": change["createdAt"],
                "updatedAt": change["updatedAt"],
            })
        };
        format!("<goal_state>{payload}</goal_state>")
    }

    fn goal_user_event(
        sequence: u64,
        change: &Value,
        round: u64,
        goal_id: &str,
        revision: u64,
        body: &str,
    ) -> SessionEventData {
        SessionEventData::UserMessage(Message::Known(Box::new(KnownMessage::User {
            id: message_id(sequence),
            content: vec![text_block(body)],
            source: MessageSource::Other(
                json!({
                    "kind": "goal",
                    "goalId": goal_id,
                    "revision": revision,
                    "round": round,
                    "change": change,
                })
                .as_object()
                .cloned()
                .expect("source map"),
            ),
            extra: RawObject::new(),
        })))
    }

    #[test]
    fn replay_folds_the_persisted_transcript_in_order() {
        let events = [
            appended(1, user_prompt(1, "hello")),
            appended(2, assistant_message(2, &["c1"])),
            event(3, tool_call(3, "c1")),
            event(4, tool_result(4, "c1")),
        ];
        let mut model = Model::new("s", "/tmp");
        replay(&mut model, &events).expect("replay");
        assert!(matches!(
            model.blocks.first(),
            Some(Block::User(text)) if text == "hello"
        ));
        assert!(matches!(model.blocks.get(1), Some(Block::Assistant(_))));
        let Some(Block::Tool(card)) = model.blocks.get(2) else {
            panic!("tool card missing");
        };
        assert_eq!(card.call_id, "c1");
        assert_eq!(card.result.as_deref(), Some("ok"));
    }

    #[test]
    fn shadowed_messages_stay_in_the_timeline() {
        let events = [
            appended(1, user_prompt(1, "kept")),
            event(
                2,
                SessionEventData::Unknown(UnknownEventData {
                    type_name: "compaction/summary".to_owned(),
                    data: json!({"shadowedSeqs": [1], "shadowedTokenCount": 7})
                        .as_object()
                        .cloned()
                        .expect("map"),
                }),
            ),
            {
                let mut checkpoint = event(3, user_prompt(3, "checkpoint"));
                checkpoint.surface_op = Some(SurfaceOp::Replace(ReplaceOp {
                    op: ReplaceTag,
                    start_seq: seq(1),
                    end_seq: seq(1),
                }));
                checkpoint
            },
        ];
        let mut model = Model::new("s", "/tmp");
        replay(&mut model, &events).expect("replay");
        assert!(matches!(
            model.blocks.first(),
            Some(Block::User(text)) if text == "kept"
        ));
        assert!(matches!(model.blocks.get(1), Some(Block::Compaction(_))));
        assert_eq!(model.blocks.len(), 2, "checkpoint must not render a block");
    }

    #[test]
    fn orphan_tool_traffic_is_filtered_on_replay() {
        let events = [
            event(1, tool_call(1, "ghost")),
            event(2, tool_result(2, "ghost")),
        ];
        let mut model = Model::new("s", "/tmp");
        replay(&mut model, &events).expect("replay");
        assert!(model.blocks.is_empty(), "orphans must not render");
        assert!(transcript_call_ids(&events).is_empty());
    }

    #[test]
    fn route_prefers_the_header_and_falls_back_to_the_source() {
        let header = SessionEventData::RequestHeader(RequestHeaderData {
            header: EpochHeader {
                config: fr_wire::call_config::CallConfig {
                    provider: "ghost-official".to_owned(),
                    model: "ghost-model".to_owned(),
                    controls: fr_wire::call_config::CallControls::default(),
                },
                adapter_defaults: None,
                tools: None,
            },
            reason: RequestHeaderReason::Initial,
            starts_series: None,
            extra: RawObject::new(),
        });
        assert_eq!(
            fold_route(&[event(1, header)]),
            Some(("ghost-official".to_owned(), "ghost-model".to_owned()))
        );
        assert_eq!(
            fold_route(&[appended(1, assistant_message(1, &[]))]),
            Some(("deepseek-official".to_owned(), "deepseek-flash".to_owned()))
        );
        assert_eq!(fold_route(&[event(1, user_prompt(1, "hi"))]), None);
    }

    #[test]
    fn goal_restore_notice_for_an_active_goal() {
        let change = goal_change_value();
        let body = goal_body(&change);
        let events = [appended(1, goal_user_event(1, &change, 0, "g1", 1, &body))];
        let mut model = Model::new("s", "/tmp");
        replay(&mut model, &events).expect("replay");
        let Some(Block::Notice(notice)) = model.blocks.last() else {
            panic!("restore notice missing");
        };
        assert_eq!(
            notice.text,
            "Goal restored (active) with automatic continuation disarmed. \
             Human confirmation is required; send “继续” or run /goal resume."
        );
    }

    #[test]
    fn goal_complete_phase_stays_silent() {
        let create = goal_change_value();
        let create_body = goal_body(&create);
        let mut complete = goal_change_value();
        complete["operation"] = json!("complete");
        complete["goal"]["phase"] = json!("complete");
        complete["goal"]["revision"] = json!(2);
        complete["roundsStarted"] = json!(1);
        complete["updatedAt"] = json!(20);
        let complete_body = goal_body(&complete);
        let round_source = json!({"kind": "goal", "goalId": "g1", "revision": 1, "round": 1});
        let round_message = Message::Known(Box::new(KnownMessage::User {
            id: message_id(2),
            content: vec![text_block("continue")],
            source: MessageSource::Other(round_source.as_object().cloned().expect("source map")),
            extra: RawObject::new(),
        }));
        let events = [
            appended(1, goal_user_event(1, &create, 0, "g1", 1, &create_body)),
            appended(2, SessionEventData::UserMessage(round_message)),
            appended(3, goal_user_event(3, &complete, 0, "g1", 2, &complete_body)),
        ];
        let mut model = Model::new("s", "/tmp");
        replay(&mut model, &events).expect("replay");
        assert!(
            !model
                .blocks
                .iter()
                .any(|block| matches!(block, Block::Notice(_))),
            "a completed goal must not restore a notice"
        );
    }

    #[test]
    fn goal_round_continuation_updates_the_round() {
        let create = goal_change_value();
        let create_body = goal_body(&create);
        let round_source = json!({"kind": "goal", "goalId": "g1", "revision": 1, "round": 1});
        let round_message = Message::Known(Box::new(KnownMessage::User {
            id: message_id(2),
            content: vec![text_block("continue")],
            source: MessageSource::Other(round_source.as_object().cloned().expect("source map")),
            extra: RawObject::new(),
        }));
        let events = [
            appended(1, goal_user_event(1, &create, 0, "g1", 1, &create_body)),
            appended(2, SessionEventData::UserMessage(round_message)),
        ];
        let mut model = Model::new("s", "/tmp");
        replay(&mut model, &events).expect("replay");
        assert!(
            model
                .blocks
                .iter()
                .any(|block| matches!(block, Block::Notice(_))),
            "a live goal after an admitted round restores the notice"
        );
        assert_eq!(
            model.goal_phase.as_deref(),
            Some("active"),
            "the restored phase feeds the footer segment"
        );
    }

    #[test]
    fn malformed_goal_change_fails_loudly() {
        let mut change = goal_change_value();
        change["goal"]["phase"] = json!("paused");
        let body = goal_body(&change);
        let events = [appended(1, goal_user_event(1, &change, 0, "g1", 1, &body))];
        let error = fold_goal(&events).expect_err("create must demand phase active");
        assert!(
            error.contains("fresh active revision-one goal"),
            "unexpected diagnostic: {error}"
        );
    }

    #[test]
    fn goal_content_mismatch_fails_loudly() {
        let change = goal_change_value();
        let events = [appended(
            1,
            goal_user_event(
                1,
                &change,
                0,
                "g1",
                1,
                "<goal_state>{\"lie\":true}</goal_state>",
            ),
        )];
        let error = fold_goal(&events).expect_err("mismatch");
        assert!(
            error.contains("mismatched model-visible content"),
            "unexpected diagnostic: {error}"
        );
        assert!(
            fold_goal(&[appended(
                1,
                goal_user_event(1, &change, 0, "g1", 9, &goal_body(&goal_change_value())),
            )])
            .is_err(),
            "wrong attribution must fail"
        );
    }

    #[test]
    fn non_goal_state_marker_requires_attribution() {
        let events = [appended(
            1,
            user_prompt(1, "<goal_state>{\"lie\":true}</goal_state>"),
        )];
        let error = fold_goal(&events).expect_err("attribution");
        assert!(
            error.contains("mismatched source attribution"),
            "unexpected diagnostic: {error}"
        );
    }

    #[test]
    fn rendered_payload_round_trips_through_the_body() {
        let change = goal_change_value();
        let body = goal_body(&change);
        let inner = body
            .strip_prefix("<goal_state>")
            .and_then(|rest| rest.strip_suffix("</goal_state>"))
            .expect("tagged body");
        let logged: Value = serde_json::from_str(inner).expect("payload json");
        assert_eq!(
            logged,
            rendered_goal_payload(
                &super::decode_goal_change(&change)
                    .expect("decode")
                    .expect("goal change")
            )
        );
    }
}
