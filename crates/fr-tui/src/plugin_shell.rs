// Rust guideline compliant 2026-11-09
//! The C-ABI dylib shell and the TUI entry loop.
//!
//! The shell carries the `tui-startup` facts relay, the
//! `tui-interaction` approval/question answerer endpoints, the event bus,
//! the crossterm polling thread, and the tokio select loop that owns the
//! terminal.
//!
//! Answerer endpoints are registered with the approval and user-questions
//! services at activation; the shell grants them the `tui-interaction`
//! capability (the D31 pattern). The serve arms park on the UI thread and
//! reply with the user's decision.

use std::collections::VecDeque;
use std::io::{IsTerminal as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use serde_json::{Value, json};
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::mpsc::{Receiver, Sender, channel};

use crate::availability::{CommandAvailability, PresetRow};
use crate::bus::{BoundedQueue, Pop};
use fr_wire::event::SessionEventData;

use crate::complete::{
    CompletionItem, MAX_FILE_CANDIDATES, fuzzy_score, is_excluded_directory, rank_files,
    score_candidate, visible_for_global_query,
};
use crate::details::{LocalEffect, ModelChoice, settle_command_line_with_presets};
use crate::env::{self, ColorMode, Mode, TermContext, TerminalGuard};
use crate::keys::{ApprovalChoice, KeyAction, handle_key, handle_paste};
use crate::model::{
    ApprovalDialog, Block, CompletionKind, CompletionQuery, EditAction, InfoPanel,
    JobOutputPreview, JobRow, Level, Model, QuestionDialog, QuestionOptionView, QuestionView,
    QueueMode, QueuedPrompt, SecretPrompt, WorkflowOverlay,
};
use crate::picker::{Picker, PickerKind, PickerRow};
use crate::theme::{Palette, Theme};
use crate::ui;

/// The provided startup service name.
pub const PROVIDED_STARTUP: &str = "tui-startup";

/// The provided interaction service name.
pub const PROVIDED_INTERACTION: &str = "tui-interaction";

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-tui";

/// Startup method: shell metadata echo.
pub const STARTUP_METHOD_DESCRIBE: u32 = 0;
/// Startup method: adopt the boot-window facts.
pub const STARTUP_METHOD_ADOPT_FACTS: u32 = 2;
/// Startup method: read the facts back.
pub const STARTUP_METHOD_FACTS: u32 = 3;
/// Interaction method: shell metadata echo (disjoint from the startup 0).
pub const INTERACTION_METHOD_DESCRIBE: u32 = 10;
/// Interaction method: one approval ask.
pub const INTERACTION_METHOD_APPROVAL: u32 = 11;
/// Interaction method: one question ask.
pub const INTERACTION_METHOD_QUESTION: u32 = 12;

/// The terminal redraw ticker (PRD 18.2: 100ms).
const TICK: Duration = Duration::from_millis(100);

/// The `session-projection-cache` face (owner crate of the same name; the
/// cached-snapshot read is the listing's zero-I/O title source).
const PROJECTION_CACHE_SERVICE: &str = "session-projection-cache";
/// The cached-snapshot selector (the owner's `METHOD_CACHED_SNAPSHOT`).
const PROJECTION_CACHE_CACHED_SNAPSHOT: u32 = 0;

/// The frame budget: a burst of bus events (a token stream arrives as
/// one event per chunk) coalesces into at most one draw per budget, so
/// the terminal work tracks wall time instead of chunk count. Streaming
/// repaints ride the same 100ms cadence as the idle ticker (the shadow
/// contract 176 `MarkDirty` discipline); keystrokes, asks, and command
/// replies reset the deadline to paint immediately (`DrawNow`).
const FRAME: Duration = Duration::from_millis(100);

/// The minimum quiet time after a frame, as a multiple of the frame's own
/// render cost. A normal frame is governed by [`FRAME`]; an expensive one
/// (a huge markdown block) yields a duty cycle of at most 1/15, capped at
/// 500ms so a long-session transcript never goes multi-second without a
/// repaint — output keeps refreshing and input feels live.
const MAX_FRAME_SPACING: Duration = Duration::from_millis(500);

fn frame_spacing(draw_cost: Duration) -> Duration {
    FRAME
        .max(draw_cost.saturating_mul(15))
        .min(MAX_FRAME_SPACING)
}

/// The idle double-Ctrl+C window (PRD 18.2: three seconds).
const EXIT_WINDOW_MS: i64 = 3000;

const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-tui\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"tui-startup\",\"tui-interaction\"],\"inject\":[\"agent\",\
     \"session-persistence\",\"session-query\",\"session-projections\",\"subagents\",\
     \"approval\",\"user-questions\",\"permission-presets\",\"commands\",\"attachments\",\
     \"session-title\",\"llm\",\"skills\",\"agent-default-model\",\"agentPresets\",\
     \"schedule\",\"workspace\",\"session-projection-cache\",\"token-meter\",\"jobs\",\"fs\",\
     \"settings\",\"pluginInventory\",\"mcp-resources\",\"credentials\",\"terminals\",\
     \"workspaceChanges\"],\
     \"listen\":{\"agent/status\":1,\"agent/error\":2,\"agent/assistant-stream\":3,\
     \"session/event\":4,\"session/created\":5,\"commands/change\":6,\
     \"command/executed\":7,\
     \"subagent/start\":9,\"subagent/end\":10,\"schedule/changed\":11,\
     \"goal/activation-changed\":12,\"workflow/start\":13,\"workflow/phase\":14,\
     \"workflow/log\":15,\"workflow/agent-start\":16,\"workflow/agent-end\":17,\
     \"workflow/end\":18}}"
)
.as_bytes();

/// One copied host vtable.
#[derive(Clone, Copy)]
pub(crate) struct HostLink {
    host: HostExports,
}

impl std::fmt::Debug for HostLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostLink").finish_non_exhaustive()
    }
}

// SAFETY: the vtable contract allows require/emit/grant from any plugin
// thread; the copy stays valid until this activation's teardown.
unsafe impl Send for HostLink {}
// SAFETY: see `Send`; calls serialize through the same host entry point.
unsafe impl Sync for HostLink {}

impl HostLink {
    const fn new(host: HostExports) -> Self {
        Self { host }
    }

    pub(crate) fn require(
        &self,
        service: &str,
        method: u32,
        payload: &[u8],
    ) -> Result<Vec<u8>, String> {
        let mut cap = fr_wire::outbound::INITIAL_REPLY_CAPACITY;
        loop {
            let mut buf = vec![0_u8; cap];
            let mut len = 0_usize;
            // SAFETY: buffers are caller-owned per the export-table contract.
            let status = unsafe {
                (self.host.require)(
                    self.host.host_handle,
                    service.as_ptr(),
                    service.len(),
                    method,
                    payload.as_ptr(),
                    payload.len(),
                    buf.as_mut_ptr(),
                    buf.len(),
                    &raw mut len,
                )
            };
            if status == dougong_abi::STATUS_CAPACITY {
                if cap >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                    return Err(format!(
                        "reply still exceeds {} bytes",
                        fr_wire::outbound::MAX_REPLY_CAPACITY
                    ));
                }
                cap = cap.saturating_mul(2);
                continue;
            }
            buf.truncate(len);
            if status == STATUS_OK {
                return Ok(buf);
            }
            return Err(String::from_utf8_lossy(&buf).into_owned());
        }
    }

    fn grant(&self, target_service: &str, granted_service: &str) -> Result<(), String> {
        // SAFETY: the vtable contract; both names are read-only for the call.
        let status = unsafe {
            (self.host.grant)(
                self.host.host_handle,
                target_service.as_ptr(),
                target_service.len(),
                granted_service.as_ptr(),
                granted_service.len(),
            )
        };
        if status == STATUS_OK {
            Ok(())
        } else {
            Err(format!(
                "grant {granted_service} to {target_service} failed: {status}"
            ))
        }
    }

    fn emit(&self, event: &str, payload: &str) {
        // SAFETY: the vtable contract; the payload is read-only for the call.
        let _status = unsafe {
            (self.host.emit)(
                self.host.host_handle,
                event.as_ptr(),
                event.len(),
                payload.as_ptr(),
                payload.len(),
            )
        };
    }
}

/// One decoded bus event pushed by `on_event`.
#[expect(
    clippy::large_enum_variant,
    reason = "the bus carries one full session event per delivery; boxing every variant would add an allocation to the hot path"
)]
#[derive(Debug)]
pub enum BusEvent {
    /// One `agent/status` flip.
    Status {
        /// The session id.
        session_id: String,
        /// `running` / `idle`.
        status: String,
    },
    /// One `agent/error` failure.
    Error {
        /// The session id.
        session_id: String,
        /// The rendered failure message.
        message: String,
    },
    /// One assistant-stream batch.
    Frames {
        /// The session whose driver emitted the batch.
        session_id: String,
        /// The attempt frames, in emission order.
        frames: Box<Vec<fr_agent_loop::assistant_stream::AssistantStreamFrame>>,
    },
    /// One session event.
    SessionEvent {
        /// The session id.
        session_id: String,
        /// The full event.
        event: fr_wire::event::SessionEvent,
    },
    /// The command registry changed.
    CommandsChanged,
    /// One command settled for the submitting client.
    CommandExecuted {
        /// The session id.
        session_id: String,
        /// The command name.
        name: String,
        /// The settled result.
        result: Value,
    },
    /// One child run started (the `subagent/start` lifecycle edge).
    SubagentStart(Value),
    /// One child run finished (the `subagent/end` lifecycle edge).
    SubagentEnd(Value),
    /// The schedule store changed.
    ScheduleChanged,
    /// One process-local goal activation edge.
    GoalActivation {
        /// The session the edge belongs to.
        session_id: String,
        /// The raw activation payload.
        payload: Value,
    },
    /// One kernel workflow lifecycle event.
    Workflow {
        /// The kernel event type name.
        type_name: &'static str,
        /// The event payload.
        payload: Value,
    },
}

/// Extracts the workflow run identity from one kernel workflow event payload.
fn workflow_event_run_id<'a>(type_name: &str, payload: &'a Value) -> Option<&'a str> {
    if type_name == "workflow/start" {
        payload.get("id").and_then(Value::as_str)
    } else {
        payload.pointer("/info/id").and_then(Value::as_str)
    }
}

/// One ask delivered to the UI thread.
#[derive(Debug)]
pub struct Ask {
    /// The ask kind.
    pub kind: AskKind,
    /// The reply lane back to the parked serve arm.
    pub reply: std::sync::mpsc::Sender<Value>,
}

/// The ask payloads.
#[derive(Debug)]
pub enum AskKind {
    /// One approval ask.
    Approval {
        /// The calling session.
        agent: String,
        /// The tool about to run.
        tool: String,
        /// The permission kind.
        kind: String,
        /// The invoking call id, when present.
        call_id: Option<String>,
        /// The evaluated command/operation text (the ask DTO's additive
        /// subject; the prompt text and the allowlist key).
        subject: Option<String>,
        /// The optional reason.
        reason: Option<String>,
    },
    /// One question ask.
    Question {
        /// The calling session, when supplied.
        agent: Option<String>,
        /// The card call id, when supplied.
        call_id: Option<String>,
        /// The questions.
        questions: Vec<QuestionView>,
    },
}

/// What the TUI prints after restoring the terminal on exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ExitOutput {
    /// Nothing (the default: exiting returns to a clean shell).
    #[default]
    None,
    /// The final conversation transcript.
    Transcript,
    /// A `fr tui --session-id ...` resume hint.
    ResumeHint,
}

/// The shell state.
pub struct ShellState {
    link: HostLink,
    facts: Mutex<Option<Value>>,
    /// The reasoning-display gate resolved from the activation config
    /// (`show-reasoning`, default true; read once by `adopt`).
    show_reasoning: Mutex<bool>,
    theme: Mutex<Theme>,
    alternate_screen: Mutex<bool>,
    exit_output: Mutex<ExitOutput>,
    editor_padding_x: Mutex<u16>,
    output_pad: Mutex<u16>,
    show_hardware_cursor: Mutex<bool>,
    terminal_scrollback: Mutex<usize>,
    autocomplete_max_visible: Mutex<u16>,
    keybindings: Mutex<crate::keymap::Bindings>,
    bus: Arc<BoundedQueue<BusEvent>>,
    ask_tx: Sender<Ask>,
    ask_rx: Mutex<Option<Receiver<Ask>>>,
    stop: Arc<AtomicBool>,
    ui: Mutex<Option<std::thread::JoinHandle<()>>>,
    answerer_tokens: Mutex<Vec<(String, u64)>>,
    /// The answerer wait ceiling (`INTERACTION_MAX_WAIT` by default; the
    /// tests inject a short budget instead of sleeping out the real one).
    interaction_wait_budget: Mutex<Duration>,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState").finish_non_exhaustive()
    }
}

impl ShellState {
    fn new(link: HostLink) -> Self {
        let (ask_tx, ask_rx) = channel(ASK_CAPACITY);
        Self {
            link,
            facts: Mutex::new(None),
            show_reasoning: Mutex::new(true),
            theme: Mutex::new(Theme::default()),
            alternate_screen: Mutex::new(true),
            exit_output: Mutex::new(ExitOutput::None),
            editor_padding_x: Mutex::new(0),
            output_pad: Mutex::new(1),
            show_hardware_cursor: Mutex::new(false),
            terminal_scrollback: Mutex::new(4000),
            autocomplete_max_visible: Mutex::new(5),
            keybindings: Mutex::new(crate::keymap::Bindings::new()),
            bus: Arc::new(BoundedQueue::new(BUS_CAPACITY)),
            ask_tx,
            ask_rx: Mutex::new(Some(ask_rx)),
            stop: Arc::new(AtomicBool::new(false)),
            ui: Mutex::new(None),
            answerer_tokens: Mutex::new(Vec::new()),
            interaction_wait_budget: Mutex::new(INTERACTION_MAX_WAIT),
        }
    }

    /// Reads the answerer wait ceiling (a poisoned lock falls back to the
    /// production default: fail closed rather than wait unbounded).
    fn interaction_budget(&self) -> Duration {
        self.interaction_wait_budget
            .lock()
            .map_or(INTERACTION_MAX_WAIT, |slot| *slot)
    }

    /// Stores the answerer wait ceiling (a poisoned lock writes through
    /// with the same `into_inner` recovery the read side uses: the slot
    /// must stay writable — a silently dropped store would leave the
    /// production ceiling live while the caller believes it injected a
    /// shorter one).
    #[cfg(test)]
    fn set_interaction_budget(&self, budget: Duration) {
        let mut slot = self.interaction_wait_budget.lock().unwrap_or_else(|error| {
            eprintln!(
                "fr: tui: the interaction-budget slot lock was poisoned; \
                     recovering with the guarded slot"
            );
            error.into_inner()
        });
        *slot = budget;
    }

    /// Stores the facts and spawns the UI thread exactly once.
    fn adopt(&self, facts: Value) {
        if let Ok(mut slot) = self.facts.lock() {
            *slot = Some(facts.clone());
        }
        let Ok(mut ui) = self.ui.lock() else {
            return;
        };
        if ui.is_some() {
            return;
        }
        let ask_rx = self.ask_rx.lock().ok().and_then(|mut slot| slot.take());
        let Some(ask_rx) = ask_rx else {
            return;
        };
        let bus = Arc::clone(&self.bus);
        let link = self.link;
        let stop = Arc::clone(&self.stop);
        let show_reasoning = self.show_reasoning.lock().map_or(true, |slot| *slot);
        let theme = self
            .theme
            .lock()
            .map_or_else(|_| Theme::default(), |slot| *slot);
        let alternate_screen = self.alternate_screen.lock().map_or(true, |slot| *slot);
        let exit_output = self
            .exit_output
            .lock()
            .map_or(ExitOutput::None, |slot| *slot);
        let editor_padding_x = self.editor_padding_x.lock().map_or(0, |slot| *slot);
        let output_pad = self.output_pad.lock().map_or(1, |slot| *slot);
        let show_hardware_cursor = self.show_hardware_cursor.lock().is_ok_and(|slot| *slot);
        let autocomplete_max_visible = self.autocomplete_max_visible.lock().map_or(5, |slot| *slot);
        let terminal_scrollback = self.terminal_scrollback.lock().map_or(4000, |slot| *slot);
        let keybindings = self
            .keybindings
            .lock()
            .map_or_else(|_| crate::keymap::Bindings::new(), |slot| slot.clone());
        let interaction_timeout_ms =
            u64::try_from(self.interaction_budget().as_millis()).unwrap_or(600_000);
        let spawned = std::thread::Builder::new()
            .name("fr-tui:ui".to_owned())
            .spawn(move || {
                run_ui(
                    link,
                    &facts,
                    &bus,
                    ask_rx,
                    &stop,
                    show_reasoning,
                    theme,
                    alternate_screen,
                    exit_output,
                    editor_padding_x,
                    output_pad,
                    show_hardware_cursor,
                    autocomplete_max_visible,
                    terminal_scrollback,
                    keybindings,
                    interaction_timeout_ms,
                );
            });
        match spawned {
            Ok(handle) => *ui = Some(handle),
            Err(error) => {
                // A thread-spawn failure is exhaustion-level; surface it and
                // request the process exit (the plugin's only console face).
                let _ = writeln_stderr(&format!("fr: tui: UI thread spawn failed: {error}"));
                self.link
                    .emit("tui/exit", &json!({ "code": 1 }).to_string());
            }
        }
    }
}

/// Writes one line to stderr without the `print` macro lint family.
pub(crate) fn writeln_stderr(message: &str) -> std::io::Result<()> {
    let mut stderr = std::io::stderr().lock();
    writeln!(stderr, "{message}")
}

/// Writes one line to the preserved terminal console handle.
fn writeln_console(console: &mut std::fs::File, message: &str) {
    let _ = writeln!(console, "{message}");
    let _ = console.flush();
}

// Host response from a `std::io::Write`-based log line; the code-quality hook
// flags print macros, so the shell uses the explicit writer above.

/// The bus queue's bound: enough to ride out a slow frame without letting a
/// stalled UI thread grow memory without limit.
const BUS_CAPACITY: usize = 256;
/// The ask lane's bound: one human dialog at a time, with room for a
/// couple of queued asks; a full lane answers the fail-closed delegate.
const ASK_CAPACITY: usize = 8;
/// The key-poller lane's bound: a human cannot outrun this; a full lane
/// drops the newest synthetic event rather than blocking the poller.
const KEY_CAPACITY: usize = 256;
/// The command-reply lane's bound: a click storm cannot grow it without
/// limit; a full lane drops the reply with one diagnostic.
const COMMAND_CAPACITY: usize = 64;
/// The completion-reply lane's bound: each tick spawns at most one query,
/// and a stale result is dropped on arrival, so a handful of slots absorbs a
/// burst without letting a parked universe accumulate.
const COMPLETION_CAPACITY: usize = 8;

/// One bounded wait slice on the ask reply lane: short enough that a
/// teardown still feels prompt, long enough not to spin.
const INTERACTION_WAIT_SLICE: Duration = Duration::from_millis(200);

/// The last-resort ceiling on one answerer wait: the normal path is a
/// human answering the dialog, so a deliberation longer than this is also
/// cut off (PRD 19.2 item 58 registers this as a deliberate deviation
/// from dsh's unbounded `AbortSignal` race). Reaching it — like every
/// other non-reply exit — answers the fail-closed delegate instead of
/// parking the caller's thread forever.
const INTERACTION_MAX_WAIT: Duration = Duration::from_secs(600);

/// Merges an incoming bus event into the queue tail.
///
/// Only consecutive `agent/assistant-stream` batches for the same session
/// merge: they are display deltas that fold in order, so appending is exact.
/// Merging never crosses another event kind, because a batch after the
/// `assistant/message` settlement carries chunks the settlement already
/// dropped; keeping that boundary preserves the drop.
fn coalesce_bus(tail: &mut BusEvent, incoming: BusEvent) -> Option<BusEvent> {
    match (tail, incoming) {
        (
            BusEvent::Frames {
                session_id: tail_session,
                frames: tail_frames,
            },
            BusEvent::Frames { session_id, frames },
        ) if *tail_session == session_id => {
            tail_frames.extend(frames.iter().cloned());
            None
        }
        (_, incoming) => Some(incoming),
    }
}

/// Whether one durable event changes the request-pressure numerator: any
/// surface mutation, a request envelope/capacity update, turn settlement,
/// or a compaction replacement claim.
fn pressure_input_changed(data: &SessionEventData) -> bool {
    match data {
        SessionEventData::UserMessage(_)
        | SessionEventData::DeveloperMessage(_)
        | SessionEventData::SystemMessage(_)
        | SessionEventData::AssistantMessage(_)
        | SessionEventData::AssistantAttempt(_)
        | SessionEventData::ToolResult(_)
        | SessionEventData::RequestHeader(_)
        | SessionEventData::RequestContext(_)
        | SessionEventData::TurnEnd(_) => true,
        SessionEventData::Unknown(unknown) => matches!(
            unknown.type_name.as_str(),
            "compaction/summary" | "compaction/prune"
        ),
        SessionEventData::TurnStart(_)
        | SessionEventData::StepStart(_)
        | SessionEventData::StepEnd(_)
        | SessionEventData::ToolCall(_)
        | SessionEventData::SessionEndSeed(_) => false,
    }
}

/// Folds one popped bus item on the UI thread.
///
/// Returns `Ok(false)` when the queue reported closure (the loop should
/// break) and `Ok(true)` otherwise. A `Lagged` marker means the queue dropped
/// durable events, so the view resyncs from the durable log before folding
/// any further event the local copy can no longer be trusted to order.
fn fold_bus_pop(
    link: &HostLink,
    core: &mut UiCore,
    pop: Pop<BusEvent>,
    deferred: &mut Vec<Ask>,
) -> bool {
    match pop {
        Pop::Event(event) => {
            let refresh_pressure = matches!(
                &event,
                BusEvent::SessionEvent { session_id, event }
                    if *session_id == core.model.session_id
                        && pressure_input_changed(&event.data)
            );
            let was_running = core.model.running;
            let cancel = match &event {
                BusEvent::Error { .. } => true,
                BusEvent::Status { status, .. } => was_running && status != "running",
                BusEvent::SessionEvent { event, .. } => {
                    matches!(&event.data, SessionEventData::TurnEnd(_))
                }
                BusEvent::Frames { .. }
                | BusEvent::CommandsChanged
                | BusEvent::CommandExecuted { .. }
                | BusEvent::SubagentStart(_)
                | BusEvent::SubagentEnd(_)
                | BusEvent::ScheduleChanged
                | BusEvent::GoalActivation { .. }
                | BusEvent::Workflow { .. } => false,
            };
            core.apply_bus(event);
            if refresh_pressure {
                crate::backfill::resolve_context_pressure(link, &mut core.model);
            }
            if cancel {
                core.cancel_pending_interactions(deferred);
            }
        }
        Pop::Lagged => {
            core.resync_from_log(link);
            crate::backfill::resolve_context_pressure(link, &mut core.model);
        }
        Pop::Closed => return false,
    }
    let pending = std::mem::take(deferred);
    *deferred = pending
        .into_iter()
        .filter_map(|ask| core.try_apply_ask(ask))
        .collect();
    true
}

/// One `agent/status` crossing (typed: the hot streaming lane must not
/// build a `Value` tree only to read two strings).
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct StatusEvent {
    session_id: String,
    status: String,
}

/// One `agent/assistant-stream` batch crossing (typed direct decode; avoids
/// parsing the payload into `Value` and cloning the whole frames array).
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct StreamBatchEvent {
    session_id: String,
    frames: Vec<fr_agent_loop::assistant_stream::AssistantStreamFrame>,
}

/// One `session/event` crossing (typed direct decode; the event payload can
/// be large, so the Value tree and its deep clone are pure waste).
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionEventBatch {
    session_id: String,
    event: fr_wire::event::SessionEvent,
}

/// Decodes one bus event payload.
fn decode_event(event: u32, payload: &[u8]) -> Option<BusEvent> {
    match event {
        1 => {
            let parsed: StatusEvent = serde_json::from_slice(payload).ok()?;
            Some(BusEvent::Status {
                session_id: parsed.session_id,
                status: parsed.status,
            })
        }
        3 => {
            let parsed: StreamBatchEvent = serde_json::from_slice(payload).ok()?;
            Some(BusEvent::Frames {
                session_id: parsed.session_id,
                frames: Box::new(parsed.frames),
            })
        }
        4 => {
            let parsed: SessionEventBatch = serde_json::from_slice(payload).ok()?;
            Some(BusEvent::SessionEvent {
                session_id: parsed.session_id,
                event: parsed.event,
            })
        }
        6 => {
            serde_json::from_slice::<serde::de::IgnoredAny>(payload).ok()?;
            Some(BusEvent::CommandsChanged)
        }
        _ => {
            let value: Value = serde_json::from_slice(payload).ok()?;
            match event {
                2 => Some(BusEvent::Error {
                    session_id: value.get("sessionId")?.as_str()?.to_owned(),
                    message: value
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("agent boundary failure")
                        .to_owned(),
                }),
                7 => Some(BusEvent::CommandExecuted {
                    session_id: value.get("sessionId")?.as_str()?.to_owned(),
                    name: value.get("name")?.as_str()?.to_owned(),
                    result: value.get("result")?.clone(),
                }),
                9 => Some(BusEvent::SubagentStart(value)),
                10 => Some(BusEvent::SubagentEnd(value)),
                11 => Some(BusEvent::ScheduleChanged),
                12 => Some(BusEvent::GoalActivation {
                    session_id: value.get("sessionId")?.as_str()?.to_owned(),
                    payload: value,
                }),
                13 => Some(BusEvent::Workflow {
                    type_name: "workflow/start",
                    payload: value,
                }),
                14 => Some(BusEvent::Workflow {
                    type_name: "workflow/phase",
                    payload: value,
                }),
                15 => Some(BusEvent::Workflow {
                    type_name: "workflow/log",
                    payload: value,
                }),
                16 => Some(BusEvent::Workflow {
                    type_name: "workflow/agent-start",
                    payload: value,
                }),
                17 => Some(BusEvent::Workflow {
                    type_name: "workflow/agent-end",
                    payload: value,
                }),
                18 => Some(BusEvent::Workflow {
                    type_name: "workflow/end",
                    payload: value,
                }),
                _ => None,
            }
        }
    }
}

/// Serves one startup method.
fn serve_startup(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    match method {
        STARTUP_METHOD_DESCRIBE => Ok(json!({
            "name": PLUGIN_NAME,
            "provides": [PROVIDED_STARTUP, PROVIDED_INTERACTION],
            "abiVersion": ABI_VERSION,
        })
        .to_string()
        .into_bytes()),
        STARTUP_METHOD_ADOPT_FACTS => {
            let facts: Value = serde_json::from_slice(payload)
                .map_err(|error| format!("facts document decode: {error}"))?;
            state.adopt(facts);
            Ok(json!({ "adopted": true }).to_string().into_bytes())
        }
        STARTUP_METHOD_FACTS => {
            let facts = state
                .facts
                .lock()
                .ok()
                .and_then(|slot| slot.clone())
                .unwrap_or_else(|| json!({}));
            Ok(facts.to_string().into_bytes())
        }
        other => Err(format!("unknown tui-startup method {other}")),
    }
}

/// Serves one interaction method: the ask lanes park on the UI thread.
fn serve_interaction(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: Value = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(payload)
            .map_err(|error| format!("tui-interaction payload must be JSON: {error}"))?
    };
    match method {
        INTERACTION_METHOD_DESCRIBE => Ok(json!({
            "name": PLUGIN_NAME,
            "service": PROVIDED_INTERACTION,
            "abiVersion": ABI_VERSION,
        })
        .to_string()
        .into_bytes()),
        INTERACTION_METHOD_APPROVAL => {
            let kind = AskKind::Approval {
                agent: request
                    .get("agent")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                tool: request
                    .get("tool_name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                kind: "command".to_owned(),
                call_id: request
                    .get("call_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                subject: request
                    .get("subject")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                reason: request
                    .get("reason")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            };
            let (tx, rx) = std::sync::mpsc::channel();
            if state.ask_tx.try_send(Ask { kind, reply: tx }).is_err() {
                return Ok(json!({ "answer": "delegate" }).to_string().into_bytes());
            }
            let reply = wait_for_ask_reply(state, &rx, state.interaction_budget());
            if reply.is_none() {
                let _ = writeln_stderr(
                    "fr: tui: the approval answerer left the wait without a reply \
                     (stop/budget/disconnect); delegating",
                );
            }
            Ok(reply.map_or_else(
                || json!({ "answer": "delegate" }).to_string().into_bytes(),
                |value| value.to_string().into_bytes(),
            ))
        }
        INTERACTION_METHOD_QUESTION => {
            let questions: Vec<QuestionView> = request
                .get("questions")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(question_view_of)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let kind = AskKind::Question {
                agent: request
                    .get("agent")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                call_id: request
                    .get("call_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                questions,
            };
            let (tx, rx) = std::sync::mpsc::channel();
            if state.ask_tx.try_send(Ask { kind, reply: tx }).is_err() {
                return Ok(json!({ "delegate": true }).to_string().into_bytes());
            }
            let reply = wait_for_ask_reply(state, &rx, state.interaction_budget());
            if reply.is_none() {
                let _ = writeln_stderr(
                    "fr: tui: the question answerer left the wait without a reply \
                     (stop/budget/disconnect); delegating",
                );
            }
            Ok(reply.map_or_else(
                || json!({ "delegate": true }).to_string().into_bytes(),
                |value| value.to_string().into_bytes(),
            ))
        }
        other => Err(format!("unknown tui-interaction method {other}")),
    }
}

/// Waits on one ask's reply lane without parking forever.
///
/// The serve arms run on the caller plugin's thread and hold the dougong
/// instance lock while parked, so the wait must be breakable. Three exits
/// beyond a real reply:
///
/// - `stop` flips (teardown or the UI loop's own exit): the UI thread is
///   gone or going, and nothing will ever consume the ask, so waiting
///   longer cannot change the outcome.
/// - The reply lane's sender was dropped without a reply: the parked ask
///   died with its owner thread.
/// - The `budget` elapses: the safety net that also bounds a legitimate
///   but very slow human answer (PRD 19.2 item 58 registers the
///   deviation from dsh's unbounded wait).
///
/// Every non-reply exit answers `None`, which the callers render as the
/// fail-closed delegate.
fn wait_for_ask_reply(
    state: &ShellState,
    rx: &std::sync::mpsc::Receiver<Value>,
    budget: Duration,
) -> Option<Value> {
    let deadline = std::time::Instant::now() + budget;
    loop {
        if state.stop.load(Ordering::SeqCst) {
            return None;
        }
        if std::time::Instant::now() >= deadline {
            return None;
        }
        match rx.recv_timeout(INTERACTION_WAIT_SLICE) {
            Ok(value) => return Some(value),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return None,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

/// Parses one question payload into the dialog view.
fn question_view_of(item: &Value) -> Option<QuestionView> {
    let options = item
        .get("options")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    Some(QuestionOptionView {
                        label: row.get("label")?.as_str()?.to_owned(),
                        description: row
                            .get("description")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let approve = item
        .pointer("/intent/approve")
        .and_then(Value::as_str)
        .map(str::to_owned);
    Some(QuestionView {
        id: item.get("id")?.as_str()?.to_owned(),
        header: item
            .get("header")
            .and_then(Value::as_str)
            .map(str::to_owned),
        question: item.get("question")?.as_str()?.to_owned(),
        detail: item
            .get("detail")
            .and_then(Value::as_str)
            .map(str::to_owned),
        options,
        multi_select: item
            .get("multiSelect")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        approve,
        plan_review: item
            .pointer("/intent/kind")
            .and_then(Value::as_str)
            .is_some_and(|kind| kind == "plan-review"),
    })
}

unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host guarantees a `cap`-sized out-buffer and a writable
    // `len` slot (export-table contract).
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(DESCRIPTOR, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::os::raw::c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: the host exports pointer is valid for the duration of
    // `setup`; the vtable is copied by value (v3 contract).
    let host = unsafe { *host };
    let link = HostLink::new(host);
    let state = Box::new(ShellState::new(link));
    // The activation document carries the boot facts (`app`/`model`/
    // `entryConfig`) with the DECLARED tui row preserved under
    // `entryConfig` — the host overwrites the row config wholesale, so
    // the reasoning gate must read the entryConfig section (the same
    // shape fr-acp/fr-sdk consume; foundation.md item 13, spec
    // task-req-fr-tui-tui.md "初值 = TUI 行 config 键 show-reasoning").
    // A bare config document (a direct patch row or unit test) has no
    // `app` key and is used as-is. Anything absent or malformed keeps
    // the `true` default (the dsh `resolveTuiConfig ?? true` twin).
    if !config.is_null() && config_len > 0 {
        // SAFETY: the loader-owned config buffer is valid for `setup`.
        let bytes = unsafe { std::slice::from_raw_parts(config, config_len) };
        if let Ok(value) = serde_json::from_slice::<Value>(bytes) {
            let section = if value.get("app").is_some() {
                value
                    .get("entryConfig")
                    .filter(|section| !section.is_null())
            } else {
                Some(&value)
            };
            if let Ok(mut slot) = state.show_reasoning.lock() {
                *slot = resolve_show_reasoning(section);
            }
            if let Ok(mut slot) = state.theme.lock() {
                *slot = resolve_theme(section);
            }
            if let Ok(mut slot) = state.alternate_screen.lock() {
                *slot = resolve_alternate_screen(section);
            }
            if let Ok(mut slot) = state.exit_output.lock() {
                *slot = resolve_exit_output(section);
            }
            if let Ok(mut slot) = state.editor_padding_x.lock() {
                *slot = resolve_editor_padding_x(section);
            }
            if let Ok(mut slot) = state.output_pad.lock() {
                *slot = resolve_output_pad(section);
            }
            if let Ok(mut slot) = state.show_hardware_cursor.lock() {
                *slot = resolve_show_hardware_cursor(section);
            }
            if let Ok(mut slot) = state.autocomplete_max_visible.lock() {
                *slot = resolve_autocomplete_max_visible(section);
            }
            if let Ok(mut slot) = state.terminal_scrollback.lock() {
                *slot = resolve_terminal_scrollback(section);
            }
            let (bindings, diagnostics) = crate::keymap::parse_config_with_diagnostics(section);
            if let Ok(mut slot) = state.keybindings.lock() {
                *slot = bindings;
            }
            for diagnostic in diagnostics {
                let _ = writeln_stderr(&format!("fr: tui: keybinding: {diagnostic}"));
            }
        }
    }
    // The answerer endpoints need the granted capability: grant it to the
    // two providers before registering (the D31 pattern).
    for target in [
        fr_wire::services::approval::SERVICE_NAME,
        fr_wire::services::user_questions::SERVICE_NAME,
    ] {
        if link.grant(target, PROVIDED_INTERACTION).is_err() {
            return std::ptr::null_mut();
        }
    }
    let mut tokens = Vec::new();
    for (service, method) in [
        (
            fr_wire::services::approval::SERVICE_NAME,
            INTERACTION_METHOD_APPROVAL,
        ),
        (
            fr_wire::services::user_questions::SERVICE_NAME,
            INTERACTION_METHOD_QUESTION,
        ),
    ] {
        let payload = json!({
            "endpoint": { "service": PROVIDED_INTERACTION, "method": method }
        });
        let Ok(bytes) = serde_json::to_vec(&payload) else {
            return std::ptr::null_mut();
        };
        let register = if service == fr_wire::services::approval::SERVICE_NAME {
            fr_wire::services::approval::METHOD_REGISTER_ANSWERER
        } else {
            fr_wire::services::user_questions::METHOD_REGISTER_ANSWERER
        };
        let Ok(reply) = link.require(service, register, &bytes) else {
            return std::ptr::null_mut();
        };
        let Ok(value) = serde_json::from_slice::<Value>(&reply) else {
            return std::ptr::null_mut();
        };
        let Some(token) = value.get("token").and_then(Value::as_u64) else {
            return std::ptr::null_mut();
        };
        tokens.push((service.to_owned(), token));
    }
    if let Ok(mut slot) = state.answerer_tokens.lock() {
        *slot = tokens;
    }
    Box::into_raw(state).cast::<std::os::raw::c_void>()
}

unsafe extern "C" fn call(
    handle: *mut std::os::raw::c_void,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: the handle was produced by `setup` and stays alive until
    // `teardown` reclaims it (export-table contract).
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null per the host
        // contract.
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
    };
    let reply = if matches!(
        method,
        STARTUP_METHOD_DESCRIBE | STARTUP_METHOD_ADOPT_FACTS | STARTUP_METHOD_FACTS
    ) {
        serve_startup(state, method, payload)
    } else {
        serve_interaction(state, method, payload)
    };
    let reply = match reply {
        Ok(reply) => reply,
        Err(message) => {
            let body = json!({ "error": message }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            return STATUS_FAILED;
        }
    };
    // SAFETY: host buffer contract.
    if unsafe { write_out(&reply, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn on_event(
    handle: *mut std::os::raw::c_void,
    event: u32,
    _mode: u32,
    in_data: *const u8,
    in_len: usize,
    _next_available: u32,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: live handle per the export-table contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null per the host
        // contract.
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
    };
    if let Some(event) = decode_event(event, payload) {
        state.bus.push(event, coalesce_bus);
    }
    // SAFETY: host buffer contract; an empty JSON object reply.
    if unsafe { write_out(b"{}", out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

const unsafe extern "C" fn on_next(
    _handle: *mut std::os::raw::c_void,
    _event: u32,
    _chain_status: i32,
    _data: *const u8,
    _len: usize,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_FAILED
}

unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    state.stop.store(true, Ordering::SeqCst);
    // Wake the select loop out of any bus wait so the join below converges.
    state.bus.close();
    // Unregister the answerer endpoints (best effort: a dead provider
    // cannot hold the teardown).
    if let Ok(tokens) = state.answerer_tokens.lock() {
        for (service, token) in tokens.iter() {
            let method = if service == fr_wire::services::approval::SERVICE_NAME {
                fr_wire::services::approval::METHOD_UNREGISTER_ANSWERER
            } else {
                fr_wire::services::user_questions::METHOD_UNREGISTER_ANSWERER
            };
            let payload = json!({ "token": token });
            if let Ok(bytes) = serde_json::to_vec(&payload) {
                let _ = state.link.require(service, method, &bytes);
            }
        }
    }
    if let Ok(mut ui) = state.ui.lock()
        && let Some(handle) = ui.take()
    {
        let _ = handle.join();
    }
}

/// Export table for the fr-tui dylib artifact.
#[cfg(feature = "plugin-export")]
#[unsafe(no_mangle)]
pub static DOUGONG_PLUGIN_EXPORTS: PluginExports = PluginExports {
    abi_version: ABI_VERSION,
    name: plugin_name,
    descriptor,
    setup,
    call,
    on_event,
    on_next,
    teardown,
};

/// One parsed CLI invocation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Args {
    task: Option<String>,
    session_id: Option<String>,
    help: bool,
}

/// Parses the app argv snapshot.
#[expect(
    clippy::similar_names,
    reason = "argv/args are the conventional CLI terms"
)]
fn parse_args(argv: &[String]) -> Result<Args, String> {
    let mut args = Args::default();
    let mut index = 0;
    while index < argv.len() {
        match argv[index].as_str() {
            "--help" | "-h" => args.help = true,
            "--session-id" => {
                index += 1;
                let value = argv.get(index).ok_or_else(|| {
                    "error: option '--session-id <id>' argument missing".to_owned()
                })?;
                if value.trim().is_empty() {
                    return Err("error: --session-id needs a non-empty id".to_owned());
                }
                args.session_id = Some(value.clone());
            }
            flag if flag.starts_with("--session-id=") => {
                let value = flag
                    .strip_prefix("--session-id=")
                    .unwrap_or_default()
                    .to_owned();
                if value.trim().is_empty() {
                    return Err("error: --session-id needs a non-empty id".to_owned());
                }
                args.session_id = Some(value);
            }
            flag if flag.starts_with('-') => {
                return Err(format!("error: unknown option {flag}"));
            }
            task => {
                if args.task.is_some() {
                    return Err("error: tui accepts at most one task argument".to_owned());
                }
                args.task = Some(task.to_owned());
            }
        }
        index += 1;
    }
    Ok(args)
}

/// The TUI usage text.
const USAGE: &str = "Usage: fr tui [TASK] [--session-id <id>] [--help]";

/// Applies one background worker reply to the model.
#[expect(
    clippy::too_many_lines,
    reason = "the fold handles every worker reply arm in one ordered match"
)]
fn apply_worker_reply(model: &mut Model, reply: WorkerReply) {
    match reply {
        WorkerReply::Jobs { rows } => {
            model.set_jobs(rows);
            model.job_panel_stale = false;
            if model.job_panel_pending_open {
                model.job_panel_pending_open = false;
                model.job_panel = true;
            }
        }
        WorkerReply::JobsFailed { message } => {
            model.job_panel_stale = true;
            if model.job_panel_pending_open {
                model.job_panel_pending_open = false;
                model.notice(format!("Jobs refresh failed: {message}"), Level::Error);
            }
        }
        WorkerReply::FollowOpened { id, job } => {
            if let Some(preview) = model.job_output.as_mut().filter(|preview| preview.id == id) {
                preview.kind.clone_from(&job.kind);
                job.display_label().clone_into(&mut preview.title);
                preview.status.clone_from(&job.status);
                preview.started_at = job.started_at;
                preview.finished_at = job.finished_at;
                preview.output_total = job.output_total;
            }
        }
        WorkerReply::FollowFrames {
            id,
            text,
            lossy,
            closed,
            cursor,
            job,
        } => {
            let job_for_row = job.clone();
            if let Some(preview) = model.job_output.as_mut().filter(|preview| preview.id == id) {
                preview.append_output(&text);
                if lossy {
                    preview.dropped = true;
                }
                if let Some(job) = &job {
                    preview.kind.clone_from(&job.kind);
                    job.display_label().clone_into(&mut preview.title);
                    preview.status.clone_from(&job.status);
                    preview.started_at = job.started_at;
                    preview.finished_at = job.finished_at;
                    preview.output_total = job.output_total;
                }
                preview.output_total = preview.output_total.max(cursor);
                if closed {
                    preview.follow_closed = true;
                }
            }
            if let Some(job) = job_for_row {
                model.upsert_job(job);
            }
        }
        WorkerReply::FollowFailed { id, message } => {
            if model
                .job_output
                .as_ref()
                .is_some_and(|preview| preview.id == id)
            {
                model.job_output = None;
                model.preview_search = None;
                model.notice(format!("Job output failed: {message}"), Level::Error);
            }
        }
        WorkerReply::KillResult {
            id,
            result,
            previous_status,
        } => match result {
            Ok(()) => model.notice(format!("Job {id} kill requested."), Level::Info),
            Err(message) => {
                if let Some(row) = model
                    .jobs
                    .iter_mut()
                    .find(|row| row.id == id && row.status == "stopping")
                {
                    row.status = if previous_status.is_empty() {
                        "running".to_owned()
                    } else {
                        previous_status
                    };
                    model.sort_jobs();
                }
                model.notice(format!("Job kill failed: {message}"), Level::Error);
            }
        },
        WorkerReply::Schedule { count, next_ms } => {
            model.schedule_count = count;
            model.schedule_next_ms = next_ms;
        }
        WorkerReply::ScheduleFailed { message } => {
            model.notice(format!("Schedule refresh failed: {message}"), Level::Error);
        }
        WorkerReply::Terminals { count } => {
            model.terminal_count = count;
        }
        WorkerReply::TerminalsFailed { message } => {
            model.notice(format!("Terminal refresh failed: {message}"), Level::Error);
        }
        WorkerReply::Changes { seq, total } => {
            if model.changes.is_some_and(|marker| marker.seq == seq) {
                model.changes_total = total;
            }
        }
    }
}

/// Starts a live follow preview and asks the worker to open the stream.
fn begin_job_follow(model: &mut Model, requests: &Sender<WorkerRequest>, id: &str) {
    let row = model.jobs.iter().find(|row| row.id == id).cloned();
    model.preview_search = None;
    model.job_output = Some(JobOutputPreview::begin_follow(id, row.as_ref()));
    if requests
        .try_send(WorkerRequest::StartFollow(id.to_owned()))
        .is_err()
    {
        model.job_output = None;
        model.notice(
            "Job output failed: the background worker queue is full.".to_owned(),
            Level::Error,
        );
    }
}

/// Requests a kill for one job, marking live rows stopping immediately.
fn request_kill_job(model: &mut Model, requests: &Sender<WorkerRequest>, id: &str) {
    let previous_status = if let Some(row) = model.jobs.iter().find(|row| row.id == id).cloned() {
        if !row.is_live() {
            model.notice(
                format!("Job {} already finished ({}).", row.id, row.status),
                Level::Info,
            );
            return;
        }
        if let Some(entry) = model.jobs.iter_mut().find(|entry| entry.id == id) {
            "stopping".clone_into(&mut entry.status);
        }
        model.sort_jobs();
        row.status
    } else {
        String::new()
    };
    if requests
        .try_send(WorkerRequest::KillJob {
            id: id.to_owned(),
            previous_status: previous_status.clone(),
        })
        .is_err()
    {
        if !previous_status.is_empty()
            && let Some(entry) = model.jobs.iter_mut().find(|entry| entry.id == id)
        {
            entry.status = previous_status;
            model.sort_jobs();
        }
        model.notice(
            "Job kill failed: the background worker queue is full.".to_owned(),
            Level::Error,
        );
    }
}

/// Runs the UI thread: session setup, terminal guard, and the select loop.
#[expect(
    clippy::similar_names,
    reason = "argv/args are the conventional CLI terms"
)]
#[expect(
    clippy::too_many_lines,
    reason = "the entry setup is one ordered boot sequence (args, session, terminal, loop)"
)]
#[expect(
    clippy::too_many_arguments,
    reason = "the UI thread receives the boot facts, channels and resolved TUI flags"
)]
fn run_ui(
    link: HostLink,
    facts: &Value,
    bus: &BoundedQueue<BusEvent>,
    mut ask_rx: Receiver<Ask>,
    stop: &Arc<AtomicBool>,
    show_reasoning: bool,
    theme: Theme,
    alternate_screen: bool,
    exit_output: ExitOutput,
    editor_padding_x: u16,
    output_pad: u16,
    show_hardware_cursor: bool,
    autocomplete_max_visible: u16,
    terminal_scrollback: usize,
    keybindings: crate::keymap::Bindings,
    interaction_timeout_ms: u64,
) {
    let mut theme = theme;
    let argv: Vec<String> = facts
        .pointer("/app/argv")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    // Terminal ownership: the host captures the original stderr before
    // plugin activation and redirects fd 2 onto the diagnostics log, so
    // boot-time writers and inherited child stderr already land there. A
    // direct plugin run (no host capture) falls back to capturing here and
    // redirecting at takeover.
    let (mut notice, host_owned, host_log) = match crate::diagnostics::adopt_host_capture() {
        Some(capture) => (capture.handle, true, capture.diagnostics),
        None => match crate::diagnostics::dup_stderr_handle() {
            Ok(handle) => (handle, false, None),
            Err(error) => {
                let _ = writeln_stderr(&format!("fr: cannot capture the tty: {error}"));
                link.emit("tui/exit", &json!({ "code": 1 }).to_string());
                return;
            }
        },
    };
    let (control_render, mut probe_render, render) =
        match (notice.try_clone(), notice.try_clone(), notice.try_clone()) {
            (Ok(control), Ok(probe), Ok(render)) => (control, probe, render),
            (Err(error), _, _) | (_, Err(error), _) | (_, _, Err(error)) => {
                writeln_console(&mut notice, &format!("fr: cannot capture the tty: {error}"));
                link.emit("tui/exit", &json!({ "code": 1 }).to_string());
                return;
            }
        };
    let args = match parse_args(&argv) {
        Ok(args) => args,
        Err(message) => {
            writeln_console(&mut notice, &format!("fr: {message}"));
            writeln_console(&mut notice, USAGE);
            link.emit("tui/exit", &json!({ "code": 1 }).to_string());
            return;
        }
    };
    if args.help {
        let mut stdout = std::io::stdout().lock();
        let _ = writeln!(stdout, "{USAGE}");
        link.emit("tui/exit", &json!({ "code": 0 }).to_string());
        return;
    }
    let context = TermContext::detect_with_target_tty(notice.is_terminal());
    if context.mode() != Mode::Tui {
        writeln_console(&mut notice, "fr: tui requires an interactive terminal");
        link.emit("tui/exit", &json!({ "code": 1 }).to_string());
        return;
    }
    let diagnostics = if host_owned {
        host_log
    } else {
        crate::diagnostics::redirect_diagnostics_to_log()
    };
    // The default model selection (the dsh `agentDefaultModel.currentSelection`
    // read): the TUI injects the face, so the create/resume arms carry the
    // route the composition pinned. A refused read leaves the route absent and
    // the driver reports its own `has no provider/model` diagnostic.
    let selection = read_default_model(&link);
    let provider = selection.get("provider").and_then(Value::as_str);
    let model_name = selection.get("model").and_then(Value::as_str);
    let effort = selection
        .get("reasoningEffort")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let cwd = std::env::current_dir()
        .map(|path| path.display().to_string())
        .unwrap_or_default();
    let (session_id, boot_agent_preset): (String, Option<String>) =
        if let Some(id) = &args.session_id {
            match adopt_session(&link, id, &cwd, provider, model_name, effort.as_deref()) {
                Ok(preset) => (id.clone(), preset),
                Err(message) => {
                    writeln_console(&mut notice, &format!("fr: {message}"));
                    link.emit("tui/exit", &json!({ "code": 1 }).to_string());
                    return;
                }
            }
        } else {
            let id = format!("session-{}", uuid::Uuid::new_v4());
            // The default Agent preset (the dsh `composeAgent(undefined)`
            // arm): every fresh session runs the registry default unless
            // the deployment composes none. A resolve refusal is a stderr
            // diagnostic; the session still starts plain native.
            let agent_preset = resolve_default_agent_preset(&link);
            if agent_preset.is_none() {
                let _ = writeln_stderr(
                    "fr: tui: no agent preset resolved; creating the session plain native",
                );
            }
            if let Err(message) = create_session_with_preset(
                &link,
                &id,
                &cwd,
                provider,
                model_name,
                effort.as_deref(),
                agent_preset.as_deref(),
            ) {
                writeln_console(&mut notice, &format!("fr: {message}"));
                link.emit("tui/exit", &json!({ "code": 1 }).to_string());
                return;
            }
            // The next frame's footer names the preset; the projection
            // catches up on the first session event, but the boot frame
            // must not wait for one.
            (id, agent_preset)
        };
    // Multi-thread: the sanctioned host shape (kernel fibers must not run
    // on a current-thread runtime's only thread — the runtime_starvation
    // contract refuses those drives outright).
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            writeln_console(
                &mut notice,
                &format!("fr: cannot build the tui runtime: {error}"),
            );
            link.emit("tui/exit", &json!({ "code": 1 }).to_string());
            return;
        }
    };
    let color = context.color_mode();
    let mut guard = match TerminalGuard::enter(
        env::CrosstermControl::new(control_render),
        context.use_alternate_screen() && alternate_screen,
        context.use_bracketed_paste(),
        false,
        alternate_screen,
    ) {
        Ok(guard) => guard,
        Err(error) => {
            writeln_console(
                &mut notice,
                &format!("fr: cannot enter the terminal modes: {error}"),
            );
            link.emit("tui/exit", &json!({ "code": 1 }).to_string());
            return;
        }
    };
    // The auto theme consults the terminal's own OSC 4/10/11/2031 colours
    // before the first palette is built; explicit light/dark skip the probe.
    if theme == Theme::Auto && env::keyboard_probe_applicable(context.stdin_tty, context.stdout_tty)
    {
        let colors = env::probe_terminal_colors(&mut probe_render);
        if let Some(resolved) = env::theme_from_colors(&colors) {
            theme = resolved;
        }
    }
    let palette = theme.palette();
    // The kitty CSI-u probe runs in raw mode before the crossterm reader
    // starts; a failed negotiation keeps the legacy key encoding.
    let keyboard_enhanced = env::keyboard_probe_applicable(context.stdin_tty, context.stdout_tty)
        && runtime.block_on(env::probe_keyboard_enhancement(&mut probe_render));
    if keyboard_enhanced {
        let _ignored = guard.enable_keyboard_enhancement();
    }
    let startup_warning =
        env::tmux_extended_keys_warning(context.in_tmux, keyboard_enhanced).map(str::to_owned);
    let backend = ratatui::backend::CrosstermBackend::new(render);
    let mut terminal = match open_terminal(backend) {
        Ok(terminal) => terminal,
        Err(error) => {
            writeln_console(
                &mut notice,
                &format!("fr: cannot create the terminal: {error}"),
            );
            link.emit("tui/exit", &json!({ "code": 1 }).to_string());
            return;
        }
    };
    let (key_tx, mut key_rx) = channel::<UiEvent>(KEY_CAPACITY);
    let poll_stop = Arc::clone(stop);
    let poller = match std::thread::Builder::new()
        .name("fr-tui:poll".to_owned())
        .spawn(move || poll_keys(&key_tx, &poll_stop))
    {
        Ok(poller) => poller,
        Err(error) => {
            writeln_console(
                &mut notice,
                &format!("fr: cannot spawn the key reader: {error}"),
            );
            link.emit("tui/exit", &json!({ "code": 1 }).to_string());
            return;
        }
    };
    let result = runtime.block_on(ui_loop(
        link,
        &args,
        session_id,
        cwd,
        model_name.map(str::to_owned),
        provider.map(str::to_owned),
        effort,
        show_reasoning,
        boot_agent_preset,
        bus,
        &mut ask_rx,
        &mut key_rx,
        &mut terminal,
        &mut guard,
        Arc::clone(stop),
        palette,
        theme,
        color,
        host_preset_lister(link),
        exit_output,
        keybindings,
        alternate_screen,
        editor_padding_x,
        output_pad,
        show_hardware_cursor,
        autocomplete_max_visible,
        terminal_scrollback,
        startup_warning,
        interaction_timeout_ms,
    ));
    stop.store(true, Ordering::SeqCst);
    let _ = poller.join();
    {
        let writer = terminal.backend_mut().writer_mut();
        let _ = writer.write_all(env::progress_sequence(false).as_bytes());
        let _ = writer.flush();
    }
    let _ = guard.restore();
    let (result_code, transcript) = match result {
        Ok((code, transcript)) => (Ok(code), transcript),
        Err(message) => (Err(message), String::new()),
    };
    if !transcript.is_empty() {
        use std::io::Write as _;
        let writer = terminal.backend_mut().writer_mut();
        let _ = writer.write_all(transcript.as_bytes());
        let _ = writer.flush();
    }
    // Surface the diagnostics log when it captured anything, so the
    // rerouted warnings stay discoverable after the session.
    if let Some(path) = &diagnostics {
        let size = std::fs::metadata(path).map_or(0, |meta| meta.len());
        if size > 0 {
            writeln_console(
                &mut notice,
                &format!("fr: tui diagnostics: {}", path.display()),
            );
        }
    }
    let code = match result_code {
        Ok(code) => code,
        Err(message) => {
            let _ = writeln_stderr(&format!("fr: tui: {message}"));
            1
        }
    };
    link.emit("tui/exit", &json!({ "code": code }).to_string());
}

/// Reads the default model selection through the `agent-default-model`
/// service (the dsh `agentDefaultModel.currentSelection` read).
///
/// A refused read answers the empty object so the create/resume arms carry no
/// route and the driver surfaces its own `has no provider/model` diagnostic;
/// the refusal text goes to stderr once so the cause is not silent.
fn read_default_model(link: &HostLink) -> Value {
    use fr_wire::services::agent_default_model;
    match link.require(
        agent_default_model::SERVICE_NAME,
        agent_default_model::METHOD_CURRENT_SELECTION,
        b"{}",
    ) {
        Ok(reply) => serde_json::from_slice(&reply).unwrap_or_else(|_error| json!({})),
        Err(error) => {
            let _ = writeln_stderr(&format!(
                "fr: tui: the agent-default-model read failed ({error}); creating the session without a route"
            ));
            json!({})
        }
    }
}

/// Creates the fresh session with an optional Agent preset (the dsh
/// `createAgent` meta arm: `meta.cwd` plus `meta.agentPreset`).
///
/// The preset rides `meta`, so the session header records it and the
/// driver mount restores the preset's faces on attach. A session naming
/// none keeps the plain-native composition the flagless path always had.
fn create_session_with_preset(
    link: &HostLink,
    session_id: &str,
    cwd: &str,
    provider: Option<&str>,
    model: Option<&str>,
    effort: Option<&str>,
    agent_preset: Option<&str>,
) -> Result<(), String> {
    let mut meta = json!({ "cwd": cwd });
    if let Some(preset) = agent_preset {
        meta["agentPreset"] = json!(preset);
    }
    let mut payload = json!({ "sessionId": session_id, "cwd": cwd, "meta": meta });
    if let Some(provider) = provider {
        payload["provider"] = json!(provider);
    }
    if let Some(model) = model {
        payload["model"] = json!(model);
    }
    if let Some(effort) = effort {
        payload["reasoningEffort"] = json!(effort);
    }
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    let reply = link.require(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_CREATE,
        &bytes,
    )?;
    let value: Value = serde_json::from_slice(&reply).map_err(|error| error.to_string())?;
    if value.get("sessionId").and_then(Value::as_str) == Some(session_id) {
        Ok(())
    } else {
        Err("the agent service did not create the session".to_owned())
    }
}

/// The preset roster as the `/preset` notice renders it: `(id, display
/// label)` rows in registry order (the dsh `remoteExportList` shape; the
/// label falls back to the id). A refusal rides the error text verbatim.
fn preset_roster(link: &HostLink) -> Result<Vec<(String, String)>, String> {
    use fr_wire::services::agent_presets;
    let reply = link.require(
        agent_presets::SERVICE_NAME,
        agent_presets::METHOD_ROSTER,
        b"{}",
    )?;
    let value: Value = serde_json::from_slice(&reply).map_err(|error| error.to_string())?;
    let rows = value
        .get("presets")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            let id = row.get("id").and_then(Value::as_str)?.to_owned();
            let label = row
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
                .unwrap_or(&id)
                .to_owned();
            Some((id, label))
        })
        .collect())
}

/// The host-backed [`crate::details::PresetLister`] the loop hands the
/// settle face, so a bare `/preset` lists the real roster.
fn host_preset_lister(link: HostLink) -> crate::details::PresetLister {
    std::sync::Arc::new(move || preset_roster(&link))
}

/// Selects one Agent preset through the registry write chain (the dsh
/// `agentPresets.select`; the blank-session guard and the durable record
/// live in the registry, not here). The committed id is the reply.
///
/// # Errors
///
/// The registry refusal text verbatim (a locked/session-started session,
/// an unknown id, or a transport failure).
fn select_agent_preset(link: &HostLink, session: &str, preset: &str) -> Result<String, String> {
    use fr_wire::services::agent_presets;
    let payload = json!({ "agentId": session, "agentPreset": preset });
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    let reply = link.require(
        agent_presets::SERVICE_NAME,
        agent_presets::METHOD_SELECT,
        &bytes,
    )?;
    let value: Value = serde_json::from_slice(&reply).map_err(|error| error.to_string())?;
    value
        .get("agentPreset")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "the preset select reply carried no agentPreset".to_owned())
}

/// The `/model` picker: every registered provider and the adapter's
/// advisory model rows, with the session's current route selected.
///
/// The catalog is advisory, so a provider whose model list cannot be read
/// still gets a disabled row carrying the reason — the operator sees the
/// gap instead of a silently short list.
#[expect(
    clippy::too_many_lines,
    reason = "the catalog builder walks providers and models in one ordered pass"
)]
fn model_picker(link: &HostLink, model: &Model) -> Result<Picker, String> {
    use fr_wire::services::llm;
    let reply = link.require(llm::SERVICE_NAME, llm::METHOD_LIST_PROVIDERS, b"{}")?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("Model catalog reply decode failed: {error}"))?;
    let providers = value
        .get("providers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if providers.is_empty() {
        return Err(
            "No provider routes are registered; configure a provider before selecting a model."
                .to_owned(),
        );
    }
    let mut rows = Vec::new();
    for provider in &providers {
        let Some(id) = provider.get("id").and_then(Value::as_str) else {
            continue;
        };
        let name = provider
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .unwrap_or(id);
        let models = link.require(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_MODELS,
            &json!({ "provider": id }).to_string().into_bytes(),
        );
        match models {
            Ok(reply) => match serde_json::from_slice::<Value>(&reply) {
                Ok(value) => {
                    let entries = value
                        .get("models")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    if entries.is_empty() {
                        rows.push(
                            PickerRow::new(
                                format!("{id}/__no_models__"),
                                format!("{name} — no models declared"),
                                format!("provider {id}"),
                            )
                            .disabled(),
                        );
                    }
                    for entry in entries {
                        let Some(model_id) = entry.get("id").and_then(Value::as_str) else {
                            continue;
                        };
                        let label = entry
                            .get("name")
                            .and_then(Value::as_str)
                            .filter(|name| !name.is_empty())
                            .unwrap_or(model_id)
                            .to_owned();
                        let mut detail = format!("{name} · {id}/{model_id}");
                        if let Some(description) = entry
                            .get("description")
                            .and_then(Value::as_str)
                            .filter(|description| !description.is_empty())
                        {
                            detail.push_str(" · ");
                            detail.push_str(description);
                        }
                        let current = model.provider.as_deref() == Some(id)
                            && model.model.as_deref() == Some(model_id);
                        if current && let Some(effort) = &model.reasoning_effort {
                            detail.push_str(" · effort ");
                            detail.push_str(effort);
                        }
                        let mut row = PickerRow::new(format!("{id}/{model_id}"), label, detail);
                        if current {
                            row = row.current();
                        }
                        rows.push(row);
                    }
                }
                Err(error) => rows.push(
                    PickerRow::new(
                        format!("{id}/__decode__"),
                        format!("{name} — model catalog decode failed"),
                        error.to_string(),
                    )
                    .disabled(),
                ),
            },
            Err(error) => rows.push(
                PickerRow::new(
                    format!("{id}/__unavailable__"),
                    format!("{name} — model catalog unavailable"),
                    error,
                )
                .disabled(),
            ),
        }
    }
    let mut picker = Picker::new(PickerKind::Model, "Select a model route", rows);
    if let (Some(provider), Some(model_id)) = (&model.provider, &model.model) {
        let _ = picker.select_value(&format!("{provider}/{model_id}"));
    }
    Ok(picker)
}

/// The second `/model` stage: the chosen route's declared reasoning
/// efforts. `None` means the route declares none (the selection applies
/// directly).
fn effort_picker(
    link: &HostLink,
    model: &Model,
    provider: &str,
    model_id: &str,
) -> Result<Option<Picker>, String> {
    use fr_wire::services::llm;
    let reply = link.require(
        llm::SERVICE_NAME,
        llm::METHOD_RESOLVE_MODEL_INFO,
        &json!({ "provider": provider, "model": model_id })
            .to_string()
            .into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("model metadata decode failed: {error}"))?;
    let efforts = value
        .pointer("/reasoning/efforts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if efforts.is_empty() {
        return Ok(None);
    }
    let default = value
        .pointer("/reasoning/defaultEffort")
        .and_then(Value::as_str);
    let mut rows = Vec::new();
    for effort in efforts {
        let Some(id) = effort.get("id").and_then(Value::as_str) else {
            continue;
        };
        let label = effort
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .unwrap_or(id);
        let mut detail = id.to_owned();
        if default == Some(id) {
            detail.push_str(" · default");
        }
        if let Some(description) = effort
            .get("description")
            .and_then(Value::as_str)
            .filter(|description| !description.is_empty())
        {
            detail.push_str(" · ");
            detail.push_str(description);
        }
        let mut row = PickerRow::new(id, label, detail);
        if model.reasoning_effort.as_deref() == Some(id)
            || (model.reasoning_effort.is_none() && default == Some(id))
        {
            row = row.current();
        }
        rows.push(row);
    }
    if rows.is_empty() {
        return Ok(None);
    }
    let mut picker = Picker::new(
        PickerKind::Effort,
        format!("Reasoning effort for {provider}/{model_id}"),
        rows,
    )
    .with_target(provider, model_id);
    if let Some(current) = &model.reasoning_effort {
        let _ = picker.select_value(current);
    } else if let Some(default) = default {
        let _ = picker.select_value(default);
    }
    Ok(Some(picker))
}

/// Applies one model selection through the agent live-options face and
/// updates the projection fields the footer renders.
fn select_model(
    link: &HostLink,
    model: &mut Model,
    choice: &ModelChoice,
    running: bool,
) -> Result<String, String> {
    use fr_wire::services::{agent, session_persistence};
    validate_model_choice(link, choice)?;
    let mut payload = json!({
        "sessionId": model.session_id,
        "provider": choice.provider,
        "model": choice.model,
    });
    if let Some(effort) = &choice.reasoning_effort {
        payload["reasoningEffort"] = json!(effort);
    }
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    link.require(agent::SERVICE_NAME, agent::METHOD_SET_OPTIONS, &bytes)?;
    model.provider = Some(choice.provider.clone());
    model.model = Some(choice.model.clone());
    if let Some(effort) = &choice.reasoning_effort {
        model.reasoning_effort = Some(effort.clone());
    }
    // A route switch invalidates the old window denominator; resolve the
    // new route's declaration (a route without one stays hidden). When the
    // selection carried no effort and none was set before, the route's
    // declared default fills it so the border colour and footer follow the
    // adapter's actual default.
    model.ctx_window = 0;
    crate::backfill::resolve_route_info(link, model);
    // The durable pick (the dsh `selectForNextRequest` record): a failed
    // append does not undo the live selection, exactly as the web adapter.
    let mut selection = json!({
        "provider": choice.provider,
        "model": choice.model,
    });
    if let Some(effort) = &choice.reasoning_effort {
        selection["reasoningEffort"] = json!(effort);
    }
    let append = json!({
        "id": model.session_id,
        "type": "model/selection",
        "data": selection,
    });
    if let Ok(bytes) = serde_json::to_vec(&append) {
        let _ = link.require(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_APPEND,
            &bytes,
        );
    }
    let effort = model
        .reasoning_effort
        .as_deref()
        .map_or(String::new(), |effort| format!(" (effort {effort})"));
    Ok(format!(
        "Model route: {}/{}{effort}. {}.",
        choice.provider,
        choice.model,
        if running {
            "Applies from the next turn"
        } else {
            "Applies from the next request"
        }
    ))
}

/// Validates one `/model` route against the live provider catalog before
/// the live options write: `SET_OPTIONS` itself would accept an unknown
/// pair and only the next request would fail, so the TUI refuses the typo
/// here with a named notice.
fn validate_model_choice(link: &HostLink, choice: &ModelChoice) -> Result<(), String> {
    use fr_wire::services::llm;
    let reply = link
        .require(llm::SERVICE_NAME, llm::METHOD_LIST_PROVIDERS, b"{}")
        .map_err(|error| {
            format!("Model selection failed: provider catalog unavailable: {error}")
        })?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("Model selection failed: provider catalog decode: {error}"))?;
    let registered = value
        .get("providers")
        .and_then(Value::as_array)
        .is_some_and(|providers| {
            providers.iter().any(|provider| {
                provider.get("id").and_then(Value::as_str) == Some(&choice.provider)
            })
        });
    if !registered {
        return Err(format!(
            "Model selection failed: provider \"{}\" is not registered.",
            choice.provider
        ));
    }
    let Ok(reply) = link.require(
        llm::SERVICE_NAME,
        llm::METHOD_LIST_MODELS,
        &json!({ "provider": choice.provider })
            .to_string()
            .into_bytes(),
    ) else {
        return Ok(());
    };
    let Ok(value) = serde_json::from_slice::<Value>(&reply) else {
        return Ok(());
    };
    let models = value
        .get("models")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if !models.is_empty()
        && !models
            .iter()
            .any(|model| model.get("id").and_then(Value::as_str) == Some(&choice.model))
    {
        return Err(format!(
            "Model selection failed: provider \"{}\" declares no model \"{}\".",
            choice.provider, choice.model
        ));
    }
    Ok(())
}

/// Reads the live `contextBreakdown` projection through the projections
/// relay, then materializes it with the token-meter owner's view. `None`
/// means the unit has not published a cell yet (or either face refused);
/// the status line simply omits the split rather than fabricating zeros.
fn context_breakdown(link: &HostLink, session: &str) -> Option<(u64, u64, u64)> {
    use fr_wire::services::{session_projections, token_meter};
    let state_reply = link
        .require(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            &json!({ "id": session, "key": "contextBreakdown" })
                .to_string()
                .into_bytes(),
        )
        .ok()?;
    let state_value: Value = serde_json::from_slice(&state_reply).ok()?;
    let state = state_value.get("state").filter(|state| !state.is_null())?;
    let view_reply = link
        .require(
            token_meter::SERVICE_NAME,
            token_meter::METHOD_VIEW_CONTEXT_BREAKDOWN,
            &json!({ "state": state }).to_string().into_bytes(),
        )
        .ok()?;
    let view: Value = serde_json::from_slice(&view_reply).ok()?;
    let breakdown = view.get("value").unwrap_or(&view);
    Some((
        breakdown.get("systemTokens").and_then(Value::as_u64)?,
        breakdown.get("toolsTokens").and_then(Value::as_u64)?,
        breakdown.get("messageTokens").and_then(Value::as_u64)?,
    ))
}

/// The `/status` diagnostics notice: a no-request, read-only summary that
/// combines the folded projection with the agent's authoritative status.
#[expect(
    clippy::too_many_lines,
    reason = "the diagnostics table is one ordered read-only render"
)]
fn status_notice(link: &HostLink, model: &Model) -> String {
    use fr_wire::services::agent;
    let mut status = if model.running { "running" } else { "idle" }.to_owned();
    let mut provider = model.provider.clone();
    let mut model_id = model.model.clone();
    if let Ok(bytes) = serde_json::to_vec(&json!({ "sessionId": model.session_id }))
        && let Ok(reply) = link.require(agent::SERVICE_NAME, agent::METHOD_STATUS, &bytes)
        && let Ok(value) = serde_json::from_slice::<Value>(&reply)
    {
        if let Some(word) = value.get("status").and_then(Value::as_str) {
            word.clone_into(&mut status);
        }
        if let Some(word) = value.get("provider").and_then(Value::as_str) {
            provider = Some(word.to_owned());
        }
        if let Some(word) = value.get("model").and_then(Value::as_str) {
            model_id = Some(word.to_owned());
        }
    }
    let route = match (&provider, &model_id) {
        (Some(provider), Some(model_id)) => format!("{provider}/{model_id}"),
        (Some(provider), None) => format!("{provider}/?"),
        (None, Some(model_id)) => format!("?/{model_id}"),
        (None, None) => "none".to_owned(),
    };
    let effort = model
        .reasoning_effort
        .as_deref()
        .map_or_else(|| "default".to_owned(), str::to_owned);
    let context_used = model.context_used_tokens().unwrap_or(0);
    let context = model.context_percent().map_or_else(
        || {
            if model.ctx_window == 0 {
                format!("used {context_used} · window not declared")
            } else {
                format!("used {context_used} / {}", model.ctx_window)
            }
        },
        |percent| format!("{context_used} / {} ({percent:.0}%)", model.ctx_window),
    );
    let cache = model.cache_hit_percent().map_or_else(
        || {
            format!(
                "read {} · write {}",
                model.usage_cache_read, model.usage_cache_write
            )
        },
        |hit| {
            format!(
                "read {} · write {} · hit {hit:.1}%",
                model.usage_cache_read, model.usage_cache_write
            )
        },
    );
    let mut lines = vec![
        "Session status".to_owned(),
        format!("  session      {}", model.session_id),
        format!(
            "  title        {}",
            model.title.as_deref().unwrap_or("(none)")
        ),
        format!("  directory    {}", model.cwd),
        format!("  route        {route} · effort {effort}"),
        format!("  permissions  {}", model.preset),
        format!(
            "  sandbox      {}",
            model.sandbox_mode.as_deref().unwrap_or("(default)")
        ),
        format!(
            "  approval     {}",
            model.approval_policy.as_deref().unwrap_or("(default)")
        ),
        format!(
            "  agent preset {}",
            model.agent_preset.as_deref().unwrap_or("(plain native)")
        ),
        format!("  status       {status} · turn {}", model.turn),
        format!("  queue        {} pending", model.queue.len()),
        format!(
            "  tokens       in {} · out {} · cache {cache}",
            model.usage_in, model.usage_out
        ),
        format!("  context      {context}"),
    ];
    if let Some((system, tools, messages)) = context_breakdown(link, &model.session_id) {
        lines.push(format!(
            "  ctx split    system {system} · tools {tools} · messages {messages}"
        ));
    }
    lines.extend([
        format!(
            "  plan mode    {}",
            if model.plan_active {
                "active"
            } else {
                "inactive"
            }
        ),
        format!(
            "  goal         {}",
            model.goal_phase.as_deref().unwrap_or("(none)")
        ),
        format!(
            "  subagents    {} known · {} running",
            model.subagents.len(),
            model.running_delegations().len()
        ),
    ]);
    if let Some(failure) = &model.failure {
        lines.push(format!("  last error   {failure}"));
    }
    lines.join("\n")
}

/// The wall clock in epoch milliseconds (the renderer's `now` for ages).
fn current_epoch_ms() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_millis()),
    )
    .unwrap_or(0)
}

/// The `/resume` picker's rows: this workspace's resumable stored sessions,
/// newest first. The operator chooses by title and age — the UUID never
/// has to be typed.
fn resume_picker(link: &HostLink, model: &Model) -> Result<Picker, String> {
    use fr_wire::services::{agent, session_persistence};
    let reply = link.require(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_PERSISTED_LIST,
        b"{}",
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("session listing reply decode failed: {error}"))?;
    let rows = value
        .get("sessions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut candidates: Vec<(Value, String, i64, bool)> = Vec::new();
    for row in rows {
        let Some(header) = row.get("header").filter(|header| !header.is_null()) else {
            continue;
        };
        let Some(id) = header.get("id").and_then(Value::as_str) else {
            continue;
        };
        if header.pointer("/origin").and_then(Value::as_str) == Some("subagent") {
            continue;
        }
        let created_at = header
            .get("createdAt")
            .and_then(Value::as_i64)
            .unwrap_or_default();
        let forked = header
            .get("parentSession")
            .is_some_and(|value| !value.is_null());
        candidates.push((header.clone(), id.to_owned(), created_at, forked));
    }
    candidates.sort_by_key(|(_, _, created_at, _)| std::cmp::Reverse(*created_at));
    let ids: Vec<&str> = candidates.iter().map(|(_, id, _, _)| id.as_str()).collect();
    let live: Value = link
        .require(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE_SET,
            &json!({ "sessionIds": ids }).to_string().into_bytes(),
        )
        .ok()
        .and_then(|reply| serde_json::from_slice::<Value>(&reply).ok())
        .and_then(|value| value.get("live").cloned())
        .unwrap_or_else(|| json!({}));
    let now = current_epoch_ms();
    let mut rows = Vec::new();
    for (header, id, created_at, forked) in candidates {
        let is_live = live.get(&id).and_then(Value::as_bool).unwrap_or(false);
        // Only adoptable rows: the current session and any session live in
        // this process cannot be resumed (the preflight would refuse them).
        if is_live || id == model.session_id {
            continue;
        }
        let cwd = header
            .get("cwd")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let title = listed_title(link, &header, false)
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| "(untitled)".to_owned());
        let id8: String = id.chars().take(8).collect();
        let mut detail = format!("{} · {id8}", relative_age(now, created_at));
        if forked {
            detail.push_str(" · [fork]");
        }
        rows.push(PickerRow::new(id, title, detail).with_cwd(cwd));
    }
    let mut picker = Picker::new(PickerKind::Resume, "Resume Session", rows);
    picker.set_resume_cwd(model.cwd.clone());
    Ok(picker)
}

/// The title source of one listed session: the live title service for a
/// live row, the projection checkpoint cache for a stored row (the web
/// `projectionsFor` split; a cold row's title service read would fold its
/// whole log).
fn listed_title(link: &HostLink, header: &Value, live: bool) -> Option<String> {
    if live {
        let id = header.get("id").and_then(Value::as_str)?;
        let reply = link
            .require(
                fr_wire::services::session_title::SERVICE_NAME,
                fr_wire::services::session_title::METHOD_GET,
                &json!({ "id": id }).to_string().into_bytes(),
            )
            .ok()?;
        let value: Value = serde_json::from_slice(&reply).ok()?;
        return value
            .pointer("/snapshot/title")
            .and_then(Value::as_str)
            .map(str::to_owned);
    }
    let reply = link
        .require(
            PROJECTION_CACHE_SERVICE,
            PROJECTION_CACHE_CACHED_SNAPSHOT,
            &json!({ "header": header, "keys": ["title"] })
                .to_string()
                .into_bytes(),
        )
        .ok()?;
    let value: Value = serde_json::from_slice(&reply).ok()?;
    value
        .pointer("/snapshot/values/title")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// A compact relative age (`12s`, `3m`, `2h`, `4d`).
fn relative_age(now_ms: i64, created_ms: i64) -> String {
    let delta = now_ms.saturating_sub(created_ms).max(0);
    let seconds = delta / 1_000;
    if seconds < 60 {
        return format!("{seconds}s ago");
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        return format!("{minutes}m ago");
    }
    let hours = minutes / 60;
    if hours < 24 {
        return format!("{hours}h ago");
    }
    format!("{}d ago", hours / 24)
}

/// Replaces the live session with one stored session (`/resume <id>`): the
/// target log is read and replayed into a fresh projection BEFORE the
/// current session is disposed, so a corrupt target leaves the current
/// conversation untouched. The resume payload carries the current route
/// (the same obligation the boot adoption has).
fn switch_session(
    link: &HostLink,
    model: &mut Model,
    target: &str,
    cwd: &str,
    provider: Option<&str>,
    model_name: Option<&str>,
    effort: Option<&str>,
) -> Result<(), String> {
    if target == model.session_id {
        return Err(format!(
            "session \"{target}\" is already the current session"
        ));
    }
    if model.running {
        return Err("cannot switch sessions while a turn is running; cancel it first".to_owned());
    }
    let log = crate::backfill::read_session_log_data(link, target)?;
    let title = crate::backfill::fetch_title(link, target)?;
    let mut next = Model::new(target, cwd);
    next.show_reasoning = model.show_reasoning;
    next.provider.clone_from(&model.provider);
    next.model.clone_from(&model.model);
    next.reasoning_effort.clone_from(&model.reasoning_effort);
    crate::backfill::replay(&mut next, &log.events)?;
    next.title = title;
    next.git_branch = read_git_branch(&next.cwd);
    crate::backfill::resolve_route_info(link, &mut next);
    let previous = model.session_id.clone();
    let preset = adopt_session(link, target, cwd, provider, model_name, effort)?;
    crate::history::attach(&mut next);
    let initial_cwd = log.header_cwd.clone().unwrap_or_else(|| next.cwd.clone());
    crate::history::import_session(
        &mut next,
        target,
        &log.events,
        &initial_cwd,
        log.inherited_event_count,
    );
    if next.agent_preset.is_none() {
        next.agent_preset = preset;
    }
    dispose_abandoned_session(link, &previous);
    *model = next;
    Ok(())
}

/// The post-resume confirmation: name the session the way the operator
/// chose it (the title), falling back to the short id only when the log
/// carries no title.
fn resumed_notice(model: &Model) -> String {
    model.title.as_ref().map_or_else(
        || {
            format!(
                "Resumed session {}.",
                model.session_id.chars().take(8).collect::<String>()
            )
        },
        |title| format!("Resumed session \"{title}\"."),
    )
}

/// Renames one session through the title service and updates the header
/// subtitle.
fn rename_session(link: &HostLink, model: &mut Model, title: &str) -> Result<String, String> {
    let target = model.session_id.clone();
    rename_session_for(link, model, &target, title)
}

/// Renames one stored session by id; updates `model.title` only when the
/// target is the current session (the resume-picker rename path).
fn rename_session_for(
    link: &HostLink,
    model: &mut Model,
    target: &str,
    title: &str,
) -> Result<String, String> {
    use fr_wire::services::session_title;
    let payload = json!({ "id": target, "title": title });
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    let reply = link.require(
        session_title::SERVICE_NAME,
        session_title::METHOD_RENAME,
        &bytes,
    )?;
    let value: Value = serde_json::from_slice(&reply).map_err(|error| error.to_string())?;
    let accepted = value
        .pointer("/snapshot/title")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "the rename reply carried no title snapshot".to_owned())?;
    if target == model.session_id {
        model.title = Some(accepted.clone());
    }
    Ok(accepted)
}

/// One session observation read for TUI display paths.
struct ObservedSession {
    header: Option<Value>,
    events: Vec<Value>,
}

/// Reads one session through the persistence face (live then cold).
///
/// The TUI deliberately bypasses the `session-query` service here: that
/// service lives in `fr-tools-builtin`, whose instance lock can be held
/// while a built-in tool waits for the TUI approval/question answerer. A
/// synchronous query from this UI thread would then park the answerer
/// itself until the interaction budget expires. Persistence is a pure-log
/// face with no outbound callback, so this path can never close that loop.
fn observe_session_via_persistence(link: &HostLink, id: &str) -> Result<ObservedSession, String> {
    let mut require = |method: u32, payload: &[u8]| {
        link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            method,
            payload,
        )
    };
    let log = match fr_wire::session_read::read_live_log(id, &mut require)? {
        Some(log) => log,
        None => fr_wire::session_read::read_cold_log(id, &mut require)?.ok_or_else(|| {
            format!("SESSION_QUERY_SESSION_NOT_FOUND: session \"{id}\" not found")
        })?,
    };
    Ok(ObservedSession {
        header: log.header,
        events: log.events,
    })
}

/// The `/fork` picker: fork at the end (the old bare behavior) or at one
/// of this session's user prompts.
///
/// Rows are newest-first and carry the durable event seq; the `end` row
/// is selected first so the common action stays one Enter away.
fn fork_picker(link: &HostLink, model: &Model) -> Result<Picker, String> {
    let observed = observe_session_via_persistence(link, &model.session_id)?;
    let events: Vec<fr_wire::event::SessionEvent> = observed
        .events
        .into_iter()
        .map(serde_json::from_value)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("fork points events decode failed: {error}"))?;
    let mut rows = vec![PickerRow::new(
        "end",
        "Fork at the end",
        "the whole current session",
    )];
    let now = current_epoch_ms();
    for event in events.iter().rev() {
        let SessionEventData::UserMessage(message) = &event.data else {
            continue;
        };
        let Some(text) = crate::model::user_prompt_text(message) else {
            continue;
        };
        let first = text.lines().next().unwrap_or("").trim();
        if first.is_empty() {
            continue;
        }
        let mut label: String = first.chars().take(80).collect();
        if first.chars().count() > 80 {
            label.push('…');
        }
        rows.push(PickerRow::new(
            event.seq.get().to_string(),
            label,
            format!(
                "seq {} · {}",
                event.seq.get(),
                relative_age(now, event.time)
            ),
        ));
    }
    Ok(Picker::new(
        PickerKind::Fork,
        "Fork at a durable point",
        rows,
    ))
}

/// Forks this session (the web `session.fork` orchestration): seed over an
/// exact prefix, create the child with the seed prefix and lineage meta,
/// then switch the view to the live child.
fn fork_session(
    link: &HostLink,
    model: &mut Model,
    boundary: Option<u64>,
    cwd: &str,
    provider: Option<&str>,
    model_name: Option<&str>,
    effort: Option<&str>,
) -> Result<String, String> {
    use fr_wire::services::{agent, session_persistence};
    if model.running {
        return Err("cannot fork while a turn is running; cancel it first".to_owned());
    }
    let mut seed_request = json!({ "source": model.session_id });
    if let Some(boundary) = boundary {
        seed_request["boundary"] = json!(boundary);
    }
    let bytes = serde_json::to_vec(&seed_request).map_err(|error| error.to_string())?;
    let reply = link.require(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_SESSION_FORK_SEED,
        &bytes,
    )?;
    let seed_value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("fork seed decode failed: {error}"))?;
    let seed = seed_value.get("seed").cloned().unwrap_or_else(|| json!([]));
    let inherited = seed_value
        .get("inheritedEventCount")
        .and_then(Value::as_u64)
        .unwrap_or_default();
    let child = format!("session-{}", uuid::Uuid::new_v4());
    let child_cwd = cwd.to_owned();
    let mut meta = json!({
        "parentSession": model.session_id,
        "isSeeded": true,
        "cwd": child_cwd,
    });
    if let Some(preset) = seed_value.get("agentPreset").and_then(Value::as_str) {
        meta["agentPreset"] = json!(preset);
    }
    let mut create = json!({
        "sessionId": child,
        "cwd": child_cwd,
        "meta": meta,
        "seed": seed,
        "inheritedEventCount": inherited,
    });
    if let Some(provider) = provider {
        create["provider"] = json!(provider);
    }
    if let Some(model_name) = model_name {
        create["model"] = json!(model_name);
    }
    if let Some(effort) = effort {
        create["reasoningEffort"] = json!(effort);
    }
    let bytes = serde_json::to_vec(&create).map_err(|error| error.to_string())?;
    if let Err(error) = link.require(agent::SERVICE_NAME, agent::METHOD_CREATE, &bytes) {
        return Err(format!("fork creation failed: {error}"));
    }
    let log = match crate::backfill::read_session_log_data(link, &child) {
        Ok(log) => log,
        Err(error) => {
            dispose_abandoned_session(link, &child);
            return Err(format!("forked session cannot be loaded: {error}"));
        }
    };
    let mut next = Model::new(&child, &child_cwd);
    next.show_reasoning = model.show_reasoning;
    next.provider.clone_from(&model.provider);
    next.model.clone_from(&model.model);
    next.reasoning_effort.clone_from(&model.reasoning_effort);
    next.agent_preset = seed_value
        .get("agentPreset")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| model.agent_preset.clone());
    if let Err(error) = crate::backfill::replay(&mut next, &log.events) {
        dispose_abandoned_session(link, &child);
        return Err(error);
    }
    crate::history::attach(&mut next);
    let initial_cwd = log.header_cwd.clone().unwrap_or_else(|| next.cwd.clone());
    crate::history::import_session(
        &mut next,
        &child,
        &log.events,
        &initial_cwd,
        log.inherited_event_count,
    );
    next.git_branch = read_git_branch(&next.cwd);
    crate::backfill::resolve_route_info(link, &mut next);
    let previous = model.session_id.clone();
    dispose_abandoned_session(link, &previous);
    *model = next;
    Ok(child)
}

/// Extracts an `fs` body error (`{error:{code,message,name}}`) from a
/// successful wire reply. The fs face reports domain failures in-band, so
/// treating `{error}` as an empty result would lie to the operator.
fn fs_reply_error(value: &Value) -> Option<String> {
    let error = value.get("error")?;
    let code = error
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or("fs-error");
    let message = error.get("message").and_then(Value::as_str).unwrap_or("");
    Some(if message.is_empty() {
        code.to_owned()
    } else {
        format!("{code}: {message}")
    })
}

/// Resolves one display path through the `fs` face (the execution-world
/// target the file reads consume).
fn resolve_fs_target(link: &HostLink, cwd: &str, path: &str) -> Result<Value, String> {
    use fr_wire::services::fs;
    let reply = link.require(
        fs::SERVICE_NAME,
        fs::METHOD_RESOLVE,
        &json!({ "path": path, "cwd": cwd }).to_string().into_bytes(),
    )?;
    let value: Value =
        serde_json::from_slice(&reply).map_err(|error| format!("fs resolve decode: {error}"))?;
    if let Some(error) = fs_reply_error(&value) {
        return Err(format!("fs resolve failed: {error}"));
    }
    value
        .get("target")
        .cloned()
        .ok_or_else(|| format!("fs resolve answered no target for \"{path}\""))
}

/// Opens the file browser at one directory for `/files` or `/attach`
/// (both start at the workspace root). Directory rows navigate; file rows
/// either open the read-only preview or attach the file's `@` mention.
#[expect(
    clippy::too_many_lines,
    reason = "one ordered pass builds the directory rows, parent row and navigation title"
)]
fn open_files_picker(
    link: &HostLink,
    model: &mut Model,
    path: &str,
    kind: PickerKind,
) -> Result<(), String> {
    use fr_wire::services::fs;
    const PICKER_ENTRIES: usize = 500;
    let target = resolve_fs_target(link, &model.cwd, path)?;
    let display = target
        .get("display_path")
        .and_then(Value::as_str)
        .unwrap_or(path)
        .to_owned();
    let reply = link.require(
        fs::SERVICE_NAME,
        fs::METHOD_LIST_DIR,
        &json!({ "target": target }).to_string().into_bytes(),
    )?;
    let value: Value =
        serde_json::from_slice(&reply).map_err(|error| format!("fs list decode: {error}"))?;
    if let Some(error) = fs_reply_error(&value) {
        return Err(format!("fs list failed: {error}"));
    }
    let entries = value
        .get("entries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut rows = Vec::new();
    let at_workspace_root =
        display == "." || display == model.cwd || display == model.cwd.trim_end_matches('/');
    let has_parent = !at_workspace_root && display != "/";
    if has_parent {
        let parent = Path::new(&display)
            .parent()
            .map_or_else(String::new, |parent| parent.to_string_lossy().into_owned());
        let parent = if parent.is_empty() {
            "."
        } else {
            parent.as_str()
        };
        rows.push(PickerRow::new(
            format!("d:{parent}"),
            "../",
            "parent directory",
        ));
    }
    let total = entries.len();
    for entry in entries.into_iter().take(PICKER_ENTRIES) {
        let Some(name) = entry.get("name").and_then(Value::as_str) else {
            continue;
        };
        let Some(entry_path) = entry
            .pointer("/target/display_path")
            .and_then(Value::as_str)
        else {
            continue;
        };
        let is_directory = entry
            .get("kind")
            .and_then(Value::as_str)
            .is_some_and(|kind| kind.eq_ignore_ascii_case("directory"));
        if is_directory {
            rows.push(PickerRow::new(
                format!("d:{entry_path}"),
                format!("{name}/"),
                "directory",
            ));
        } else {
            rows.push(PickerRow::new(
                format!("f:{entry_path}"),
                name.to_owned(),
                "file",
            ));
        }
    }
    if rows.is_empty() {
        rows.push(
            PickerRow::new("d:__empty__", "(empty directory)", "no entries to browse").disabled(),
        );
    }
    if total > PICKER_ENTRIES {
        let narrow = if kind == PickerKind::Attach {
            "/attach <path>"
        } else {
            "/files <path>"
        };
        rows.push(
            PickerRow::new(
                "d:__truncated__",
                format!("({} more entries not shown)", total - PICKER_ENTRIES),
                format!("use {narrow} to narrow the directory"),
            )
            .disabled(),
        );
    }
    let purpose = if kind == PickerKind::Attach {
        "Attach a file"
    } else {
        "Files"
    };
    let title = if at_workspace_root {
        let leaf = model
            .cwd
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .filter(|leaf| !leaf.is_empty())
            .unwrap_or("workspace");
        format!("{purpose} · {leaf}")
    } else {
        format!("{purpose} · {display}")
    };
    let mut picker = Picker::new(kind, title, rows);
    // Entering a subdirectory keeps `../` available at the top, but the
    // cursor starts on the first child: opening a directory should not
    // put "go back" under the operator's Enter finger.
    if has_parent && picker.rows.len() > 1 {
        picker.move_down();
    }
    model.open_picker(picker);
    Ok(())
}

/// Runs one `/files` command: list a directory or open a text preview.
fn run_files_command(
    link: &HostLink,
    model: &mut Model,
    args: &[String],
) -> Result<Option<String>, String> {
    match args {
        [] => list_directory(link, model, ".").map(Some),
        [verb, rest @ ..] if verb == "read" => {
            if rest.is_empty() {
                return Err("/files read needs a path.".to_owned());
            }
            read_file_preview(link, model, &rest.join(" ")).map(|()| None)
        }
        _ => list_directory(link, model, &args.join(" ")).map(Some),
    }
}

/// Lists one directory's direct children as a notice.
fn list_directory(link: &HostLink, model: &Model, path: &str) -> Result<String, String> {
    use fr_wire::services::fs;
    let target = resolve_fs_target(link, &model.cwd, path)?;
    let display = target
        .get("display_path")
        .and_then(Value::as_str)
        .unwrap_or(path);
    let reply = link.require(
        fs::SERVICE_NAME,
        fs::METHOD_LIST_DIR,
        &json!({ "target": target }).to_string().into_bytes(),
    )?;
    let value: Value =
        serde_json::from_slice(&reply).map_err(|error| format!("fs list decode: {error}"))?;
    if let Some(error) = fs_reply_error(&value) {
        return Err(format!("fs list failed: {error}"));
    }
    let entries = value
        .get("entries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut lines = vec![format!("{display}:")];
    if entries.is_empty() {
        lines.push("  (empty)".to_owned());
    }
    for entry in entries {
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                entry
                    .pointer("/target/display_path")
                    .and_then(Value::as_str)
                    .map(|path| {
                        path.trim_end_matches('/')
                            .rsplit('/')
                            .next()
                            .unwrap_or(path)
                            .to_owned()
                    })
            });
        let Some(name) = name else {
            continue;
        };
        let is_directory = entry
            .get("kind")
            .and_then(Value::as_str)
            .is_some_and(|kind| kind.eq_ignore_ascii_case("directory"));
        if is_directory {
            lines.push(format!("  d/ {name}/"));
        } else {
            lines.push(format!("  f  {name}"));
        }
    }
    lines.push(
        "Use /files to browse this directory, or /files read <path> to preview directly."
            .to_owned(),
    );
    Ok(lines.join("\n"))
}

/// Reads one text file into the read-only preview overlay.
fn read_file_preview(link: &HostLink, model: &mut Model, path: &str) -> Result<(), String> {
    use fr_wire::services::fs;
    let target = resolve_fs_target(link, &model.cwd, path)?;
    let display = target
        .get("display_path")
        .and_then(Value::as_str)
        .unwrap_or(path)
        .to_owned();
    let reply = link.require(
        fs::SERVICE_NAME,
        fs::METHOD_READ_TEXT,
        &json!({ "target": target }).to_string().into_bytes(),
    )?;
    let value: Value =
        serde_json::from_slice(&reply).map_err(|error| format!("fs read decode: {error}"))?;
    if let Some(error) = fs_reply_error(&value) {
        return Err(format!("fs read failed: {error}"));
    }
    let text = value
        .get("text")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("fs read answered no text for \"{path}\""))?;
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    if lines.is_empty() {
        lines.push("(empty file)".to_owned());
    }
    let start = lines.len().saturating_sub(2_000);
    let lines = lines.split_off(start);
    model.preview_search = None;
    model.file_preview = Some(crate::model::FilePreview {
        path: display,
        lines,
        scroll: 0,
    });
    Ok(())
}

/// Fetches the caller-visible background-job rows into the `/jobs` panel.
#[cfg(test)]
fn fetch_jobs(link: &HostLink, model: &mut Model) -> Result<(), String> {
    let rows = fetch_jobs_list(link, &model.session_id)?;
    model.set_jobs(rows);
    Ok(())
}

/// Opens one job's assembled retained output in the read-only preview.
#[cfg(test)]
fn fetch_job_output(link: &HostLink, model: &mut Model, id: &str) -> Result<(), String> {
    use fr_wire::services::jobs;
    let payload = json!({ "id": id, "caller": model.session_id, "from": 0 });
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    let reply = link.require(jobs::SERVICE_NAME, jobs::METHOD_READ_AT, &bytes)?;
    let value: Value =
        serde_json::from_slice(&reply).map_err(|error| format!("job read decode: {error}"))?;
    let mut text = String::new();
    if let Some(chunks) = value.get("chunks").and_then(Value::as_array) {
        for chunk in chunks {
            if let Some(part) = chunk.get("text").and_then(Value::as_str) {
                text.push_str(part);
            }
        }
    }
    let label = value
        .pointer("/job/label")
        .and_then(Value::as_str)
        .filter(|label| !label.is_empty())
        .unwrap_or(id);
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    if lines.is_empty() {
        lines.push("(no retained output)".to_owned());
    }
    let start = lines.len().saturating_sub(2_000);
    let lines = lines.split_off(start);
    model.preview_search = None;
    let mut preview = crate::model::JobOutputPreview::snapshot(id, label, lines);
    preview.follow_closed = true;
    model.job_output = Some(preview);
    Ok(())
}

/// Kills one job as the current session's caller (the human kill).
#[cfg(test)]
fn kill_job(link: &HostLink, model: &Model, id: &str) -> Result<(), String> {
    use fr_wire::services::jobs;
    let payload = json!({
        "id": id,
        "caller": model.session_id,
        "reason": "cancelled by the user",
    });
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    link.require(jobs::SERVICE_NAME, jobs::METHOD_KILL, &bytes)
        .map(|_reply| ())
}

/// Runs one `/jobs` command: list/open the panel, preview one output, or
/// kill one job (then refresh the panel).
#[cfg(test)]
fn run_jobs_command(
    link: &HostLink,
    model: &mut Model,
    args: &[String],
) -> Result<Option<String>, String> {
    match args {
        [] => {
            fetch_jobs(link, model)?;
            model.job_panel = true;
            Ok(None)
        }
        [verb, id] if verb == "show" => {
            fetch_job_output(link, model, id)?;
            Ok(None)
        }
        [verb, id] if verb == "kill" => {
            kill_job(link, model, id)?;
            fetch_jobs(link, model)?;
            model.job_panel = true;
            Ok(Some(format!("Job {id} kill requested.")))
        }
        [verb] if verb == "kill" || verb == "show" => Err(format!("/jobs {verb} needs a job id.")),
        _ => Err("/jobs takes [kill|show] <id> only.".to_owned()),
    }
}

/// Opens the read-only plugin inventory (`/plugins`).
fn show_plugins(link: &HostLink, model: &mut Model) -> Result<(), String> {
    use fr_wire::services::plugin_inventory;
    let reply = link.require(
        plugin_inventory::SERVICE_NAME,
        plugin_inventory::METHOD_LIST,
        b"{}",
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("plugin inventory decode failed: {error}"))?;
    let entries = value
        .get("entries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if entries.is_empty() {
        model.notice(
            "No plugin rows are available in this profile.".to_owned(),
            Level::Info,
        );
        return Ok(());
    }
    let mut lines = Vec::with_capacity(entries.len().min(500) + 1);
    lines.push(format!("{} plugin row(s)", entries.len()));
    for entry in entries.iter().take(500) {
        let id = entry.get("entryId").and_then(Value::as_str).unwrap_or("?");
        let name = entry
            .get("moduleName")
            .and_then(Value::as_str)
            .unwrap_or("?");
        let enabled = entry
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        lines.push(format!(
            "{} · {} · {}",
            id,
            name,
            if enabled { "enabled" } else { "disabled" }
        ));
    }
    model.preview_search = None;
    model.info_panel = Some(InfoPanel {
        title: "Plugins".to_owned(),
        lines,
        scroll: 0,
    });
    Ok(())
}

/// Opens the read-only active-MCP list (`/mcp`).
fn show_mcp(link: &HostLink, model: &mut Model) -> Result<(), String> {
    use fr_wire::services::mcp_resources;
    let reply = link.require(
        mcp_resources::SERVICE_NAME,
        mcp_resources::METHOD_LIST_SERVERS,
        &json!({ "sessionId": model.session_id })
            .to_string()
            .into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("MCP server list decode failed: {error}"))?;
    let servers = value
        .get("servers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if servers.is_empty() {
        model.notice(
            "No MCP servers are active in this session.".to_owned(),
            Level::Info,
        );
        return Ok(());
    }
    let mut lines = Vec::with_capacity(servers.len() + 1);
    lines.push(format!("{} active MCP server(s)", servers.len()));
    for server in &servers {
        if let Some(name) = server.as_str() {
            lines.push(format!("mcp · {name}"));
        }
    }
    model.preview_search = None;
    model.info_panel = Some(InfoPanel {
        title: "MCP servers".to_owned(),
        lines,
        scroll: 0,
    });
    Ok(())
}

/// Opens the settings namespace picker or renders one namespace.
fn run_config(link: &HostLink, model: &mut Model, args: &[String]) -> Result<(), String> {
    match args {
        [] => {
            let picker = config_picker(link)?;
            if picker.rows.is_empty() {
                model.notice(
                    "No configurable settings namespaces.".to_owned(),
                    Level::Info,
                );
            } else {
                model.open_picker(picker);
            }
            Ok(())
        }
        [namespace] => show_config_namespace(link, model, namespace),
        _ => Err("/config takes at most one namespace.".to_owned()),
    }
}

/// Builds the namespace picker from `settings LIST_NAMESPACES`.
fn config_picker(link: &HostLink) -> Result<Picker, String> {
    use fr_wire::services::settings;
    let reply = link.require(
        settings::SERVICE_NAME,
        settings::METHOD_LIST_NAMESPACES,
        b"{}",
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("settings describe decode failed: {error}"))?;
    let rows = value
        .get("namespaces")
        .and_then(Value::as_array)
        .map(|namespaces| {
            namespaces
                .iter()
                .filter_map(|namespace| {
                    let ns = namespace.get("ns")?.as_str()?.to_owned();
                    let revision = namespace
                        .get("revision")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    Some(PickerRow::new(
                        ns.clone(),
                        ns,
                        format!("revision {revision}"),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Picker::new(PickerKind::Config, "Settings namespaces", rows))
}

/// Renders one settings namespace's redacted view.
fn show_config_namespace(
    link: &HostLink,
    model: &mut Model,
    namespace: &str,
) -> Result<(), String> {
    use fr_wire::services::settings;
    let reply = link.require(
        settings::SERVICE_NAME,
        settings::METHOD_LIST_NAMESPACES,
        b"{}",
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("settings describe decode failed: {error}"))?;
    let view = value
        .get("namespaces")
        .and_then(Value::as_array)
        .and_then(|namespaces| {
            namespaces
                .iter()
                .find(|entry| entry.get("ns").and_then(Value::as_str) == Some(namespace))
        })
        .ok_or_else(|| format!("settings namespace \"{namespace}\" is not configurable"))?;
    let mut lines = vec![
        format!("namespace: {namespace}"),
        format!(
            "revision: {}",
            view.get("revision").and_then(Value::as_u64).unwrap_or(0)
        ),
    ];
    for (label, key) in [("value", "value"), ("base", "base"), ("user", "user")] {
        lines.push(format!("{label}:"));
        lines.push(
            serde_json::to_string_pretty(view.get(key).unwrap_or(&Value::Null))
                .unwrap_or_else(|_| "null".to_owned()),
        );
    }
    model.preview_search = None;
    model.info_panel = Some(InfoPanel {
        title: format!("Config · {namespace}"),
        lines,
        scroll: 0,
    });
    Ok(())
}

/// Opens the credential prompt or reports the built-in refs.
fn run_key(link: &HostLink, model: &mut Model, args: &[String]) -> Result<(), String> {
    use fr_wire::services::credentials;
    match args {
        [] => {
            let refs = ["DEEPSEEK_API_KEY", "OPENAI_API_KEY", "ANTHROPIC_API_KEY"];
            let mut lines = vec!["Provider credentials".to_owned()];
            for reference in refs {
                let reply = link.require(
                    credentials::SERVICE_NAME,
                    credentials::METHOD_DESCRIBE,
                    &json!({ "ref": reference }).to_string().into_bytes(),
                )?;
                let value: Value = serde_json::from_slice(&reply)
                    .map_err(|error| format!("credential describe decode failed: {error}"))?;
                let configured = value
                    .get("configured")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let source = value
                    .get("source")
                    .and_then(Value::as_str)
                    .unwrap_or("none");
                lines.push(format!(
                    "{} · {} · source {source}",
                    reference,
                    if configured { "set" } else { "unset" }
                ));
            }
            lines.push("Use /key <ref> to store a value; /key unset <ref> removes it.".to_owned());
            model.preview_search = None;
            model.info_panel = Some(InfoPanel {
                title: "Credentials".to_owned(),
                lines,
                scroll: 0,
            });
            Ok(())
        }
        [verb, reference] if verb == "unset" => {
            link.require(
                credentials::SERVICE_NAME,
                credentials::METHOD_UNSET,
                &json!({ "ref": reference }).to_string().into_bytes(),
            )?;
            model.notice(format!("Credential removed for {reference}."), Level::Info);
            Ok(())
        }
        [reference] => {
            model.secret_prompt = Some(SecretPrompt {
                reference: reference.clone(),
                value: String::new(),
            });
            model.secret_caret = None;
            model.secret_reveal = false;
            Ok(())
        }
        _ => Err("/key takes [<ref>|unset <ref>].".to_owned()),
    }
}

/// Stores one masked prompt value and clears the model slot.
fn store_credential(link: &HostLink, reference: &str, value: &str) -> (String, bool) {
    use fr_wire::services::credentials;
    match link.require(
        credentials::SERVICE_NAME,
        credentials::METHOD_SET,
        &json!({ "ref": reference, "value": value })
            .to_string()
            .into_bytes(),
    ) {
        Ok(_) => (format!("Credential stored for {reference}."), true),
        Err(error) => (format!("Credential store failed: {error}"), false),
    }
}

/// Opens the latest turn's changed-file summary (`/changes`).
fn run_changes(link: &HostLink, model: &mut Model, args: &[String]) -> Result<(), String> {
    match args {
        [] => show_changes_summary(link, model),
        [index] => {
            let index = index
                .parse::<usize>()
                .map_err(|_error| "/changes index must be a non-negative integer.".to_owned())?;
            show_changes_diff(link, model, &index.to_string())
        }
        _ => Err("/changes takes at most one file index.".to_owned()),
    }
}

/// Reads the current marker's summary and opens the file picker.
fn show_changes_summary(link: &HostLink, model: &mut Model) -> Result<(), String> {
    use fr_wire::services::workspace_changes;
    let Some(marker) = model.changes else {
        model.notice(
            "No workspace changes recorded in this session.".to_owned(),
            Level::Info,
        );
        return Ok(());
    };
    let reply = link.require(
        workspace_changes::SERVICE_NAME,
        workspace_changes::METHOD_SUMMARY,
        &json!({ "sessionId": model.session_id, "seq": marker.seq })
            .to_string()
            .into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("workspace changes decode failed: {error}"))?;
    let Some(summary) = value.get("summary") else {
        model.notice(
            "No workspace changes are recorded for the latest turn.".to_owned(),
            Level::Info,
        );
        return Ok(());
    };
    let files = summary
        .get("files")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut lines = vec![
        format!(
            "turn {} · {} file(s) · +{} / -{}",
            summary.get("turn").and_then(Value::as_u64).unwrap_or(0),
            summary.get("total").and_then(Value::as_u64).unwrap_or(0),
            summary.get("added").and_then(Value::as_u64).unwrap_or(0),
            summary.get("deleted").and_then(Value::as_u64).unwrap_or(0)
        ),
        "Choose a file to view its diff.".to_owned(),
    ];
    let mut rows = Vec::with_capacity(files.len());
    for (index, file) in files.iter().enumerate() {
        let display = file
            .get("display")
            .and_then(Value::as_str)
            .unwrap_or("?")
            .to_owned();
        let added = file.get("added").and_then(Value::as_u64).unwrap_or(0);
        let deleted = file.get("deleted").and_then(Value::as_u64).unwrap_or(0);
        lines.push(format!("{display} · +{added} / -{deleted}"));
        rows.push(PickerRow::new(
            index.to_string(),
            display,
            format!("+{added} / -{deleted}"),
        ));
    }
    model.preview_search = None;
    model.info_panel = Some(InfoPanel {
        title: "Workspace changes".to_owned(),
        lines,
        scroll: 0,
    });
    if !rows.is_empty() {
        model.open_picker(Picker::new(PickerKind::Changes, "Changed files", rows));
    }
    Ok(())
}

/// Reads one changed file's diff and renders it in the info overlay.
fn show_changes_diff(link: &HostLink, model: &mut Model, index: &str) -> Result<(), String> {
    use fr_wire::services::workspace_changes;
    let Some(marker) = model.changes else {
        model.notice(
            "No workspace changes recorded in this session.".to_owned(),
            Level::Info,
        );
        return Ok(());
    };
    let index = index
        .parse::<usize>()
        .map_err(|_error| "workspace change index must be a non-negative integer".to_owned())?;
    let reply = link.require(
        workspace_changes::SERVICE_NAME,
        workspace_changes::METHOD_DIFF,
        &json!({ "sessionId": model.session_id, "seq": marker.seq, "index": index })
            .to_string()
            .into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("workspace diff decode failed: {error}"))?;
    let Some(diff) = value.get("diff") else {
        model.notice(
            "That changed file has no comparison.".to_owned(),
            Level::Info,
        );
        return Ok(());
    };
    let title = diff
        .get("display")
        .and_then(Value::as_str)
        .unwrap_or("diff")
        .to_owned();
    let mut lines = Vec::new();
    match diff.get("kind").and_then(Value::as_str).unwrap_or("") {
        "text" => {
            if diff.get("coarse").and_then(Value::as_bool) == Some(true) {
                lines.push("(whole-file replacement)".to_owned());
            }
            for hunk in diff
                .get("hunks")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                lines.push(format!(
                    "@@ -{},{} +{},{} @@",
                    hunk.get("oldStart").and_then(Value::as_u64).unwrap_or(0),
                    hunk.get("oldLines").and_then(Value::as_u64).unwrap_or(0),
                    hunk.get("newStart").and_then(Value::as_u64).unwrap_or(0),
                    hunk.get("newLines").and_then(Value::as_u64).unwrap_or(0)
                ));
                for line in hunk
                    .get("lines")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    if let Some(line) = line.as_str() {
                        lines.push(line.to_owned());
                    }
                }
            }
        }
        "binary" => lines.push("Binary file; no line diff.".to_owned()),
        "oversized" => lines.push("File exceeds the diff size cap.".to_owned()),
        _ => lines.push("No comparison is available.".to_owned()),
    }
    model.preview_search = None;
    model.info_panel = Some(InfoPanel {
        title: format!("Diff · {title}"),
        lines,
        scroll: 0,
    });
    Ok(())
}

/// Opens the retained-terminal picker or runs one terminal command.
fn run_terminal(link: &HostLink, model: &mut Model, args: &[String]) -> Result<(), String> {
    match args {
        [] => open_terminal_picker(link, model),
        [verb] if verb == "list" => open_terminal_picker(link, model),
        [verb] if verb == "new" => {
            model.open_picker(terminal_shell_picker(link)?);
            Ok(())
        }
        [verb, shell] if verb == "new" => create_terminal(link, model, Some(shell)),
        [verb, id] if verb == "close" => close_terminal(link, model, id),
        [verb, id, title @ ..] if verb == "rename" && !title.is_empty() => {
            rename_terminal(link, model, id, &title.join(" "))
        }
        [id] => attach_terminal(link, model, id),
        _ => Err(
            "/terminal takes [list|new [<shell>]|close <id>|rename <id> <title>|<id>].".to_owned(),
        ),
    }
}

/// Opens the retained-terminal picker (`/terminal` and `/terminal list`).
fn open_terminal_picker(link: &HostLink, model: &mut Model) -> Result<(), String> {
    let picker = terminal_picker(link, model)?;
    if picker.rows.is_empty() {
        model.notice(
            "No terminals are retained for this session; use /terminal new.".to_owned(),
            Level::Info,
        );
    } else {
        model.open_picker(picker);
    }
    Ok(())
}

/// Builds the retained-terminal picker.
fn terminal_picker(link: &HostLink, model: &Model) -> Result<Picker, String> {
    use fr_wire::services::terminals_browser;
    let reply = link.require(
        terminals_browser::SERVICE_NAME,
        terminals_browser::METHOD_LIST,
        &json!({ "sessionId": model.session_id })
            .to_string()
            .into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("terminal list decode failed: {error}"))?;
    let rows = crate::terminal_view::parse_rows(&value)
        .into_iter()
        .map(|row| PickerRow::new(row.id.clone(), row.title.clone(), row.detail()))
        .collect();
    Ok(Picker::new(PickerKind::Terminal, "Terminals", rows))
}

/// Builds the shell picker for `/terminal new`.
fn terminal_shell_picker(link: &HostLink) -> Result<Picker, String> {
    use fr_wire::services::terminals_browser;
    let reply = link.require(
        terminals_browser::SERVICE_NAME,
        terminals_browser::METHOD_SHELLS,
        b"{}",
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("terminal shell list decode failed: {error}"))?;
    let rows = value
        .get("shells")
        .and_then(Value::as_array)
        .map(|shells| {
            shells
                .iter()
                .filter_map(|shell| {
                    let path = shell.get("path")?.as_str()?.to_owned();
                    let name = shell
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or(&path)
                        .to_owned();
                    Some(PickerRow::new(path.clone(), name, path))
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Picker::new(PickerKind::Shell, "Shells", rows))
}

/// The terminal overlay's body dimensions (border excluded).
fn terminal_overlay_size() -> Option<(u16, u16)> {
    crossterm::terminal::size()
        .ok()
        .map(|(cols, rows)| (cols.saturating_sub(2).max(2), rows.saturating_sub(2).max(1)))
}

/// Creates one terminal and attaches it.
fn create_terminal(link: &HostLink, model: &mut Model, shell: Option<&str>) -> Result<(), String> {
    use fr_wire::services::terminals_browser;
    let id = format!("term-{}", uuid::Uuid::new_v4().simple());
    let (cols, rows) = terminal_overlay_size().unwrap_or((80, 24));
    let mut request = json!({
        "sessionId": model.session_id,
        "cwd": model.cwd,
        "request": { "id": id, "cols": cols, "rows": rows }
    });
    if let Some(shell) = shell {
        request["request"]["shellPath"] = json!(shell);
    }
    let reply = link.require(
        terminals_browser::SERVICE_NAME,
        terminals_browser::METHOD_CREATE,
        &request.to_string().into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("terminal create decode failed: {error}"))?;
    browser_error(&value)?;
    attach_terminal(link, model, &id)
}

/// Opens the attach stream for one terminal.
fn attach_terminal(link: &HostLink, model: &mut Model, id: &str) -> Result<(), String> {
    use fr_wire::services::terminals_browser;
    let reply = link.require(
        terminals_browser::SERVICE_NAME,
        terminals_browser::METHOD_ATTACH_OPEN,
        &json!({ "sessionId": model.session_id, "id": id, "projection": "ansi" })
            .to_string()
            .into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("terminal attach decode failed: {error}"))?;
    browser_error(&value)?;
    let mut view = crate::terminal_view::TerminalView::from_open(id, &value)?;
    view.set_scrollback_limit(model.terminal_scrollback);
    model.terminal = Some(view);
    Ok(())
}

/// Closes one terminal.
fn close_terminal(link: &HostLink, model: &mut Model, id: &str) -> Result<(), String> {
    use fr_wire::services::terminals_browser;
    let reply = link.require(
        terminals_browser::SERVICE_NAME,
        terminals_browser::METHOD_CLOSE,
        &json!({ "sessionId": model.session_id, "id": id })
            .to_string()
            .into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("terminal close decode failed: {error}"))?;
    browser_error(&value)?;
    if model.terminal.as_ref().is_some_and(|view| view.id == id) {
        model.terminal = None;
    }
    model.notice(format!("Terminal {id} closed."), Level::Info);
    Ok(())
}

/// Renames one terminal.
fn rename_terminal(
    link: &HostLink,
    model: &mut Model,
    id: &str,
    title: &str,
) -> Result<(), String> {
    use fr_wire::services::terminals_browser;
    let reply = link.require(
        terminals_browser::SERVICE_NAME,
        terminals_browser::METHOD_RENAME,
        &json!({ "sessionId": model.session_id, "id": id, "title": title })
            .to_string()
            .into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("terminal rename decode failed: {error}"))?;
    browser_error(&value)?;
    model.notice(format!("Terminal {id} renamed."), Level::Info);
    Ok(())
}

/// Sends one input command through the attach poll's deposit arm.
fn send_terminal_deposit(
    link: &HostLink,
    view: &crate::terminal_view::TerminalView,
    command: &Value,
) -> Result<(), String> {
    use fr_wire::services::terminals_browser;
    let reply = link.require(
        terminals_browser::SERVICE_NAME,
        terminals_browser::METHOD_ATTACH_POLL,
        &json!({ "streamId": view.stream_id, "deposit": command })
            .to_string()
            .into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("terminal deposit decode failed: {error}"))?;
    browser_error(&value)
}

/// Encodes bytes as standard base64 (used for the OSC 52 clipboard fallback).
fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        out.push(char::from(TABLE[usize::from(first >> 2)]));
        out.push(char::from(
            TABLE[usize::from((first & 0x03) << 4 | second >> 4)],
        ));
        if chunk.len() > 1 {
            out.push(char::from(
                TABLE[usize::from((second & 0x0f) << 2 | third >> 6)],
            ));
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(char::from(TABLE[usize::from(third & 0x3f)]));
        } else {
            out.push('=');
        }
    }
    out
}

/// Copies text through the first available system clipboard command, falling
/// back to the OSC 52 terminal sequence.
fn copy_text<W: std::io::Write>(out: &mut W, text: &str) -> Result<(), String> {
    use std::io::Write as _;
    use std::process::{Command, Stdio};
    for (program, args) in [
        ("wl-copy", &[][..]),
        ("xclip", &["-selection", "clipboard"][..]),
        ("pbcopy", &[][..]),
    ] {
        let Ok(mut child) = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            continue;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        if child.wait().is_ok_and(|status| status.success()) {
            return Ok(());
        }
    }
    write!(out, "\x1b]52;c;{}\x07", base64_encode(text.as_bytes()))
        .map_err(|error| format!("clipboard write failed: {error}"))?;
    out.flush()
        .map_err(|error| format!("clipboard flush failed: {error}"))
}

/// Suspends the TUI terminal modes for an external editor. The alternate
/// screen is toggled only when the TUI itself owns one; main-screen mode
/// keeps the terminal scrollback the operator was looking at.
fn suspend_terminal_for_editor<W: std::io::Write>(
    out: &mut W,
    alternate_screen: bool,
) -> std::io::Result<()> {
    use crossterm::event::{DisableBracketedPaste, DisableMouseCapture};
    use crossterm::terminal::LeaveAlternateScreen;
    if alternate_screen {
        crossterm::execute!(
            out,
            LeaveAlternateScreen,
            DisableBracketedPaste,
            DisableMouseCapture
        )
    } else {
        crossterm::execute!(out, DisableBracketedPaste)
    }
}

/// Restores the terminal modes after the external editor exits, mirroring
/// [`suspend_terminal_for_editor`].
fn resume_terminal_after_editor<W: std::io::Write>(
    out: &mut W,
    alternate_screen: bool,
) -> std::io::Result<()> {
    use crossterm::event::{EnableBracketedPaste, EnableMouseCapture};
    use crossterm::terminal::EnterAlternateScreen;
    if alternate_screen {
        crossterm::execute!(
            out,
            EnterAlternateScreen,
            EnableBracketedPaste,
            EnableMouseCapture
        )
    } else {
        crossterm::execute!(out, EnableBracketedPaste)
    }
}

/// Runs `$VISUAL`/`$EDITOR` on the draft text, temporarily suspending the
/// terminal modes and restoring the same modes when the editor exits.
fn run_external_editor<W: std::io::Write>(
    out: &mut W,
    initial: &str,
    alternate_screen: bool,
) -> Result<String, String> {
    use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
    let editor = std::env::var("VISUAL")
        .or_else(|_| std::env::var("EDITOR"))
        .unwrap_or_else(|_| "vi".to_owned());
    if editor.trim().is_empty() {
        return Err("$VISUAL/$EDITOR is empty".to_owned());
    }
    let path = std::env::temp_dir().join(format!("fr-tui-draft-{}.md", uuid::Uuid::new_v4()));
    std::fs::write(&path, initial).map_err(|error| format!("draft write failed: {error}"))?;
    let _ = disable_raw_mode();
    let _ = suspend_terminal_for_editor(out, alternate_screen);
    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("{editor} \"$1\""))
        .arg("sh")
        .arg(&path)
        .status();
    let _ = resume_terminal_after_editor(out, alternate_screen);
    let _ = enable_raw_mode();
    let result = match status {
        Ok(status) if status.success() => std::fs::read_to_string(&path)
            .map_err(|error| format!("external editor read failed: {error}")),
        Ok(status) => Err(format!("external editor exited with {status}")),
        Err(error) => Err(format!("external editor failed to start: {error}")),
    };
    let _ = std::fs::remove_file(&path);
    result
}

/// Reads a raster image from the system clipboard (best effort across
/// wl-paste/xclip/pngpaste), stores it as a temp PNG and inserts an `@path`
/// mention at the composer caret so the normal submission pipeline saves it
/// through the attachments service.
fn paste_clipboard_image(
    _link: &HostLink,
    model: &mut Model,
) -> Result<std::path::PathBuf, String> {
    use std::process::{Command, Stdio};
    let mut bytes = Vec::new();
    for (program, args) in [
        ("wl-paste", &["--type", "image/png"][..]),
        (
            "xclip",
            &["-selection", "clipboard", "-t", "image/png", "-o"][..],
        ),
        ("pngpaste", &["-"][..]),
    ] {
        let Ok(output) = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
        else {
            continue;
        };
        if output.status.success() && !output.stdout.is_empty() {
            bytes = output.stdout;
            break;
        }
    }
    if bytes.is_empty() {
        return Err("No image in the system clipboard.".to_owned());
    }
    let path = std::env::temp_dir().join(format!("fr-clipboard-{}.png", uuid::Uuid::new_v4()));
    std::fs::write(&path, &bytes)
        .map_err(|error| format!("clipboard image write failed: {error}"))?;
    let mention = format!("@{}", path.display());
    let mut caret = model.caret.min(model.input.len());
    while caret > 0 && !model.input.is_char_boundary(caret) {
        caret -= 1;
    }
    let needs_space = caret > 0
        && !model.input[..caret]
            .chars()
            .next_back()
            .is_some_and(char::is_whitespace);
    let insert = if needs_space {
        format!(" {mention} ")
    } else {
        format!("{mention} ")
    };
    model.input.insert_str(caret, &insert);
    model.caret = caret + insert.len();
    model.preferred_visual_col = None;
    model.invalidate_completion();
    Ok(path)
}

/// Sends input bytes to the attached terminal and surfaces a deposit error.
fn dispatch_terminal_send(link: &HostLink, model: &mut Model, data: &str) {
    let error = model.terminal.as_mut().and_then(|view| {
        if view.closed || !view.writable {
            return None;
        }
        let command = view.input_command(data);
        send_terminal_deposit(link, view, &command).err()
    });
    if let Some(message) = error {
        model.notice(message, Level::Error);
    }
}

/// Propagates terminal-size changes to an attached PTY as a `resize`
/// deposit command (the terminal view keeps the last sent dimensions).
fn sync_terminal_resize(link: &HostLink, model: &mut Model) {
    let Some((cols, rows)) = terminal_overlay_size() else {
        return;
    };
    let error = model.terminal.as_mut().and_then(|view| {
        view.resize_command(cols, rows)
            .and_then(|command| send_terminal_deposit(link, view, &command).err())
    });
    if let Some(message) = error {
        model.notice(message, Level::Error);
    }
}

/// Polls the open attach stream and folds its frames.
///
/// Returns whether the view changed (so an idle terminal does not repaint).
fn poll_terminal(link: &HostLink, model: &mut Model) -> Result<bool, String> {
    use fr_wire::services::terminals_browser;
    let Some(view) = model.terminal.as_mut() else {
        return Ok(false);
    };
    if view.closed {
        return Ok(false);
    }
    let reply = link.require(
        terminals_browser::SERVICE_NAME,
        terminals_browser::METHOD_ATTACH_POLL,
        &json!({ "streamId": view.stream_id, "cursor": view.cursor })
            .to_string()
            .into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("terminal poll decode failed: {error}"))?;
    view.apply_poll(&value)
}

/// Extracts a value-shaped browser refusal (`{error:{message}}`).
fn browser_error(value: &Value) -> Result<(), String> {
    if let Some(error) = value.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("terminal request refused");
        if let Some(cause) = error.pointer("/details/cause").and_then(Value::as_str) {
            return Err(format!("{message}: {cause}"));
        }
        return Err(message.to_owned());
    }
    Ok(())
}

/// Opens one child session in the read-only Ctrl+R preview. The
/// observation face reads live and stored sessions alike; the preview
/// carries a bounded message tail, never the whole child transcript.
/// Builds the bounded message tail both preview kinds share.
fn message_preview_lines(events: &[fr_wire::event::SessionEvent]) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let push = |lines: &mut Vec<String>, prefix: &str, text: &str, cap: usize| {
        for line in text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .take(cap)
        {
            lines.push(format!("{prefix}{line}"));
        }
    };
    for event in events {
        match &event.data {
            SessionEventData::UserMessage(message) => {
                let text = crate::model::message_text(message);
                push(&mut lines, "user: ", &text, 40);
            }
            SessionEventData::AssistantMessage(data) => {
                let text = crate::model::message_text(&data.message);
                push(&mut lines, "assistant: ", &text, 40);
                if let Ok(value) = serde_json::to_value(&data.message)
                    && let Some(blocks) = value.get("content").and_then(Value::as_array)
                {
                    for block in blocks {
                        if block.get("type").and_then(Value::as_str) == Some("reasoning")
                            && let Some(reasoning) = block.get("text").and_then(Value::as_str)
                        {
                            push(&mut lines, "thinking: ", reasoning, 20);
                        }
                    }
                }
            }
            SessionEventData::ToolCall(call) => {
                let args = call.arguments.lines().next().unwrap_or("");
                lines.push(format!(
                    "tool: {} {}",
                    call.name,
                    crate::ui::truncate_to_width(args, 160)
                ));
            }
            SessionEventData::ToolResult(result) => {
                let text = crate::model::message_text(&result.message);
                push(&mut lines, "result: ", &text, 20);
            }
            SessionEventData::Unknown(unknown) if unknown.type_name == "compaction/summary" => {
                if let Some(summary) = unknown.data.get("summary").and_then(Value::as_str) {
                    push(&mut lines, "compacted: ", summary, 10);
                }
            }
            _ => {}
        }
    }
    if lines.is_empty() {
        return vec!["(no messages yet)".to_owned()];
    }
    let start = lines.len().saturating_sub(120);
    lines.split_off(start)
}

/// Refreshes the subagent tree from the catalog's `listDescendants` face.
fn refresh_subagent_tree(link: &HostLink, model: &mut Model) -> Result<bool, String> {
    use fr_wire::services::subagents;
    let payload = json!({ "rootSessionId": model.session_id });
    let reply = link.require(
        subagents::SERVICE_NAME,
        subagents::METHOD_LIST_DESCENDANTS,
        &payload.to_string().into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("subagent descendants decode failed: {error}"))?;
    if let Some(error) = value.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("subagent descendants refused");
        return Err(message.to_owned());
    }
    let entries = value
        .get("entries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Ok(model.apply_descendant_rows(&entries))
}

fn open_subagent_preview(link: &HostLink, model: &mut Model, target: &str) -> Result<(), String> {
    let observed = observe_session_via_persistence(link, target)?;
    let events: Vec<fr_wire::event::SessionEvent> = observed
        .events
        .into_iter()
        .map(serde_json::from_value)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("preview events decode failed: {error}"))?;
    let lines = message_preview_lines(&events);
    let title = model
        .subagents
        .iter()
        .find(|row| row.id == target)
        .and_then(|row| row.label.clone())
        .unwrap_or_else(|| target.to_owned());
    let same_preview = model
        .subagent_preview
        .as_ref()
        .is_some_and(|preview| preview.heading == "Subagent" && preview.id == target);
    let previous_scroll = model
        .subagent_preview
        .as_ref()
        .filter(|preview| preview.heading == "Subagent" && preview.id == target)
        .map_or(0, |preview| preview.scroll);
    if !same_preview {
        model.preview_search = None;
    }
    model.subagent_preview = Some(crate::model::SubagentPreview {
        heading: "Subagent".to_owned(),
        id: target.to_owned(),
        title,
        lines,
        scroll: previous_scroll,
    });
    Ok(())
}

/// Recursively walks the session-parent map into depth/last flags.
fn walk_tree(
    id: &str,
    depth: usize,
    last: bool,
    children: &std::collections::HashMap<String, Vec<String>>,
    visited: &mut std::collections::HashSet<String>,
    ordered: &mut Vec<(String, usize, bool)>,
) {
    if !visited.insert(id.to_owned()) {
        return;
    }
    ordered.push((id.to_owned(), depth, last));
    let Some(kids) = children.get(id) else {
        return;
    };
    let total = kids.len();
    for (index, kid) in kids.iter().enumerate() {
        walk_tree(
            kid,
            depth + 1,
            index + 1 == total,
            children,
            visited,
            ordered,
        );
    }
}

/// The `/tree` picker: this folder's stored sessions arranged by their
/// `parentSession` lineage, with the current/live rows visible but disabled.
#[expect(
    clippy::too_many_lines,
    reason = "the tree builder fetches headers/live state, sorts the lineage and builds indented picker rows"
)]
fn tree_picker(link: &HostLink, model: &Model) -> Result<Picker, String> {
    use fr_wire::services::{agent, session_persistence};
    let reply = link.require(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_PERSISTED_LIST,
        b"{}",
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("session listing reply decode failed: {error}"))?;
    let listed = value
        .get("sessions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut headers: std::collections::HashMap<String, (Value, i64, String)> =
        std::collections::HashMap::new();
    for row in listed {
        let Some(header) = row.get("header").filter(|header| !header.is_null()) else {
            continue;
        };
        let Some(id) = header.get("id").and_then(Value::as_str) else {
            continue;
        };
        let cwd = header
            .get("cwd")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if cwd != model.cwd && id != model.session_id {
            continue;
        }
        let created_at = header
            .get("createdAt")
            .and_then(Value::as_i64)
            .unwrap_or_default();
        headers.insert(id.to_owned(), (header.clone(), created_at, cwd));
        if headers.len() >= 100 {
            break;
        }
    }
    let ids: Vec<&str> = headers.keys().map(String::as_str).collect();
    let reply = link
        .require(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE_SET,
            &json!({ "sessionIds": ids }).to_string().into_bytes(),
        )
        .map_err(|error| format!("session live lookup failed: {error}"))?;
    let live: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("session live lookup decode failed: {error}"))?;
    let live = live.get("live").cloned().unwrap_or_else(|| json!({}));
    let mut children: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    let mut roots: Vec<String> = Vec::new();
    for (id, (header, created_at, _)) in &headers {
        let parent = header
            .get("parentSession")
            .and_then(Value::as_str)
            .filter(|parent| headers.contains_key(*parent) && *parent != id);
        if let Some(parent) = parent {
            children
                .entry(parent.to_owned())
                .or_default()
                .push(id.clone());
        } else {
            roots.push(id.clone());
        }
        let _ = created_at;
    }
    let sort_ids =
        |ids: &mut Vec<String>,
         headers: &std::collections::HashMap<String, (Value, i64, String)>| {
            ids.sort_by(|left, right| {
                let lc = headers.get(left).map_or(0, |(_, created, _)| *created);
                let rc = headers.get(right).map_or(0, |(_, created, _)| *created);
                lc.cmp(&rc).then_with(|| left.cmp(right))
            });
        };
    sort_ids(&mut roots, &headers);
    for kids in children.values_mut() {
        sort_ids(kids, &headers);
    }
    let mut ordered: Vec<(String, usize, bool)> = Vec::new();
    let mut visited = std::collections::HashSet::new();
    for (index, root) in roots.iter().enumerate() {
        walk_tree(
            root,
            0,
            index + 1 == roots.len(),
            &children,
            &mut visited,
            &mut ordered,
        );
    }
    let now = current_epoch_ms();
    let mut rows = Vec::new();
    for (id, depth, last) in ordered {
        let Some((header, created_at, _)) = headers.get(&id) else {
            continue;
        };
        let prefix = if depth == 0 {
            String::new()
        } else {
            format!(
                "{}{} ",
                "  ".repeat(depth.saturating_sub(1)),
                if last { "└─" } else { "├─" }
            )
        };
        let title = if id == model.session_id {
            model
                .title
                .clone()
                .filter(|title| !title.trim().is_empty())
                .unwrap_or_else(|| "(untitled)".to_owned())
        } else {
            listed_title(link, header, false)
                .filter(|title| !title.trim().is_empty())
                .unwrap_or_else(|| "(untitled)".to_owned())
        };
        let current_marker = if id == model.session_id { " *" } else { "" };
        let id8: String = id.chars().take(8).collect();
        let mut detail = format!("{} · {id8}", relative_age(now, *created_at));
        if header
            .get("parentSession")
            .is_some_and(|value| !value.is_null())
        {
            detail.push_str(" · [fork]");
        }
        if header.get("origin").and_then(Value::as_str) == Some("subagent") {
            detail.push_str(" · [subagent]");
        }
        let is_live = live.get(&id).and_then(Value::as_bool).unwrap_or(false);
        let disabled = is_live || id == model.session_id;
        let mut row = PickerRow::new(id, format!("{prefix}{title}{current_marker}"), detail);
        if disabled {
            row = row.disabled();
        }
        rows.push(row);
    }
    Ok(Picker::new(PickerKind::Tree, "Session tree", rows))
}

/// Opens the read-only preview for one `/resume` candidate (Ctrl+V).
///
/// The picker stays open underneath; Esc closes the preview and returns
/// to the same filtered row list.
fn open_session_preview(link: &HostLink, model: &mut Model, target: &str) -> Result<(), String> {
    let observed = observe_session_via_persistence(link, target)?;
    let events: Vec<fr_wire::event::SessionEvent> = observed
        .events
        .into_iter()
        .map(serde_json::from_value)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("preview events decode failed: {error}"))?;
    let lines = message_preview_lines(&events);
    let title = crate::backfill::fetch_title(link, target)
        .ok()
        .flatten()
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| target.chars().take(8).collect());
    model.preview_search = None;
    model.subagent_preview = Some(crate::model::SubagentPreview {
        heading: "Session".to_owned(),
        id: target.to_owned(),
        title,
        lines,
        scroll: 0,
    });
    Ok(())
}

/// Interrupts one child as the parent operator (the dsh `user` authority
/// arm: the parent session owns the child).
fn interrupt_subagent(link: &HostLink, model: &Model, target: &str) -> Result<(), String> {
    use fr_wire::services::subagents;
    let payload = json!({
        "targetSessionId": target,
        "authority": { "kind": "user", "parentSessionId": model.session_id },
    });
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    link.require(subagents::SERVICE_NAME, subagents::METHOD_INTERRUPT, &bytes)
        .map(|_reply| ())
}

/// Sends one parent-to-child message (the dsh `sendMessage` adjacency
/// face; the manager owns the parent/child policy refusal).
fn send_subagent_message(
    link: &HostLink,
    model: &Model,
    target: &str,
    text: &str,
) -> Result<(), String> {
    use fr_wire::services::subagents;
    let payload = json!({
        "sender": model.session_id,
        "targetId": target,
        "content": [{ "type": "text", "text": text }],
    });
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    link.require(subagents::SERVICE_NAME, subagents::METHOD_SEND, &bytes)
        .map(|_reply| ())
}

/// The `/schedule delete|history` picker: this session's active reminders.
///
/// The id is an opaque service key; the operator chooses by title and
/// scheduled time instead of copying it out of a notice.
fn schedule_picker(link: &HostLink, model: &Model, kind: PickerKind) -> Result<Picker, String> {
    use fr_wire::services::schedule;
    let request = json!({ "sessionId": model.session_id });
    let value = schedule_call(link, schedule::METHOD_LIST, &request)?;
    let records = value
        .get("records")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let rows = records
        .iter()
        .filter_map(|record| {
            let id = record.get("id").and_then(Value::as_str)?;
            let title = record
                .get("title")
                .and_then(Value::as_str)
                .filter(|title| !title.trim().is_empty())
                .unwrap_or("(untitled reminder)");
            let kind_label = record.get("kind").and_then(Value::as_str).unwrap_or("?");
            let at = record
                .get("scheduledAt")
                .and_then(Value::as_str)
                .unwrap_or("");
            Some(PickerRow::new(
                id,
                title,
                format!("{kind_label} · {at} · {id}"),
            ))
        })
        .collect();
    let title = if kind == PickerKind::ScheduleDelete {
        "Delete a reminder"
    } else {
        "Reminder delivery history"
    };
    Ok(Picker::new(kind, title, rows))
}

/// The `/schedule` command: list this session's active reminders, the full
/// catalog, one task's delivery history, or delete one task.
#[expect(
    clippy::too_many_lines,
    reason = "the /schedule subcommands share one wire dispatch and render table"
)]
fn schedule_notice(link: &HostLink, model: &Model, args: &[String]) -> (String, bool) {
    use fr_wire::services::schedule;
    let verb = args.first().map_or("list", String::as_str);
    let rest = args.get(1..).unwrap_or(&[]);
    match verb {
        "list" | "" => {
            if !rest.is_empty() {
                return ("/schedule list takes no arguments.".to_owned(), false);
            }
            let request = json!({ "sessionId": model.session_id });
            match schedule_call(link, schedule::METHOD_LIST, &request) {
                Ok(value) => {
                    let records = value
                        .get("records")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    if records.is_empty() {
                        return ("No active reminders for this session.".to_owned(), true);
                    }
                    let mut lines = vec!["Active reminders for this session:".to_owned()];
                    for record in &records {
                        lines.push(format!("  {}", schedule_row(record)));
                    }
                    lines.push(
                        "Use /schedule history (picker), /schedule delete (picker), or /schedule catalog."
                            .to_owned(),
                    );
                    (lines.join("\n"), true)
                }
                Err(error) => (format!("Schedule list failed: {error}"), false),
            }
        }
        "catalog" => {
            if !rest.is_empty() {
                return ("/schedule catalog takes no arguments.".to_owned(), false);
            }
            match schedule_call(link, schedule::METHOD_CATALOG, &json!({})) {
                Ok(value) => {
                    let entries = value
                        .get("entries")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    if entries.is_empty() {
                        return ("No reminders are stored.".to_owned(), true);
                    }
                    let mut lines = vec!["All stored reminders:".to_owned()];
                    for entry in &entries {
                        let status = entry
                            .get("status")
                            .and_then(Value::as_str)
                            .unwrap_or("unknown");
                        let session = entry
                            .get("sessionId")
                            .and_then(Value::as_str)
                            .unwrap_or("?");
                        lines.push(format!(
                            "  {} [{}] ({session})",
                            schedule_row(entry),
                            status
                        ));
                    }
                    (lines.join("\n"), true)
                }
                Err(error) => (format!("Schedule catalog failed: {error}"), false),
            }
        }
        "history" => {
            let Some(id) = rest.first() else {
                return ("/schedule history needs a reminder id.".to_owned(), false);
            };
            let limit = rest
                .get(1)
                .map_or(Ok(10), |limit| limit.parse::<u64>())
                .unwrap_or(10)
                .clamp(1, 100);
            let request = json!({
                "sessionId": model.session_id,
                "id": id,
                "limit": limit,
            });
            match schedule_call(link, schedule::METHOD_HISTORY, &request) {
                Ok(value) => {
                    if let Some(code) = value.get("code").and_then(Value::as_str) {
                        return (format!("Schedule history failed: {code}"), false);
                    }
                    let records = value
                        .get("records")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    if records.is_empty() {
                        return (format!("Reminder {id} has no deliveries yet."), true);
                    }
                    let mut lines = vec![format!("Delivery history for {id}:")];
                    for record in &records {
                        lines.push(format!("  {}", delivery_row(record)));
                    }
                    (lines.join("\n"), true)
                }
                Err(error) => (format!("Schedule history failed: {error}"), false),
            }
        }
        "delete" => {
            let Some(id) = rest.first() else {
                return ("/schedule delete needs a reminder id.".to_owned(), false);
            };
            let request = json!({ "sessionId": model.session_id, "id": id });
            match schedule_call(link, schedule::METHOD_DELETE, &request) {
                Ok(value) => {
                    if value.get("deleted").and_then(Value::as_bool) == Some(true) {
                        (format!("Reminder deleted: {id}"), true)
                    } else {
                        let code = value
                            .get("code")
                            .and_then(Value::as_str)
                            .unwrap_or("schedule_not_found");
                        (format!("Schedule delete failed: {code}"), false)
                    }
                }
                Err(error) => (format!("Schedule delete failed: {error}"), false),
            }
        }
        other => (
            format!(
                "Unknown /schedule subcommand \"{other}\". Usage: /schedule [list|catalog|history <id> [limit]|delete <id>]"
            ),
            false,
        ),
    }
}

/// One schedule service call over the wire.
fn schedule_call(link: &HostLink, method: u32, request: &Value) -> Result<Value, String> {
    let bytes = serde_json::to_vec(request).map_err(|error| error.to_string())?;
    let reply = link.require(fr_wire::services::schedule::SERVICE_NAME, method, &bytes)?;
    serde_json::from_slice(&reply).map_err(|error| error.to_string())
}

/// One reminder row (`id · title · kind · scheduledAt`).
fn schedule_row(record: &Value) -> String {
    let id = record.get("id").and_then(Value::as_str).unwrap_or("?");
    let title = record.get("title").and_then(Value::as_str).unwrap_or("");
    let kind = record.get("kind").and_then(Value::as_str).unwrap_or("?");
    let at = record
        .get("scheduledAt")
        .and_then(Value::as_str)
        .unwrap_or("");
    format!("{id} · {title} · {kind} · {at}")
}

/// One delivery history row (the receipt's time and message id).
fn delivery_row(record: &Value) -> String {
    let at = record
        .pointer("/receipt/deliveredAt")
        .or_else(|| record.pointer("/receipt/scheduledAt"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let message = record
        .pointer("/receipt/messageId")
        .and_then(Value::as_str)
        .unwrap_or("");
    let prompt = record.get("prompt").and_then(Value::as_str).unwrap_or("");
    format!("{at} · message {message} · {prompt}")
}

/// Merges restored queued texts in front of the current draft, separated by
/// a blank line (pi `restoreQueuedMessagesToEditor` keeps the live draft).
fn merge_restored_text(model: &mut Model, texts: &[String]) {
    if texts.is_empty() {
        return;
    }
    let joined = texts.join("\n\n");
    if model.input.trim().is_empty() {
        model.input = joined;
    } else {
        model.input = format!("{joined}\n\n{}", model.input);
    }
    model.caret = model.input.len();
    model.preferred_visual_col = None;
    model.last_edit_action = EditAction::None;
    model.last_yank = None;
    model.invalidate_completion();
}

/// Reads the durable inbox projection state (`{next-step, next-turn}`) for
/// this session through `session-projections STATE_OF`.
fn inbox_state(link: &HostLink, session: &str) -> Option<Value> {
    use fr_wire::services::session_projections;
    let request = json!({
        "id": session,
        "key": fr_wire::inbox::PROJECTION_KEY,
    });
    let bytes = serde_json::to_vec(&request).ok()?;
    let reply = link
        .require(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            &bytes,
        )
        .ok()?;
    let value: Value = serde_json::from_slice(&reply).ok()?;
    let state = value.get("state")?;
    (!state.is_null()).then(|| state.clone())
}

/// Best-effort reconstruction of a queued message's text from its content
/// blocks (cold/external submissions; local rows keep their exact text).
fn inbox_message_text(message: &Value) -> String {
    let mut parts = Vec::new();
    if let Some(blocks) = message.get("content").and_then(Value::as_array) {
        for block in blocks {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if let Some(text) = block.get("text").and_then(Value::as_str) {
                        parts.push(text.to_owned());
                    }
                }
                Some("file") => {
                    let path = block
                        .get("path")
                        .or_else(|| block.get("name"))
                        .and_then(Value::as_str);
                    if let Some(path) = path {
                        parts.push(format!("@{path}"));
                    } else {
                        parts.push("[file]".to_owned());
                    }
                }
                Some("image") => {
                    let name = block
                        .get("name")
                        .or_else(|| block.get("path"))
                        .and_then(Value::as_str)
                        .unwrap_or("image");
                    parts.push(format!("[image: {name}]"));
                }
                Some(other) => parts.push(format!("[{other}]")),
                None => {}
            }
        }
    } else if let Some(text) = message.get("text").and_then(Value::as_str) {
        parts.push(text.to_owned());
    }
    parts.join("\n")
}

/// Reconciles the local pending preview with the durable `inbox` projection:
/// `next-step` rows are Steering, `next-turn` rows are Follow-up (pi display
/// order). Local rows keep their full text; claimed rows stay until their
/// turn settles. Returns false when the projection cannot be read.
fn sync_queue_from_inbox(link: &HostLink, model: &mut Model) -> bool {
    let Some(state) = inbox_state(link, &model.session_id) else {
        return false;
    };
    let mut reconciled: Vec<QueuedPrompt> = Vec::new();
    for (key, mode) in [
        ("next-step", QueueMode::Steer),
        ("next-turn", QueueMode::FollowUp),
    ] {
        let Some(list) = state.get(key).and_then(Value::as_array) else {
            continue;
        };
        for message in list {
            let Some(id) = message.get("id").and_then(Value::as_str) else {
                continue;
            };
            if reconciled.iter().any(|row| row.id == id) {
                continue;
            }
            let local = model.queue.iter().find(|row| row.id == id);
            let full_text = local
                .map(|row| row.full_text.clone())
                .filter(|text| !text.is_empty())
                .unwrap_or_else(|| inbox_message_text(message));
            let text = local
                .map(|row| row.text.clone())
                .filter(|text| !text.is_empty())
                .unwrap_or_else(|| full_text.lines().next().unwrap_or("").to_owned());
            reconciled.push(QueuedPrompt {
                id: id.to_owned(),
                text,
                full_text,
                mode,
                claimed: false,
            });
        }
    }
    for local in &model.queue {
        // Keep local rows the projection has not caught up with yet (a
        // prompt submitted moments ago can be absent from a stale snapshot);
        // durable splice/turn events are what retire local rows.
        if !reconciled.iter().any(|row| row.id == local.id) {
            reconciled.push(local.clone());
        }
    }
    model.queue = reconciled;
    true
}

/// Removes one still-pending item from the durable inbox.
fn remove_inbox_item(link: &HostLink, session: &str, item_id: &str) -> Result<bool, String> {
    use fr_wire::services::agent;
    let request = json!({
        "sessionId": session,
        "itemId": item_id,
        "action": { "kind": "remove" },
    });
    let bytes = serde_json::to_vec(&request).map_err(|error| error.to_string())?;
    let reply = link.require(agent::SERVICE_NAME, agent::METHOD_INBOX_MUTATE, &bytes)?;
    let value: Value = serde_json::from_slice(&reply).map_err(|error| error.to_string())?;
    Ok(value.get("accepted").and_then(Value::as_bool) == Some(true))
}

/// Restores every unclaimed queued prompt (Steering first, then Follow-up)
/// into the editor in front of the current draft. Returns the notice text
/// and level; host refusals still keep the local text and report them.
fn restore_queue(link: &HostLink, model: &mut Model) -> (String, Level, bool) {
    let synced = sync_queue_from_inbox(link, model);
    let mut ordered: Vec<QueuedPrompt> = model
        .queue
        .iter()
        .filter(|row| !row.claimed && row.mode == QueueMode::Steer)
        .cloned()
        .collect();
    ordered.extend(
        model
            .queue
            .iter()
            .filter(|row| !row.claimed && row.mode == QueueMode::FollowUp)
            .cloned(),
    );
    if ordered.is_empty() {
        return (
            "No queued messages to restore".to_owned(),
            Level::Info,
            !synced,
        );
    }
    let mut texts = Vec::with_capacity(ordered.len());
    let mut restored_ids = Vec::new();
    let mut refused = 0_usize;
    for row in &ordered {
        match remove_inbox_item(link, &model.session_id, &row.id) {
            Ok(true) => {
                let text = if row.full_text.is_empty() {
                    row.text.clone()
                } else {
                    row.full_text.clone()
                };
                texts.push(text);
                restored_ids.push(row.id.clone());
            }
            Ok(false) | Err(_) => refused += 1,
        }
    }
    if !restored_ids.is_empty() {
        model.queue.retain(|row| !restored_ids.contains(&row.id));
        merge_restored_text(model, &texts);
    }
    let _ = sync_queue_from_inbox(link, model);
    if texts.is_empty() {
        return (
            format!(
                "No queued messages were restored ({refused} could not be removed from the host)"
            ),
            Level::Warn,
            true,
        );
    }
    let count = texts.len();
    let noun = if count == 1 { "message" } else { "messages" };
    let mut message = format!("Restored {count} queued {noun} to editor");
    if refused > 0 {
        use std::fmt::Write as _;
        let _ = write!(
            message,
            " ({refused} could not be confirmed removed from the host)"
        );
    }
    let keep_inbox = !synced || refused > 0;
    (
        message,
        if refused > 0 {
            Level::Warn
        } else {
            Level::Info
        },
        keep_inbox,
    )
}

/// Restores one queued item into the editor (the `/queue edit <n>` and
/// `QueueEdit` picker path) without overwriting the current draft.
fn restore_queue_item(link: &HostLink, model: &mut Model, item_id: &str) -> Result<String, String> {
    let _ = sync_queue_from_inbox(link, model);
    let Some(row) = model.queue.iter().find(|row| row.id == item_id).cloned() else {
        return Err("That queued prompt is no longer pending.".to_owned());
    };
    if row.claimed {
        return Err(
            "That queued prompt is already being processed; wait for the turn to consume it."
                .to_owned(),
        );
    }
    let accepted = remove_inbox_item(link, &model.session_id, &row.id)
        .map_err(|error| format!("Queue restore failed: {error}"))?;
    if !accepted {
        model.queue.retain(|queued| queued.id != row.id);
        let _ = sync_queue_from_inbox(link, model);
        return Err("That queued prompt is no longer pending on the host.".to_owned());
    }
    model.queue.retain(|queued| queued.id != row.id);
    let text = if row.full_text.is_empty() {
        row.text
    } else {
        row.full_text
    };
    merge_restored_text(model, &[text]);
    let _ = sync_queue_from_inbox(link, model);
    Ok("Restored 1 queued message to editor".to_owned())
}

/// The `/queue drop|steer|edit` picker: the current preview rows.
///
/// The position is a moving index over a live queue; the picker carries
/// the durable message id and the host re-resolves the position at
/// confirmation time.
fn queue_picker(model: &Model, kind: PickerKind) -> Picker {
    let rows = model
        .queue
        .iter()
        .enumerate()
        .map(|(index, queued)| {
            let label = if queued.text.trim().is_empty() {
                "(empty prompt)"
            } else {
                queued.text.as_str()
            };
            let mut detail = format!("#{} · {} · {}", index + 1, queued.mode.label(), queued.id);
            if queued.claimed {
                detail.push_str(" · claimed · no longer pending");
            }
            let row = PickerRow::new(queued.id.clone(), label, detail);
            if queued.claimed { row.disabled() } else { row }
        })
        .collect();
    let title = match kind {
        PickerKind::QueueDrop => "Drop a queued prompt",
        PickerKind::QueueSteer => "Steer a queued prompt",
        PickerKind::QueueEdit => "Edit a queued prompt",
        _ => "Queued prompts",
    };
    Picker::new(kind, title, rows)
}

/// The `/queue` command: list the pending preview rows, or drop/edit/steer
/// one by its 1-based position through the agent inbox mutation face.
#[expect(
    clippy::too_many_lines,
    reason = "the /queue subcommands share one mutation and preview-update path"
)]
fn queue_notice(link: &HostLink, model: &mut Model, args: &[String]) -> (String, bool) {
    use fr_wire::services::agent;
    let verb = args.first().map_or("list", String::as_str);
    if matches!(verb, "list" | "") {
        if model.queue.is_empty() {
            return ("The queue is empty.".to_owned(), true);
        }
        let mut lines = vec!["Queued prompts:".to_owned()];
        for (index, queued) in model.queue.iter().enumerate() {
            lines.push(format!(
                "  {}. [{}] {}{}  ({})",
                index + 1,
                queued.mode.label(),
                queued.text,
                if queued.claimed { " [claimed]" } else { "" },
                queued.id
            ));
        }
        lines.push(
            "Use /queue drop|steer (picker) or /queue edit <n> to restore a prompt to the editor."
                .to_owned(),
        );
        return (lines.join("\n"), true);
    }
    let Some(raw_index) = args.get(1) else {
        return (format!("/queue {verb} needs a 1-based position."), false);
    };
    let Ok(index) = raw_index.parse::<usize>() else {
        return (
            format!("Queue position \"{raw_index}\" is not a number."),
            false,
        );
    };
    let Some(queued) = index
        .checked_sub(1)
        .and_then(|index| model.queue.get(index))
    else {
        return (format!("Queue position {index} is out of range."), false);
    };
    let item_id = queued.id.clone();
    if verb == "edit" {
        if args.get(2..).is_some_and(|rest| !rest.is_empty()) {
            return (
                "Use /queue edit <n> to restore the full prompt to the editor; edit it there."
                    .to_owned(),
                false,
            );
        }
        return match restore_queue_item(link, model, &item_id) {
            Ok(message) => (message, true),
            Err(message) => (message, false),
        };
    }
    let action = match verb {
        "drop" => json!({ "kind": "remove" }),
        "steer" => json!({ "kind": "steer" }),
        other => {
            return (
                format!(
                    "Unknown /queue subcommand \"{other}\". Usage: /queue [list|drop|edit|steer <n>]"
                ),
                false,
            );
        }
    };
    let request = json!({
        "sessionId": model.session_id,
        "itemId": item_id,
        "action": action,
    });
    let bytes = match serde_json::to_vec(&request) {
        Ok(bytes) => bytes,
        Err(error) => return (format!("Queue request encode failed: {error}"), false),
    };
    let reply = match link.require(agent::SERVICE_NAME, agent::METHOD_INBOX_MUTATE, &bytes) {
        Ok(reply) => reply,
        Err(error) => return (format!("Queue mutation failed: {error}"), false),
    };
    let value: Value = match serde_json::from_slice(&reply) {
        Ok(value) => value,
        Err(error) => return (format!("Queue reply decode failed: {error}"), false),
    };
    if value.get("accepted").and_then(Value::as_bool) != Some(true) {
        return (
            "The queue item is no longer pending; the durable inbox changed first.".to_owned(),
            false,
        );
    }
    match verb {
        "drop" => {
            if let Some(position) = index.checked_sub(1) {
                model.queue.remove(position);
            }
        }
        "steer" => {
            if let Some(position) = index.checked_sub(1)
                && let Some(row) = model.queue.get_mut(position)
            {
                row.claimed = true;
            }
        }
        _ => {}
    }
    (format!("Queue item {index} {verb} accepted."), true)
}

/// `/attach <path>`: resolve the file and add its `@` mention to the draft.
fn attach_path(model: &mut Model, path: &str) -> (String, bool) {
    let Some(resolved) = resolve_mention_path(&model.cwd, path) else {
        return (
            format!("Cannot attach \"{path}\": not a readable regular file."),
            false,
        );
    };
    let display = resolved.strip_prefix(&model.cwd).map_or_else(
        |_| resolved.to_string_lossy().into_owned(),
        |path| path.to_string_lossy().into_owned(),
    );
    let mention = format!("@{}", crate::complete::mention_escape(&display));
    if !model.input.is_empty() && !model.input.ends_with(char::is_whitespace) {
        model.input.push(' ');
    }
    model.input.push_str(&mention);
    model.caret = model.input.len();
    model.invalidate_completion();
    (
        format!("Added {mention} to the prompt; send it to attach the file."),
        true,
    )
}

/// Pins or unpins the current session through the workspace registry.
fn set_session_pin(link: &HostLink, session: &str, pinned: bool) -> Result<(), String> {
    use fr_wire::services::workspace;
    let method = if pinned {
        workspace::METHOD_PIN_SESSION
    } else {
        workspace::METHOD_UNPIN_SESSION
    };
    let bytes = json!({ "sessionId": session }).to_string().into_bytes();
    link.require(workspace::SERVICE_NAME, method, &bytes)
        .map(|_reply| ())
}

/// Archives or unarchives the current session through the workspace
/// registry.
fn set_session_archive(link: &HostLink, session: &str, archived: bool) -> Result<(), String> {
    use fr_wire::services::workspace;
    let method = if archived {
        workspace::METHOD_ARCHIVE_SESSION
    } else {
        workspace::METHOD_UNARCHIVE_SESSION
    };
    let bytes = json!({ "sessionId": session }).to_string().into_bytes();
    link.require(workspace::SERVICE_NAME, method, &bytes)
        .map(|_reply| ())
}

/// Resolves the Agent preset a fresh session should run (the dsh
/// Resolves the Agent preset a fresh session should run (the dsh
/// `composeAgent(undefined)` default arm: `presets.resolve(undefined)` =
/// the registry's `selected-default ?? default`).
///
/// The roster is optional: a build composing no registry refuses the
/// resolve, which is the dsh `presets === undefined` arm and leaves the
/// session plain native. A refusal is a stderr diagnostic, never a
/// create blocker — a TUI that could not start a session because a preset
/// face hiccuped would be worse than one that starts plain native and
/// says so.
fn resolve_default_agent_preset(link: &HostLink) -> Option<String> {
    match resolve_agent_preset(link, None) {
        Ok(preset) => Some(preset),
        Err(error) => {
            let _ = writeln_stderr(&format!(
                "fr: tui: the preset resolve failed ({error}); creating the session plain native"
            ));
            None
        }
    }
}

/// Resolves one preset (the dsh `resolve(id?)`): a named id, or the
/// registry default when `id` is `None`. An empty body is the resolve-
/// the-default payload the wire face accepts.
///
/// # Errors
///
/// The transport refusal text (a registry not composed, or a write
/// failure); the domain `agent-preset/not-found` rides the same text so
/// the caller can print it verbatim.
fn resolve_agent_preset(link: &HostLink, id: Option<&str>) -> Result<String, String> {
    use fr_wire::services::agent_presets;
    let request = id.map_or_else(|| json!({}), |id| json!({ "agentPreset": id }));
    let bytes = serde_json::to_vec(&request).map_err(|error| error.to_string())?;
    let reply = link.require(
        agent_presets::SERVICE_NAME,
        agent_presets::METHOD_RESOLVE,
        &bytes,
    )?;
    serde_json::from_slice::<Value>(&reply)
        .ok()
        .and_then(|value| {
            value
                .get("agentPreset")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
        })
        .ok_or_else(|| "the preset resolve reply carried no agentPreset".to_owned())
}

/// Adopts one persisted session with the TUI preflight.
///
/// The resume payload carries the configured route (provider/model/
/// reasoning-effort), the dsh resumer obligation: the driver seeds its
/// first request from `AgentOptions`, never from the persisted header, so
/// an adopted session without a route fails its first turn before any
/// request (`agent ... has no provider/model`). The headless runner's
/// resume carries the same three fields.
fn adopt_session(
    link: &HostLink,
    session_id: &str,
    cwd: &str,
    provider: Option<&str>,
    model: Option<&str>,
    effort: Option<&str>,
) -> Result<Option<String>, String> {
    let live = json!({ "sessionId": session_id });
    let live_bytes = serde_json::to_vec(&live).map_err(|error| error.to_string())?;
    let reply = link.require(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_LIVE,
        &live_bytes,
    )?;
    if serde_json::from_slice::<Value>(&reply)
        .ok()
        .and_then(|value| value.get("live").and_then(Value::as_bool))
        .unwrap_or(false)
    {
        return Err(format!(
            "session \"{session_id}\" is live in this process, so the TUI runner cannot own an exclusive run interval"
        ));
    }
    let observed = observe_session_via_persistence(link, session_id)?;
    let Some(header) = observed.header.filter(|header| !header.is_null()) else {
        return Err(format!(
            "session \"{session_id}\" does not exist; omit --session-id to start a new Session"
        ));
    };
    let header: fr_wire::event::SessionHeader =
        serde_json::from_value(header).map_err(|error| error.to_string())?;
    // A preset-carrying session is adoptable: the registry row ships in
    // every entry bundle and the driver mount re-applies the recorded
    // preset's restriction/presentation/caps faces on attach (Phase 9f;
    // the fr-agent-preset registry composes on the TUI entry too). The
    // former refusal here guarded the web-only registry era (W3-b); dsh's
    // own terminal adopts preset sessions the same way.
    if header.origin.is_some() {
        return Err(format!(
            "session \"{session_id}\" is a subagent session and cannot be driven directly"
        ));
    }
    let Some(recorded) = header.cwd.as_deref() else {
        return Err(format!(
            "session \"{session_id}\" recorded no working directory, so it cannot be adopted"
        ));
    };
    if recorded != cwd {
        return Err(format!(
            "session \"{session_id}\" was recorded in \"{recorded}\", not \"{cwd}\""
        ));
    }
    let mut resume = json!({ "sessionId": session_id });
    if let Some(provider) = provider {
        resume["provider"] = json!(provider);
    }
    if let Some(model) = model {
        resume["model"] = json!(model);
    }
    if let Some(effort) = effort {
        resume["reasoningEffort"] = json!(effort);
    }
    let resume_bytes = serde_json::to_vec(&resume).map_err(|error| error.to_string())?;
    link.require(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_RESUME,
        &resume_bytes,
    )?;
    // The header-carried preset (a create-carried session has no
    // `agent-preset/selected` record): the footer must name it from the
    // first frame, through the same header-init the projection fold
    // reads. An older selection record the backfill replays overrides it
    // live (last-wins).
    Ok(header.agent_preset)
}

/// One key, paste, pointer gesture, or terminal resize delivered by the
/// polling thread.
#[derive(Debug)]
enum UiEvent {
    Key(crossterm::event::KeyEvent),
    Paste(String),
    Mouse(crossterm::event::MouseEvent),
    Resize,
}

/// One command execution's reply.
#[derive(Debug)]
struct CommandReply {
    line: String,
    reply: Result<Value, String>,
}

/// One completion universe computed off the UI thread.
///
/// The universe needs a synchronous `require` into the commands/skills
/// services, and that call parks on a plugin instance lock while a command
/// (e.g. `/compact`) runs inside that instance. Computing it on the loop
/// thread therefore froze the whole TUI until the command finished, so the
/// tick hands the work to `spawn_blocking` and folds the answer here.
#[derive(Debug)]
struct CompletionReply {
    query: CompletionQuery,
    items: Vec<CompletionItem>,
    diagnostic: Option<String>,
}

/// One background worker request from the UI thread.
#[derive(Debug)]
enum WorkerRequest {
    /// Switch the worker to a new session.
    SetSession(String),
    /// Refresh the jobs list from the service baseline.
    RefreshJobs,
    /// Open live follow for one job.
    StartFollow(String),
    /// Stop the current follow.
    StopFollow,
    /// Kill one live job, then refresh the list.
    KillJob {
        /// The target job identity.
        id: String,
        /// The status to restore when the KILL request fails.
        previous_status: String,
    },
    /// Refresh the schedule count/next timestamp.
    RefreshSchedule,
    /// Refresh the retained terminal count.
    RefreshTerminals,
    /// Refresh changes for a specific durable seq.
    ChangesFor(u64),
}

/// One background worker reply folded on the UI thread.
#[derive(Debug)]
enum WorkerReply {
    /// The full caller-visible job list.
    Jobs { rows: Vec<JobRow> },
    /// The job refresh failed; the panel keeps its last list and shows stale.
    JobsFailed { message: String },
    /// One follow stream opened.
    FollowOpened { id: String, job: JobRow },
    /// Incremental follow output/status.
    FollowFrames {
        id: String,
        text: String,
        lossy: bool,
        closed: bool,
        cursor: u64,
        job: Option<JobRow>,
    },
    /// One follow stream failed.
    FollowFailed { id: String, message: String },
    /// One kill request settled.
    KillResult {
        id: String,
        result: Result<(), String>,
        previous_status: String,
    },
    /// The active reminder count and earliest scheduled instant.
    Schedule { count: usize, next_ms: Option<i64> },
    /// The schedule refresh failed.
    ScheduleFailed { message: String },
    /// The retained terminal count.
    Terminals { count: usize },
    /// The terminal list refresh failed.
    TerminalsFailed { message: String },
    /// The workspace-changes summary total for one seq.
    Changes { seq: u64, total: Option<usize> },
}

/// One session-tagged worker reply drained on the UI thread.
#[derive(Debug)]
struct WorkerReport {
    /// The worker session that produced the reply.
    session: String,
    /// The reply value.
    reply: WorkerReply,
}

/// Short backoff while the bounded worker reply lane is full.
const REPLY_RETRY_DELAY: Duration = Duration::from_millis(5);

/// Sends one session-tagged worker reply, applying backpressure while running.
fn send_worker_report(
    tx: &Sender<WorkerReport>,
    stop: &AtomicBool,
    session: &str,
    reply: WorkerReply,
) {
    let mut report = WorkerReport {
        session: session.to_owned(),
        reply,
    };
    loop {
        match tx.try_send(report) {
            Ok(()) | Err(TrySendError::Closed(_)) => return,
            Err(TrySendError::Full(returned)) => {
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                report = returned;
                std::thread::sleep(REPLY_RETRY_DELAY);
            }
        }
    }
}

/// Stops and joins the background workers on every `ui_loop` exit path.
struct AuxWorkerGuard {
    /// Shared stop flag.
    stop: Arc<AtomicBool>,
    /// The background thread handles, joined on the first stop.
    handles: Vec<std::thread::JoinHandle<()>>,
}

impl AuxWorkerGuard {
    /// Adopts one spawned thread handle so teardown joins it.
    fn push_handle(&mut self, handle: Option<std::thread::JoinHandle<()>>) {
        if let Some(handle) = handle {
            self.handles.push(handle);
        }
    }

    /// Signals every worker to stop and joins them once.
    fn stop_and_join(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        for handle in self.handles.drain(..) {
            let _ = handle.join();
        }
    }
}

impl Drop for AuxWorkerGuard {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

/// One workspace-history batch imported off-thread.
struct HistoryImport {
    /// The workspace whose history file this batch belongs to.
    cwd: String,
    /// The imported session id.
    session: String,
    /// The session's direct human prompts with event times.
    prompts: Vec<(i64, String)>,
}

/// Enqueues one history batch without letting teardown block on a full lane.
fn send_history_batch(
    tx: &Sender<HistoryImport>,
    stop: &AtomicBool,
    mut batch: HistoryImport,
) -> bool {
    loop {
        match tx.try_send(batch) {
            Ok(()) => return true,
            Err(TrySendError::Closed(_)) => return false,
            Err(TrySendError::Full(returned)) => {
                if stop.load(Ordering::SeqCst) {
                    return false;
                }
                batch = returned;
                std::thread::sleep(REPLY_RETRY_DELAY);
            }
        }
    }
}

/// Spawns the one-shot startup importer that walks earlier workspace sessions
/// newest-first and hands their prompts to the UI thread. Older prompts past
/// the composer history cap would be trimmed anyway, so the walk stops once
/// that many prompts were handed over.
fn spawn_history_import(
    link: HostLink,
    cwd: String,
    current: String,
    stop: Arc<AtomicBool>,
    reply_tx: Sender<HistoryImport>,
) -> Option<std::thread::JoinHandle<()>> {
    let spawned = std::thread::Builder::new()
        .name("fr-tui:history-import".to_owned())
        .spawn(move || {
            if stop.load(Ordering::SeqCst) {
                return;
            }
            let imported = crate::history::imported_sessions(&cwd);
            let mut budget = crate::history::MAX_HISTORY_ENTRIES;
            for session in crate::history::workspace_session_ids(&link, &cwd) {
                if stop.load(Ordering::SeqCst) || budget == 0 {
                    break;
                }
                if session == current || imported.contains(&session) {
                    continue;
                }
                let Ok(log) = crate::backfill::read_session_log_data(&link, &session) else {
                    continue;
                };
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let initial_cwd = log.header_cwd.as_deref().unwrap_or(&cwd);
                let prompts: Vec<(i64, String)> = crate::history::session_prompts(
                    &log.events,
                    initial_cwd,
                    log.inherited_event_count,
                )
                .into_iter()
                .filter(|prompt| prompt.cwd == cwd)
                .map(|prompt| (prompt.time, prompt.text))
                .collect();
                budget = budget.saturating_sub(prompts.len());
                let batch = HistoryImport {
                    cwd: cwd.clone(),
                    session,
                    prompts,
                };
                if !send_history_batch(&reply_tx, stop.as_ref(), batch) {
                    break;
                }
            }
        });
    match spawned {
        Ok(handle) => Some(handle),
        Err(error) => {
            let _ = writeln_stderr(&format!(
                "fr: tui: history import thread spawn failed: {error}"
            ));
            None
        }
    }
}

/// One polled follow frame batch.
struct FollowBatch {
    text: String,
    lossy: bool,
    closed: bool,
    cursor: u64,
    job: Option<JobRow>,
}

/// Spawns the off-thread observer for jobs, follow streams, schedule,
/// terminals and workspace changes. The UI thread never blocks on these
/// service reads.
#[expect(
    clippy::too_many_lines,
    reason = "the poll loop is one ordered worker state machine"
)]
fn spawn_aux_worker(
    link: HostLink,
    session_id: String,
    stop: Arc<AtomicBool>,
    reply_tx: Sender<WorkerReport>,
) -> (Sender<WorkerRequest>, std::thread::JoinHandle<()>) {
    let (request_tx, mut request_rx) = channel::<WorkerRequest>(64);
    let handle = std::thread::Builder::new()
        .name("fr-tui:aux-worker".to_owned())
        .spawn(move || {
            let mut session = session_id;
            let mut feed: Option<(u64, u64)> = None;
            let mut baseline_pending = true;
            let mut jobs_error_sent = false;
            let mut follow: Option<(String, u64)> = None;
            let mut schedule_due = true;
            let mut schedule_error_sent = false;
            let mut terminal_error_sent = false;
            let mut changes_seq: Option<u64> = None;
            let mut next_jobs = std::time::Instant::now();
            let mut next_follow = std::time::Instant::now();
            let mut next_schedule = std::time::Instant::now();
            let mut next_terminals = std::time::Instant::now();
            let send_worker_reply =
                |tx: &Sender<WorkerReport>, session: &str, reply: WorkerReply| {
                    send_worker_report(tx, &stop, session, reply);
                };
            while !stop.load(Ordering::SeqCst) {
                while let Ok(request) = request_rx.try_recv() {
                    match request {
                        WorkerRequest::SetSession(next) => {
                            session = next;
                            feed = None;
                            baseline_pending = true;
                            jobs_error_sent = false;
                            follow = None;
                            schedule_due = true;
                            schedule_error_sent = false;
                            terminal_error_sent = false;
                            changes_seq = None;
                            next_jobs = std::time::Instant::now();
                            next_schedule = std::time::Instant::now();
                            next_terminals = std::time::Instant::now();
                        }
                        WorkerRequest::RefreshJobs => {
                            baseline_pending = true;
                            jobs_error_sent = false;
                            next_jobs = std::time::Instant::now();
                        }
                        WorkerRequest::StartFollow(id) => {
                            follow = None;
                            match open_job_follow(&link, &session, &id) {
                                Ok((token, job)) => {
                                    follow = Some((id.clone(), token));
                                    send_worker_reply(
                                        &reply_tx,
                                        &session,
                                        WorkerReply::FollowOpened { id, job },
                                    );
                                    next_follow = std::time::Instant::now();
                                }
                                Err(message) => {
                                    send_worker_reply(
                                        &reply_tx,
                                        &session,
                                        WorkerReply::FollowFailed { id, message },
                                    );
                                }
                            }
                        }
                        WorkerRequest::StopFollow => follow = None,
                        WorkerRequest::KillJob {
                            id,
                            previous_status,
                        } => {
                            let result = kill_job_with_session(&link, &session, &id);
                            baseline_pending = true;
                            next_jobs = std::time::Instant::now();
                            send_worker_reply(
                                &reply_tx,
                                &session,
                                WorkerReply::KillResult {
                                    id,
                                    result,
                                    previous_status,
                                },
                            );
                        }
                        WorkerRequest::RefreshSchedule => {
                            schedule_due = true;
                            next_schedule = std::time::Instant::now();
                        }
                        WorkerRequest::RefreshTerminals => {
                            next_terminals = std::time::Instant::now();
                        }
                        WorkerRequest::ChangesFor(seq) => changes_seq = Some(seq),
                    }
                }
                let now = std::time::Instant::now();
                if now >= next_jobs {
                    if feed.is_none() {
                        match lifecycle_subscribe(&link, &session) {
                            Ok((token, cursor)) => feed = Some((token, cursor)),
                            Err(message) => {
                                if !baseline_pending && !jobs_error_sent {
                                    jobs_error_sent = true;
                                    send_worker_reply(
                                        &reply_tx,
                                        &session,
                                        WorkerReply::JobsFailed { message },
                                    );
                                }
                            }
                        }
                    }
                    if baseline_pending {
                        match fetch_jobs_list(&link, &session) {
                            Ok(rows) => {
                                baseline_pending = false;
                                jobs_error_sent = false;
                                send_worker_reply(&reply_tx, &session, WorkerReply::Jobs { rows });
                            }
                            Err(message) => {
                                if !jobs_error_sent {
                                    jobs_error_sent = true;
                                    send_worker_reply(
                                        &reply_tx,
                                        &session,
                                        WorkerReply::JobsFailed { message },
                                    );
                                }
                            }
                        }
                    } else if let Some((token, cursor)) = feed {
                        match lifecycle_rows(&link, &session, token, cursor) {
                            Ok((changed, cursor, rows)) => {
                                feed = Some((token, cursor));
                                jobs_error_sent = false;
                                if changed {
                                    send_worker_reply(
                                        &reply_tx,
                                        &session,
                                        WorkerReply::Jobs { rows },
                                    );
                                }
                            }
                            Err(message) => {
                                feed = None;
                                if !jobs_error_sent {
                                    jobs_error_sent = true;
                                    send_worker_reply(
                                        &reply_tx,
                                        &session,
                                        WorkerReply::JobsFailed { message },
                                    );
                                }
                            }
                        }
                    }
                    next_jobs = now + Duration::from_millis(200);
                }
                if let Some((id, token)) = follow.clone()
                    && now >= next_follow
                {
                    match poll_job_follow(&link, token) {
                        Ok(batch) => {
                            let closed = batch.closed;
                            send_worker_reply(
                                &reply_tx,
                                &session,
                                WorkerReply::FollowFrames {
                                    id,
                                    text: batch.text,
                                    lossy: batch.lossy,
                                    closed,
                                    cursor: batch.cursor,
                                    job: batch.job,
                                },
                            );
                            if closed {
                                follow = None;
                            }
                        }
                        Err(message) => {
                            send_worker_reply(
                                &reply_tx,
                                &session,
                                WorkerReply::FollowFailed { id, message },
                            );
                            follow = None;
                        }
                    }
                    next_follow = now + Duration::from_millis(100);
                }
                if schedule_due && now >= next_schedule {
                    match fetch_schedule_snapshot(&link, &session) {
                        Ok((count, next_ms)) => {
                            schedule_due = false;
                            schedule_error_sent = false;
                            send_worker_reply(
                                &reply_tx,
                                &session,
                                WorkerReply::Schedule { count, next_ms },
                            );
                        }
                        Err(message) => {
                            next_schedule = now + Duration::from_secs(2);
                            if !schedule_error_sent {
                                schedule_error_sent = true;
                                send_worker_reply(
                                    &reply_tx,
                                    &session,
                                    WorkerReply::ScheduleFailed { message },
                                );
                            }
                        }
                    }
                }
                if now >= next_terminals {
                    match fetch_terminal_count(&link, &session) {
                        Ok(count) => {
                            terminal_error_sent = false;
                            send_worker_reply(
                                &reply_tx,
                                &session,
                                WorkerReply::Terminals { count },
                            );
                        }
                        Err(message) => {
                            if !terminal_error_sent {
                                terminal_error_sent = true;
                                send_worker_reply(
                                    &reply_tx,
                                    &session,
                                    WorkerReply::TerminalsFailed { message },
                                );
                            }
                        }
                    }
                    next_terminals = now + Duration::from_secs(1);
                }
                if let Some(seq) = changes_seq.take() {
                    let total = fetch_changes_total(&link, &session, seq).ok().flatten();
                    send_worker_reply(&reply_tx, &session, WorkerReply::Changes { seq, total });
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        })
        .expect("the aux worker thread starts");
    (request_tx, handle)
}

/// Converts a JS-safe integer-valued f64 timestamp into epoch milliseconds.
#[expect(
    clippy::cast_possible_truncation,
    reason = "wire epoch milliseconds are JS safe integers; the rounded value fits i64"
)]
const fn wire_epoch_ms(value: f64) -> i64 {
    value.round() as i64
}

/// Converts a JS-safe non-negative f64 count into u64.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "wire byte totals are non-negative JS safe integers"
)]
const fn wire_u64(value: f64) -> u64 {
    value.max(0.0).round() as u64
}

/// Parses one job projection accepting both `snake_case` (`JobView`) and
/// camelCase (`web_projection`) wire spellings.
fn parse_job_row(value: &Value) -> Option<JobRow> {
    let id = value.get("id")?.as_str()?.to_owned();
    let output_total = value
        .pointer("/output/total")
        .and_then(Value::as_f64)
        .map_or(0, wire_u64);
    let started_at = value
        .get("startedAt")
        .or_else(|| value.get("started_at"))
        .and_then(Value::as_f64)
        .map(wire_epoch_ms);
    let finished_at = value
        .get("finishedAt")
        .or_else(|| value.get("finished_at"))
        .and_then(Value::as_f64)
        .map(wire_epoch_ms);
    Some(JobRow {
        id,
        kind: value
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("job")
            .to_owned(),
        label: value
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        status: value
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned(),
        progress: value
            .get("progress")
            .and_then(Value::as_str)
            .map(str::to_owned),
        detail: value
            .get("detail")
            .and_then(Value::as_str)
            .map(str::to_owned),
        started_at,
        finished_at,
        output_total,
    })
}

/// Fetches the caller-visible job baseline through `jobs LIST`.
fn fetch_jobs_list(link: &HostLink, session: &str) -> Result<Vec<JobRow>, String> {
    use fr_wire::services::jobs;
    let payload = json!({ "caller": session });
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    let reply = link.require(jobs::SERVICE_NAME, jobs::METHOD_LIST, &bytes)?;
    let value: Value =
        serde_json::from_slice(&reply).map_err(|error| format!("jobs reply decode: {error}"))?;
    Ok(value
        .get("jobs")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().filter_map(parse_job_row).collect())
        .unwrap_or_default())
}

/// Subscribes the jobs lifecycle feed for one session.
fn lifecycle_subscribe(link: &HostLink, session: &str) -> Result<(u64, u64), String> {
    use fr_wire::services::jobs;
    let bytes =
        serde_json::to_vec(&json!({ "sessionId": session })).map_err(|error| error.to_string())?;
    let reply = link.require(jobs::SERVICE_NAME, jobs::METHOD_LIFECYCLE_SUBSCRIBE, &bytes)?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("jobs lifecycle subscribe decode: {error}"))?;
    let token = value
        .get("token")
        .and_then(Value::as_u64)
        .ok_or_else(|| "jobs lifecycle subscribe reply lacks token".to_owned())?;
    let cursor = value.get("cursor").and_then(Value::as_u64).unwrap_or(0);
    Ok((token, cursor))
}

/// Polls one jobs lifecycle feed generation for changed rows.
fn lifecycle_rows(
    link: &HostLink,
    session: &str,
    token: u64,
    cursor: u64,
) -> Result<(bool, u64, Vec<JobRow>), String> {
    use fr_wire::services::jobs;
    let bytes = serde_json::to_vec(&json!({
        "token": token,
        "cursor": cursor,
        "sessionId": session,
    }))
    .map_err(|error| error.to_string())?;
    let reply = link.require(jobs::SERVICE_NAME, jobs::METHOD_ROWS, &bytes)?;
    let value: Value =
        serde_json::from_slice(&reply).map_err(|error| format!("jobs rows decode: {error}"))?;
    let changed = value
        .get("changed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let next = value
        .get("cursor")
        .and_then(Value::as_u64)
        .unwrap_or(cursor);
    let rows = value
        .get("rows")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().filter_map(parse_job_row).collect())
        .unwrap_or_default();
    Ok((changed, next, rows))
}

/// Opens one live follow generation and returns `(token, opened job)`.
fn open_job_follow(link: &HostLink, session: &str, id: &str) -> Result<(u64, JobRow), String> {
    use fr_wire::services::jobs;
    let bytes = serde_json::to_vec(&json!({ "sessionId": session, "jobId": id }))
        .map_err(|error| error.to_string())?;
    let reply = link.require(jobs::SERVICE_NAME, jobs::METHOD_FOLLOW_OPEN, &bytes)?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("job follow open decode: {error}"))?;
    if let Some(error) = value.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("job follow refused");
        return Err(message.to_owned());
    }
    let token = value
        .get("token")
        .and_then(Value::as_u64)
        .ok_or_else(|| "job follow open reply lacks token".to_owned())?;
    let opened = value.get("opened").cloned().unwrap_or(Value::Null);
    let job = parse_job_row(&opened).unwrap_or_else(|| JobRow {
        id: id.to_owned(),
        kind: "job".to_owned(),
        label: String::new(),
        status: "running".to_owned(),
        progress: None,
        detail: None,
        started_at: None,
        finished_at: None,
        output_total: 0,
    });
    Ok((token, job))
}

/// Polls one follow generation once and coalesces output chunks/status.
fn poll_job_follow(link: &HostLink, token: u64) -> Result<FollowBatch, String> {
    use fr_wire::services::jobs;
    let bytes =
        serde_json::to_vec(&json!({ "token": token })).map_err(|error| error.to_string())?;
    let reply = link.require(jobs::SERVICE_NAME, jobs::METHOD_FOLLOW_POLL, &bytes)?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("job follow poll decode: {error}"))?;
    let mut text = String::new();
    let mut lossy = false;
    let mut job = None;
    if let Some(frames) = value.get("frames").and_then(Value::as_array) {
        for frame in frames {
            match frame.get("type").and_then(Value::as_str) {
                Some("output") => {
                    if frame.get("lossy").and_then(Value::as_bool) == Some(true) {
                        lossy = true;
                    }
                    for chunk in frame
                        .get("chunks")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        if let Some(part) = chunk.get("text").and_then(Value::as_str) {
                            text.push_str(part);
                        }
                    }
                }
                Some("status") => {
                    if let Some(view) = frame.get("job").filter(|value| value.is_object()) {
                        job = parse_job_row(view);
                    }
                }
                _ => {}
            }
        }
    }
    Ok(FollowBatch {
        text,
        lossy,
        closed: value
            .get("closed")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        cursor: value.get("cursor").and_then(Value::as_u64).unwrap_or(0),
        job,
    })
}

/// Executes one human kill for a job.
fn kill_job_with_session(link: &HostLink, session: &str, id: &str) -> Result<(), String> {
    use fr_wire::services::jobs;
    let bytes = serde_json::to_vec(&json!({
        "id": id,
        "caller": session,
        "reason": "cancelled by the user",
    }))
    .map_err(|error| error.to_string())?;
    link.require(jobs::SERVICE_NAME, jobs::METHOD_KILL, &bytes)
        .map(|_reply| ())
}

/// Fetches the active reminder count and nearest scheduled instant.
fn fetch_schedule_snapshot(link: &HostLink, session: &str) -> Result<(usize, Option<i64>), String> {
    use fr_wire::services::schedule;
    let bytes =
        serde_json::to_vec(&json!({ "sessionId": session })).map_err(|error| error.to_string())?;
    let reply = link.require(schedule::SERVICE_NAME, schedule::METHOD_LIST, &bytes)?;
    let value: Value =
        serde_json::from_slice(&reply).map_err(|error| format!("schedule list decode: {error}"))?;
    if let Some(error) = value.get("message").and_then(Value::as_str) {
        return Err(error.to_owned());
    }
    let records = value
        .get("records")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let next = records
        .iter()
        .filter_map(|record| record.get("scheduledAt").and_then(Value::as_str))
        .filter_map(parse_utc_instant_ms)
        .min();
    Ok((records.len(), next))
}

/// Fetches the retained terminal count for one session.
fn fetch_terminal_count(link: &HostLink, session: &str) -> Result<usize, String> {
    use fr_wire::services::terminals_browser;
    let bytes =
        serde_json::to_vec(&json!({ "sessionId": session })).map_err(|error| error.to_string())?;
    let reply = link.require(
        terminals_browser::SERVICE_NAME,
        terminals_browser::METHOD_LIST,
        &bytes,
    )?;
    let value: Value =
        serde_json::from_slice(&reply).map_err(|error| format!("terminal list decode: {error}"))?;
    if let Some(error) = value.get("error") {
        return Err(error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("terminal list failed")
            .to_owned());
    }
    Ok(crate::terminal_view::parse_rows(&value).len())
}

/// Fetches the latest workspace-changes total for one durable marker.
fn fetch_changes_total(link: &HostLink, session: &str, seq: u64) -> Result<Option<usize>, String> {
    use fr_wire::services::workspace_changes;
    let bytes = serde_json::to_vec(&json!({ "sessionId": session, "seq": seq }))
        .map_err(|error| error.to_string())?;
    let reply = link.require(
        workspace_changes::SERVICE_NAME,
        workspace_changes::METHOD_SUMMARY,
        &bytes,
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("workspace changes decode: {error}"))?;
    let total = value
        .pointer("/summary/total")
        .and_then(Value::as_u64)
        .and_then(|total| usize::try_from(total).ok())
        .filter(|total| *total > 0);
    Ok(total)
}

/// Parses a canonical UTC instant (`YYYY-MM-DDTHH:MM:SS.mmmZ`) into epoch ms.
fn parse_utc_instant_ms(text: &str) -> Option<i64> {
    if !text.is_ascii() || text.len() != 24 || !text.ends_with('Z') {
        return None;
    }
    let year: i64 = text.get(0..4)?.parse().ok()?;
    let month: i64 = text.get(5..7)?.parse().ok()?;
    let day: i64 = text.get(8..10)?.parse().ok()?;
    let hour: i64 = text.get(11..13)?.parse().ok()?;
    let minute: i64 = text.get(14..16)?.parse().ok()?;
    let second: i64 = text.get(17..19)?.parse().ok()?;
    let millis: i64 = text.get(20..23)?.parse().ok()?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let adjusted_year = year - i64::from(month <= 2);
    let era = if adjusted_year >= 0 {
        adjusted_year
    } else {
        adjusted_year - 399
    } / 400;
    let year_of_era = adjusted_year - era * 400;
    let adjusted_month = month + if month > 2 { -3 } else { 9 };
    let day_of_year = (153 * adjusted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    Some(days * 86_400_000 + hour * 3_600_000 + minute * 60_000 + second * 1_000 + millis)
}

/// Clears the single-in-flight completion flag on drop (including a worker
/// panic), so a failed computation cannot wedge every later query.
struct CompletionGuard<F: Fn()>(F);

impl<F: Fn()> Drop for CompletionGuard<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

/// The select loop's owned state: the model plus the two parked answerer
/// reply lanes and the idle-exit arm timestamp.
///
/// Every `apply_*` method is one exact source handler the loop calls; the
/// tests drive the same methods without a terminal, so the loop plumbing
/// and the tested behavior cannot drift apart.
struct UiCore {
    model: Model,
    pending_approval: Option<std::sync::mpsc::Sender<Value>>,
    pending_question: Option<std::sync::mpsc::Sender<Value>>,
    last_exit_arm: Option<i64>,
    schedule_refresh_pending: bool,
    changes_refresh_pending: bool,
}

impl UiCore {
    fn new(
        session_id: &str,
        cwd: &str,
        model_name: Option<String>,
        provider: Option<String>,
    ) -> Self {
        let mut model = Model::new(session_id, cwd);
        model.model = model_name;
        model.provider = provider;
        Self {
            model,
            pending_approval: None,
            pending_question: None,
            last_exit_arm: None,
            schedule_refresh_pending: false,
            changes_refresh_pending: false,
        }
    }

    /// Rebuilds the log-derived view from the durable log after the bus
    /// dropped events. Keeps the local UI state; a failed read leaves the
    /// stale view and surfaces a notice instead of aborting the session.
    fn resync_from_log(&mut self, link: &HostLink) {
        match crate::backfill::read_session_log(link, &self.model.session_id)
            .and_then(|events| self.model.resync(&events))
        {
            Ok(()) => {
                self.model.git_branch = read_git_branch(&self.model.cwd);
                self.changes_refresh_pending = true;
            }
            Err(message) => self.model.notice(
                format!("display fell behind and could not resync: {message}"),
                Level::Warn,
            ),
        }
    }

    /// Folds one kernel/session bus event.
    fn apply_bus(&mut self, event: BusEvent) {
        match event {
            BusEvent::Status { session_id, status } => {
                if session_id == self.model.session_id {
                    self.model.apply_status(&status);
                }
            }
            BusEvent::Error {
                session_id,
                message,
            } => {
                if session_id == self.model.session_id {
                    self.model.apply_error(message);
                }
            }
            BusEvent::Frames { session_id, frames } => {
                // A foreign session's frames never fold into this view:
                // one process hosts in-process subagent children whose
                // reasoning/text deltas would otherwise stream into the
                // parent's live buffer (the dsh per-subject filter).
                if session_id == self.model.session_id {
                    self.model.apply_frames(frames.as_slice());
                }
            }
            BusEvent::SessionEvent { session_id, event } => {
                if session_id == self.model.session_id {
                    let unknown_type = match &event.data {
                        SessionEventData::Unknown(unknown) => Some(unknown.type_name.as_str()),
                        _ => None,
                    };
                    let cwd_changed = unknown_type == Some("working-directory/change");
                    let changes_changed = unknown_type == Some("workspace/changes");
                    self.model.apply_event(&event);
                    if cwd_changed {
                        self.model.git_branch = read_git_branch(&self.model.cwd);
                    }
                    if changes_changed {
                        self.changes_refresh_pending = true;
                    }
                } else {
                    self.model.apply_child_event(&session_id, &event);
                }
            }
            // The registry broadcast and the submitter-side ack only; the
            // result text renders once, from the durable `command/done`
            // session event (decision 28).
            BusEvent::CommandsChanged | BusEvent::CommandExecuted { .. } => {}
            BusEvent::SubagentStart(payload) => self.model.apply_subagent_start(&payload),
            BusEvent::SubagentEnd(payload) => self.model.apply_subagent_end(&payload),
            BusEvent::ScheduleChanged => {
                self.schedule_refresh_pending = true;
            }
            BusEvent::GoalActivation {
                session_id,
                payload,
            } => {
                if session_id == self.model.session_id {
                    self.model.apply_goal_activation_bus(&payload);
                }
            }
            BusEvent::Workflow { type_name, payload } => {
                if let Some(id) = workflow_event_run_id(type_name, &payload)
                    && self.model.owns_workflow_run(id)
                {
                    self.model
                        .apply_workflow_event(type_name, &payload, current_epoch_ms());
                }
            }
        }
    }

    /// Parks one ask immediately (the tests' direct entry point).
    #[cfg(test)]
    fn apply_ask(&mut self, ask: Ask) {
        let _ = self.try_apply_ask(ask);
    }

    /// Tries to apply one ask; an approval whose subject and tool card
    /// are both missing returns the ask for a later retry.
    fn try_apply_ask(&mut self, ask: Ask) -> Option<Ask> {
        let Ask { kind, reply } = ask;
        match kind {
            AskKind::Approval {
                agent,
                tool,
                kind,
                call_id,
                subject,
                reason,
            } => {
                let _ = reason;
                let resolved = if let Some(subject) = subject {
                    // The ask DTO carries the evaluated command text: the
                    // serve arm parks the driver, so the event lane cannot
                    // deliver the tool card first.
                    Some(subject)
                } else if call_id.is_some() {
                    match resolve_command_card(&self.model, call_id.as_deref()) {
                        Some(command) => Some(command),
                        None => {
                            return Some(Ask {
                                kind: AskKind::Approval {
                                    agent,
                                    tool,
                                    kind,
                                    call_id,
                                    subject: None,
                                    reason,
                                },
                                reply,
                            });
                        }
                    }
                } else {
                    Some(tool.clone())
                };
                let command = resolved.unwrap_or_else(|| tool.clone());
                if allowlist_hit(&self.model, &command) {
                    let _ = reply.send(json!({ "answer": "allowed-once" }));
                    return None;
                }
                self.model.approval_scroll = 0;
                self.model.approval_hover = None;
                self.model.approval_opened_ms = current_epoch_ms();
                self.model.approval = Some(ApprovalDialog {
                    tool,
                    kind,
                    command,
                    selected: 0,
                    queued: 1,
                    agent,
                });
                self.pending_approval = Some(reply);
            }
            AskKind::Question {
                agent,
                call_id,
                questions,
            } => {
                let selected: Vec<Vec<bool>> = questions
                    .iter()
                    .map(|question| vec![false; question.options.len()])
                    .collect();
                self.model.question_scroll = 0;
                self.model.question_hover = None;
                self.model.question = Some(QuestionDialog {
                    selected,
                    other: vec![String::new(); questions.len()],
                    other_edit: vec![crate::model::QuestionOtherEdit::default(); questions.len()],
                    questions,
                    page: 0,
                    cursor: 0,
                    editing_other: false,
                    review_selected: 0,
                    agent: agent.unwrap_or_default(),
                    call_id,
                });
                self.pending_question = Some(reply);
            }
        }
        None
    }

    /// Routes one key and settles the modal reply lanes.
    fn apply_key(&mut self, key: crossterm::event::KeyEvent, now_ms: i64) -> KeyAction {
        let action = handle_key(&mut self.model, key, now_ms);
        match &action {
            KeyAction::ArmExit => {
                self.model.exit_armed = true;
                self.last_exit_arm = Some(now_ms);
            }
            KeyAction::AnswerApproval(choice) => {
                if let Some(reply) = self.pending_approval.take() {
                    let answer = match choice {
                        ApprovalChoice::Rejected => "rejected",
                        ApprovalChoice::Cancelled => "cancelled",
                        ApprovalChoice::AllowedOnce | ApprovalChoice::AllowedSession => {
                            "allowed-once"
                        }
                    };
                    if reply.send(json!({ "answer": answer })).is_err() {
                        // The waiter already left (the budget fired or the
                        // teardown won): say so instead of swallowing the
                        // user's keystroke into a closed lane.
                        self.model.notice(
                            "the decision landed after the ask was voided; \
                             the tool proceeds under the fallback policy",
                            Level::Error,
                        );
                    }
                }
            }
            KeyAction::AnswerQuestion(batch) => {
                if let Some(reply) = self.pending_question.take()
                    && reply.send(batch.clone()).is_err()
                {
                    self.model.notice(
                        "the answers landed after the ask was voided; \
                         the tool proceeds under the fallback policy",
                        Level::Error,
                    );
                }
            }
            KeyAction::CancelQuestion => {
                if let Some(reply) = self.pending_question.take()
                    && reply.send(json!({ "cancelled": true })).is_err()
                {
                    self.model.notice(
                        "the cancellation landed after the ask was voided; \
                         the tool proceeds under the fallback policy",
                        Level::Error,
                    );
                }
            }
            _ => {}
        }
        action
    }

    /// Releases every parked interaction lane with the fail-closed
    /// delegate. The answerer serve arm holds the plugin instance lock while
    /// it parks, so an external `CANCEL` cannot enter the same instance;
    /// the UI thread owns the reply senders and is the only no-cycle
    /// cancellation carrier.
    fn cancel_pending_interactions(&mut self, deferred: &mut Vec<Ask>) {
        if let Some(reply) = self.pending_approval.take() {
            let _ = reply.send(json!({ "answer": "delegate" }));
        }
        if let Some(reply) = self.pending_question.take() {
            let _ = reply.send(json!({ "delegate": true }));
        }
        self.model.approval = None;
        self.model.approval_hover = None;
        self.model.question = None;
        self.model.question_hover = None;
        deferred.clear();
    }

    /// Abandons every interaction lane bound to the session being left:
    /// queued (not-yet-applied) asks are dropped so their parked serve
    /// arms observe the closed lane and delegate, and an already-applied
    /// approval/question replies the fail-closed delegate immediately.
    fn abandon_session_interactions(&mut self, deferred: &mut Vec<Ask>) {
        self.cancel_pending_interactions(deferred);
        self.model.secret_prompt = None;
        self.model.terminal = None;
        self.model.info_panel = None;
    }

    /// Renders one command reply.
    ///
    /// A matched command consumes the line. An unmatched one returns the
    /// line to the caller so it can be submitted as an ordinary prompt:
    /// dsh's enter decision table treats an unknown `/name` as plain text
    /// (`machine.ts:174-176`, `outcome === undefined` falls through to
    /// `detachedEffects`), which is what lets the agent-loop pre-step
    /// `/name` gesture reach a skill the commands service does not own.
    fn apply_command_reply(&mut self, reply: CommandReply) -> Option<String> {
        match reply.reply {
            Ok(value) if value.get("matched").and_then(Value::as_bool) == Some(true) => {
                self.model.clear_input();
                self.model.push_history(reply.line);
                None
            }
            Ok(_) => Some(reply.line),
            Err(message) => {
                // The editor was cleared when Enter was pressed; an execute
                // failure restores the line so the operator can correct and
                // retry instead of retyping it.
                self.model.input = reply.line;
                self.model.caret = self.model.input.len();
                self.model.invalidate_completion();
                self.model.notice(message, crate::model::Level::Error);
                None
            }
        }
    }

    /// Folds one off-thread completion result. A result whose query no longer
    /// matches the live query (the operator kept typing, closed the menu, or
    /// submitted) is dropped, so a slow universe never splices stale rows. An
    /// empty file answer parks the menu on its stale rows (the operator is
    /// mid-word on a directory that does not exist yet); every other answer
    /// installs or closes the menu.
    fn apply_completion_reply(&mut self, reply: CompletionReply, now_ms: i64) {
        if self.model.completion_query.as_ref() != Some(&reply.query) {
            return;
        }
        if let Some(diagnostic) = reply.diagnostic {
            // One line per query the operator asked for, so a broken skill
            // catalog is visible instead of looking like an empty catalog.
            self.model.notice(diagnostic, crate::model::Level::Warn);
        }
        if reply.items.is_empty() && reply.query.kind == CompletionKind::File {
            self.model.defer_completion(reply.query, now_ms);
        } else {
            self.model.completion_filter.clone_from(&reply.query.query);
            self.model.set_completion(reply.items);
        }
    }

    /// Advances the ticker: running clocks, the exit window, and the
    /// completion debounce.
    fn tick(&mut self, now_ms: i64) -> bool {
        let expired = if self.model.approval.is_some()
            && self.model.approval_opened_ms > 0
            && self.model.interaction_timeout_ms > 0
            && now_ms.saturating_sub(self.model.approval_opened_ms)
                >= i64::try_from(self.model.interaction_timeout_ms).unwrap_or(i64::MAX)
        {
            // The host's answerer wait budget has fired (fail-closed
            // delegate); do not leave the card swallowing keys at 0s.
            self.pending_approval = None;
            self.model.approval = None;
            self.model.approval_opened_ms = 0;
            self.model.approval_scroll = 0;
            self.model.approval_hover = None;
            self.model.notice(
                "Approval request timed out; the tool proceeds under the fallback policy.",
                Level::Warn,
            );
            true
        } else {
            false
        };
        let blocks_changed = self.model.tick(now_ms);
        if self.model.exit_armed
            && self
                .last_exit_arm
                .is_some_and(|armed| now_ms - armed > EXIT_WINDOW_MS)
        {
            self.model.exit_armed = false;
            self.last_exit_arm = None;
        }
        blocks_changed || expired
    }

    /// Settles every parked ask before leaving so no tool call hangs.
    fn settle(&mut self) {
        if let Some(reply) = self.pending_approval.take() {
            let _ = reply.send(json!({ "answer": "delegate" }));
        }
        if let Some(reply) = self.pending_question.take() {
            let _ = reply.send(json!({ "delegate": true }));
        }
    }
}

/// Dynamic values shown after command completion descriptions (the pi
/// `<current value> — ...` hint).
#[derive(Debug, Clone, Default)]
struct CompletionHints {
    route: Option<String>,
    show_reasoning: Option<bool>,
    agent_preset: Option<String>,
    permission: Option<String>,
    disabled_modules: Option<Arc<std::collections::BTreeSet<String>>>,
}

/// Captures the current route/display values for command completions.
fn completion_hints(model: &Model) -> CompletionHints {
    let route = model
        .provider
        .as_ref()
        .zip(model.model.as_ref())
        .map(|(provider, model_id)| {
            model.reasoning_effort.as_ref().map_or_else(
                || format!("{provider}/{model_id}"),
                |effort| format!("{provider}/{model_id} ({effort})"),
            )
        });
    CompletionHints {
        route,
        show_reasoning: Some(model.show_reasoning),
        agent_preset: model.agent_preset.clone(),
        permission: Some(model.preset.clone()),
        disabled_modules: None,
    }
}

/// Computes the candidate universe for one due completion query.
fn completion_items(
    link: &HostLink,
    session: &str,
    cwd: &str,
    query: &CompletionQuery,
    hints: &CompletionHints,
) -> (Vec<CompletionItem>, Option<String>) {
    match query.kind {
        CompletionKind::Command => {
            command_completion_items_with_hints(link, session, &query.query, hints)
        }
        CompletionKind::File => (file_completion_items(Path::new(cwd), &query.query), None),
        CompletionKind::Path => (path_completion_items(Path::new(cwd), &query.query), None),
    }
}

/// One locally served command row ranked for a `/` query: the dsh
/// `commandCtx.commands` registry face with the name and description
/// verbatim.
fn local_command_row(name: &str, description: &str, query: &str) -> Option<(i64, String, String)> {
    let score = fuzzy_score(name, query)?;
    Some((score, format!("/{name}"), description.to_owned()))
}

/// The `show-reasoning` gate resolved from the activation config (the
/// fr-tui rail key, PRD 19.2 item 52): absent or non-boolean values keep
/// the `true` default (the dsh `resolveTuiConfig ?? true` twin).
fn resolve_show_reasoning(config: Option<&Value>) -> bool {
    config
        .and_then(|value| value.get("show-reasoning"))
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

/// The `theme` gate resolved from the activation config (`dark`/`light`/
/// `auto`, default auto).
fn resolve_theme(config: Option<&Value>) -> Theme {
    config
        .and_then(|value| value.get("theme"))
        .and_then(Value::as_str)
        .map_or_else(Theme::default, |value| Theme::parse(Some(value)))
}

/// Whether the TUI uses the alternate screen (default true).
fn resolve_alternate_screen(config: Option<&Value>) -> bool {
    if let Some(mode) = config
        .and_then(|value| value.get("tui-mode"))
        .and_then(Value::as_str)
    {
        match mode {
            "regular" => return false,
            "fullscreen" => return true,
            _ => {}
        }
    }
    config
        .and_then(|value| value.get("alternate-screen"))
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

/// Resolves the post-exit output mode: explicit `fullscreen-exit-output`
/// wins, the legacy `exit-transcript` flag overrides it, and an absent
/// configuration prints nothing (exiting returns to a clean shell).
fn resolve_exit_output(config: Option<&Value>) -> ExitOutput {
    if let Some(value) = config
        .and_then(|entry| entry.get("fullscreen-exit-output"))
        .and_then(Value::as_str)
    {
        match value {
            "resume-hint" => return ExitOutput::ResumeHint,
            "transcript" => return ExitOutput::Transcript,
            _ => {}
        }
    }
    if let Some(flag) = config
        .and_then(|entry| entry.get("exit-transcript"))
        .and_then(Value::as_bool)
    {
        return if flag {
            ExitOutput::Transcript
        } else {
            ExitOutput::None
        };
    }
    ExitOutput::None
}

/// Whether the final transcript prints after the terminal is restored.
#[cfg(test)]
fn resolve_exit_transcript(config: Option<&Value>) -> bool {
    config
        .and_then(|value| value.get("exit-transcript"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// The composer horizontal padding (`editor-padding-x`, 0..=3, default 0).
fn resolve_editor_padding_x(config: Option<&Value>) -> u16 {
    config
        .and_then(|value| value.get("editor-padding-x"))
        .and_then(Value::as_u64)
        .map_or(0, |value| u16::try_from(value.min(3)).unwrap_or(0))
}

/// The timeline horizontal padding (`output-pad`, 0 or 1, default 1).
fn resolve_output_pad(config: Option<&Value>) -> u16 {
    config
        .and_then(|value| value.get("output-pad"))
        .and_then(Value::as_u64)
        .map_or(1, |value| u16::try_from(value.min(1)).unwrap_or(1))
}

/// Whether the TUI places the terminal hardware cursor (default false: the
/// composer/overlays draw a reverse-video block cursor, the pi default).
fn resolve_show_hardware_cursor(config: Option<&Value>) -> bool {
    config
        .and_then(|value| value.get("show-hardware-cursor"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// The completion menu's visible-row ceiling (`autocomplete-max-visible`,
/// 3..=20, default 5).
fn resolve_autocomplete_max_visible(config: Option<&Value>) -> u16 {
    config
        .and_then(|value| value.get("autocomplete-max-visible"))
        .and_then(Value::as_u64)
        .map_or(5, |value| u16::try_from(value.clamp(3, 20)).unwrap_or(5))
}

/// The /terminal attach scrollback ceiling (`terminal-scrollback`,
/// 500..=50000, default 4000).
fn resolve_terminal_scrollback(config: Option<&Value>) -> usize {
    config
        .and_then(|value| value.get("terminal-scrollback"))
        .and_then(Value::as_u64)
        .map_or(4000, |value| {
            usize::try_from(value.clamp(500, 50_000)).unwrap_or(4000)
        })
}

/// The commands service descriptors ranked for one `/` query, plus the
/// diagnostic of a skills-catalog refusal (the commands service itself stays
/// silent exactly as before — a composition without it is a supported shape,
/// while a `skills` selector that exists on the export table but refuses is a
/// wiring signal worth one line).
#[cfg(test)]
fn command_completion_items(
    link: &HostLink,
    session: &str,
    query: &str,
) -> (Vec<CompletionItem>, Option<String>) {
    command_completion_items_with_hints(link, session, query, &CompletionHints::default())
}

/// Appends the live current value to known command descriptions.
fn decorate_command_descriptions(items: &mut [CompletionItem], hints: &CompletionHints) {
    for item in items {
        let suffix = match item.label.as_str() {
            "/model" => hints.route.clone(),
            "/details" => hints
                .show_reasoning
                .map(|on| format!("reasoning {}", if on { "on" } else { "off" })),
            "/preset" => hints.agent_preset.clone(),
            "/permission" => hints.permission.clone(),
            _ => None,
        };
        if let Some(suffix) = suffix {
            if item.description.is_empty() {
                item.description = format!("— {suffix}");
            } else {
                item.description = format!("{} — {suffix}", item.description);
            }
        }
    }
}

fn command_completion_items_with_hints(
    link: &HostLink,
    session: &str,
    query: &str,
    hints: &CompletionHints,
) -> (Vec<CompletionItem>, Option<String>) {
    let Ok(bytes) = serde_json::to_vec(&json!({ "agent": session })) else {
        return (Vec::new(), None);
    };
    let Ok(reply) = link.require(
        fr_wire::services::commands::SERVICE_NAME,
        fr_wire::services::commands::METHOD_LIST,
        &bytes,
    ) else {
        return (Vec::new(), None);
    };
    let Ok(value) = serde_json::from_slice::<Value>(&reply) else {
        return (Vec::new(), None);
    };
    let availability = command_availability(link, hints);
    let mut scored: Vec<(i64, String, String)> = value
        .get("commands")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    let name = row.get("name")?.as_str()?;
                    if !availability.allows_command(name) {
                        return None;
                    }
                    let score = fuzzy_score(name, query)?;
                    let description = row
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    Some((score, format!("/{name}"), description))
                })
                .collect()
        })
        .unwrap_or_default();
    for (name, description) in LOCAL_COMMANDS {
        if !availability.allows_command(name) {
            continue;
        }
        if let Some(row) = local_command_row(name, description, query) {
            scored.push(row);
        }
    }
    // Skills are named with the same leading slash, so one directory answers
    // both. The pre-step gesture pass recognizes a leading `/name` and injects
    // the skill body, which means a skill row here is a real, loadable pick —
    // not a suggestion the submit face then ignores.
    let (skill_rows, diagnostic) = if availability.allows_skills() {
        skill_completion_rows(link, session, query)
    } else {
        (Vec::new(), None)
    };
    scored.extend(skill_rows);
    scored.sort_by(|left, right| left.0.cmp(&right.0).then(left.1.cmp(&right.1)));
    let mut items: Vec<CompletionItem> = scored
        .into_iter()
        .map(|(_, label, description)| CompletionItem { label, description })
        .collect();
    decorate_command_descriptions(&mut items, hints);
    (items, diagnostic)
}

/// Resolves the active preset rows and loaded-patch-disabled modules for one
/// completion pass. A missing face degrades to permissive checks.
fn command_availability(link: &HostLink, hints: &CompletionHints) -> CommandAvailability {
    let preset_rows = hints
        .agent_preset
        .as_deref()
        .and_then(|preset| fetch_preset_rows(link, preset));
    let disabled_modules = hints
        .disabled_modules
        .as_deref()
        .cloned()
        .unwrap_or_else(|| fetch_disabled_modules(link));
    CommandAvailability::new(preset_rows, disabled_modules)
}

/// Reads one preset's flattened plugin rows from the compositions face.
fn fetch_preset_rows(link: &HostLink, preset: &str) -> Option<Vec<PresetRow>> {
    let reply = link
        .require(
            fr_wire::services::agent_presets::SERVICE_NAME,
            fr_wire::services::agent_presets::METHOD_COMPOSITIONS,
            b"{}",
        )
        .ok()?;
    let value: Value = serde_json::from_slice(&reply).ok()?;
    let group = value
        .get("agentPresets")?
        .as_array()?
        .iter()
        .find(|group| group.get("id").and_then(Value::as_str) == Some(preset))?;
    let rows = group.get("rows")?.as_array()?;
    Some(rows.iter().filter_map(preset_row_from_json).collect())
}

/// Decodes one compositions row.
fn preset_row_from_json(row: &Value) -> Option<PresetRow> {
    let module_name = row.get("moduleName")?.as_str()?.to_owned();
    let entry_id = row
        .get("entryId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let enabled = row.get("enabled").and_then(Value::as_bool)?;
    Some(PresetRow {
        entry_id,
        module_name,
        enabled,
    })
}

/// Collects modules the loaded patch explicitly disabled (an absent module
/// keeps the shipped bundle's enabled state).
fn fetch_disabled_modules(link: &HostLink) -> std::collections::BTreeSet<String> {
    let Ok(reply) = link.require(
        fr_wire::services::plugin_inventory::SERVICE_NAME,
        fr_wire::services::plugin_inventory::METHOD_LIST,
        b"{}",
    ) else {
        return std::collections::BTreeSet::new();
    };
    let Ok(value) = serde_json::from_slice::<Value>(&reply) else {
        return std::collections::BTreeSet::new();
    };
    let Some(entries) = value.get("entries").and_then(Value::as_array) else {
        return std::collections::BTreeSet::new();
    };
    let mut seen = std::collections::BTreeSet::new();
    let mut enabled = std::collections::BTreeSet::new();
    for entry in entries {
        let Some(module) = entry.get("moduleName").and_then(Value::as_str) else {
            continue;
        };
        seen.insert(module.to_owned());
        if entry.get("enabled").and_then(Value::as_bool) == Some(true) {
            enabled.insert(module.to_owned());
        }
    }
    seen.into_iter()
        .filter(|module| !enabled.contains(module))
        .collect()
}

/// The local commands the TUI serves without the commands service, with the
/// one-line descriptions the menu shows.
///
/// `/details` toggles view state; `/clear` starts a fresh session; `/exit`
/// ends the process; `/preset` lists or sets the Agent preset. They are
/// listed here because the commands service knows none of them (the
/// local-interception policy, PRD 19.2 item 52).
const LOCAL_COMMANDS: &[(&str, &str)] = &[
    ("attach", "Browse and attach a file to the next prompt"),
    ("archive", "Archive this session"),
    ("changes", "Show this session's latest workspace changes"),
    ("clear", "Start a new conversation"),
    ("config", "Inspect a settings namespace"),
    (
        "details",
        "Select tool-card visibility and reasoning display",
    ),
    ("exit", "Exit Fly Rafter"),
    ("export", "Write this session's log to a file"),
    ("files", "Browse the workspace or preview a text file"),
    ("fork", "Fork this session at a durable point"),
    ("hotkeys", "Show the current keybindings"),
    ("jobs", "Inspect, preview, or kill background jobs"),
    ("key", "Inspect or store a provider credential"),
    ("mcp", "List active MCP servers"),
    ("model", "Pick or switch the model route"),
    ("new", "Start a new conversation"),
    ("pin", "Pin this session"),
    ("plugins", "List the current profile's plugin rows"),
    ("preset", "Pick the Agent preset for this session"),
    ("queue", "Inspect, drop, edit, or steer queued prompts"),
    ("rename", "Rename this session"),
    ("resume", "Pick a stored session to resume"),
    ("schedule", "List, inspect, or delete reminders"),
    ("settings", "Open the interactive TUI settings"),
    ("status", "Show session diagnostics"),
    ("terminal", "List, open, or close this session's terminal"),
    ("theme", "Select the terminal theme (auto/dark/light)"),
    ("workflows", "List workflow runs and inspect their logs"),
    (
        "tui-mode",
        "Switch between fullscreen and regular TUI modes",
    ),
    ("unarchive", "Restore this session from the archive"),
    ("unpin", "Drop this session's pin"),
];

/// The user-invocable skills ranked for one `/` query, plus the diagnostic
/// of a catalog refusal.
///
/// The catalog comes from the `skills` service. A refusal still yields no
/// rows, but it is reported rather than swallowed: the same cross-plugin
/// wire break that kept skills out of the menu was invisible in the UI and
/// could only be found with a live probe, so the caller surfaces the reason
/// once instead of leaving the menu silently short.
fn skill_completion_rows(
    link: &HostLink,
    session: &str,
    query: &str,
) -> (Vec<(i64, String, String)>, Option<String>) {
    let bytes = match serde_json::to_vec(&json!({ "session": session })) {
        Ok(bytes) => bytes,
        Err(error) => {
            return (
                Vec::new(),
                Some(format!("skill catalog request encode failed: {error}")),
            );
        }
    };
    let reply = match link.require(
        fr_wire::services::skills::SERVICE_NAME,
        fr_wire::services::skills::METHOD_LIST,
        &bytes,
    ) {
        Ok(reply) => reply,
        Err(error) => {
            return (
                Vec::new(),
                Some(format!("skill catalog unavailable: {error}")),
            );
        }
    };
    let value = match serde_json::from_slice::<Value>(&reply) {
        Ok(value) => value,
        Err(error) => {
            return (
                Vec::new(),
                Some(format!("skill catalog reply decode failed: {error}")),
            );
        }
    };
    let rows = value
        .get("skills")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    let name = row.get("name")?.as_str()?;
                    let score = fuzzy_score(name, query)?;
                    let description = row
                        .get("description")
                        .and_then(Value::as_str)
                        .filter(|text| !text.is_empty())
                        .or_else(|| row.get("whenToUse").and_then(Value::as_str))
                        .unwrap_or("skill")
                        .to_owned();
                    Some((score, format!("/{name}"), description))
                })
                .collect()
        })
        .unwrap_or_default();
    (rows, None)
}

/// The maximum entries retained in one workspace candidate index (the dsh
/// `DEFAULT_FILE_SEARCH_MAX_ENTRIES`).
const MAX_INDEX_ENTRIES: usize = 50_000;

/// The ranked candidate menu for one `@` query (the dsh `WorkspaceFileSearch`
/// two routes): a query carrying `/` lists ONE live directory, a bare word
/// ranks the bounded workspace index. The split is the root fix for the
/// reported `@doc/` defect — a directory-level query must never depend on
/// what survived a whole-tree budget. The `_for_tests` twin exists for the
/// integration suite; the production caller is `completion_items`.
fn file_completion_items(root: &Path, query: &str) -> Vec<CompletionItem> {
    let items = if query.contains('/') {
        let (directory, fragment) = match query.rsplit_once('/') {
            Some((directory, fragment)) => (directory, fragment),
            None => ("", query),
        };
        list_directory_candidates(root, directory, fragment)
    } else {
        let paths = project_paths_respecting_ignore(root);
        rank_files(
            &paths
                .iter()
                .filter(|path| visible_for_global_query(path, query))
                .cloned()
                .collect::<Vec<_>>(),
            query,
        )
    };
    items
        .into_iter()
        .map(|path| CompletionItem {
            label: path.clone(),
            description: path,
        })
        .collect()
}

/// Project paths for bare `@` queries: `git ls-files` honors `.gitignore`
/// (cached + untracked non-ignored entries, directories synthesized from
/// their files), falling back to the in-process bounded traversal when git
/// is unavailable or the directory is not a repository.
fn project_paths_respecting_ignore(root: &Path) -> Vec<String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ])
        .output();
    if let Ok(output) = output
        && output.status.success()
    {
        let mut paths: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for raw in output.stdout.split(|&byte| byte == 0) {
            let Ok(path) = std::str::from_utf8(raw) else {
                continue;
            };
            if path.is_empty() {
                continue;
            }
            paths.insert(path.to_owned());
            let mut current = path;
            while let Some((parent, _)) = current.rsplit_once('/') {
                paths.insert(format!("{parent}/"));
                current = parent;
            }
            if paths.len() >= MAX_INDEX_ENTRIES {
                break;
            }
        }
        if !paths.is_empty() {
            return paths.into_iter().collect();
        }
    }
    collect_project_paths(root)
}

/// Ordinary path-token completion (`./`, `../`, `~/`, relative or absolute):
/// lists the directory before the last slash and keeps the typed prefix on
/// every candidate so applying a row replaces the whole token correctly.
fn path_completion_items(root: &Path, query: &str) -> Vec<CompletionItem> {
    let Some((directory, fragment)) = query.rsplit_once('/') else {
        return Vec::new();
    };
    let display_prefix = if directory.is_empty() {
        "/".to_owned()
    } else {
        format!("{directory}/")
    };
    let base = if directory == "~" {
        let Some(home) = std::env::var_os("HOME") else {
            return Vec::new();
        };
        PathBuf::from(home)
    } else if let Some(rest) = directory.strip_prefix("~/") {
        let Some(home) = std::env::var_os("HOME") else {
            return Vec::new();
        };
        PathBuf::from(home).join(rest)
    } else if directory.starts_with('/') {
        PathBuf::from(directory)
    } else if directory.is_empty() {
        PathBuf::from("/")
    } else {
        root.join(directory)
    };
    let Ok(entries) = std::fs::read_dir(&base) else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    let fragment_hidden = fragment.starts_with('.');
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') && !fragment_hidden {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if is_excluded_directory(&name) {
                continue;
            }
            rows.push(format!("{display_prefix}{name}/"));
        } else if kind.is_file() {
            rows.push(format!("{display_prefix}{name}"));
        }
    }
    let mut scored: Vec<(i64, usize, &String)> = rows
        .iter()
        .filter_map(|path| {
            let score = score_candidate(path, path.ends_with('/'), fragment)?;
            Some((score, path.chars().count(), path))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.truncate(MAX_FILE_CANDIDATES);
    scored
        .into_iter()
        .map(|(.., path)| CompletionItem {
            label: path.clone(),
            description: path.clone(),
        })
        .collect()
}

/// The integration-suite face of the `@` candidate ranking.
///
/// The unit tests drive the same function in-crate; the scenarios suite is
/// a separate crate and cannot see a private item, so this public twin
/// forwards.
#[must_use]
pub fn file_completion_items_for_tests(root: &Path, query: &str) -> Vec<CompletionItem> {
    file_completion_items(root, query)
}

/// Lists ONE live directory for a `@dir/fragment` query (the dsh
/// `listDirectory` route): direct children only, ranked by the shared score
/// table. A hidden child (dot segment) surfaces only when the fragment
/// itself starts with a dot; excluded directory names never surface. The
/// directory must resolve INSIDE the root — any `..` or absolute escape
/// answers nothing rather than listing the host filesystem.
fn list_directory_candidates(root: &Path, directory: &str, fragment: &str) -> Vec<String> {
    if directory.split('/').any(is_excluded_directory) {
        return Vec::new();
    }
    // The display prefix keeps the trailing slash the query carried, so the
    // applied rows read `doc/prd.md`, not `docprd.md`.
    let prefix = format!("{directory}/");
    let mut absolute = root.to_path_buf();
    for segment in directory.split('/').filter(|segment| !segment.is_empty()) {
        if segment == ".." {
            return Vec::new();
        }
        absolute.push(segment);
    }
    let Ok(entries) = std::fs::read_dir(&absolute) else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    let fragment_hidden = fragment.starts_with('.');
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') && !fragment_hidden {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if is_excluded_directory(&name) {
                continue;
            }
            rows.push(format!("{prefix}{name}/"));
        } else if kind.is_file() {
            rows.push(format!("{prefix}{name}"));
        }
    }
    let mut scored: Vec<(i64, usize, &String)> = rows
        .iter()
        .filter_map(|path| {
            let score = score_candidate(path, path.ends_with('/'), fragment)?;
            Some((score, path.chars().count(), path))
        })
        .collect();
    let fragment_is_empty = fragment.is_empty();
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)).then_with(|| {
            // The dsh rankCandidates length key neuters on an empty
            // query (a bare `@doc/` lists; length carries no signal).
            if fragment_is_empty {
                std::cmp::Ordering::Equal
            } else {
                a.2.cmp(b.2)
            }
        })
    });
    scored.truncate(MAX_FILE_CANDIDATES);
    scored.into_iter().map(|(.., path)| path.clone()).collect()
}

/// Walks one project tree breadth-first into the bare-query candidate index
/// (the dsh `scanWorkspace`): entries sorted per directory, directories and
/// files share the entry budget with no depth cap, excluded directory names
/// are never traversed or offered. An unreadable branch contributes nothing.
fn collect_project_paths(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut queue: VecDeque<(PathBuf, String)> = VecDeque::new();
    queue.push_back((root.to_path_buf(), String::new()));
    while let Some((dir, relative)) = queue.pop_front() {
        if out.len() >= MAX_INDEX_ENTRIES {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut rows: Vec<(std::fs::DirEntry, String)> = entries
            .flatten()
            .map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                (entry, name)
            })
            .collect();
        rows.sort_by(|a, b| a.1.cmp(&b.1));
        for (entry, name) in rows {
            if out.len() >= MAX_INDEX_ENTRIES {
                break;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = if relative.is_empty() {
                name.clone()
            } else {
                format!("{relative}/{name}")
            };
            if kind.is_dir() {
                if is_excluded_directory(&name) {
                    continue;
                }
                out.push(format!("{path}/"));
                queue.push_back((entry.path(), path));
            } else if kind.is_file() {
                out.push(path);
            }
        }
    }
    out
}

/// Reads the current git branch for the footer (best effort; a non-repo or
/// missing git binary simply omits the segment).
fn read_git_branch(cwd: &str) -> Option<String> {
    let output = std::process::Command::new("git")
        .args(["-C", cwd, "rev-parse", "--abbrev-ref", "HEAD"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let branch = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (!branch.is_empty() && branch != "HEAD").then_some(branch)
}

/// Creates the terminal and wipes any prior screen content.
///
/// `Terminal::new` starts from an empty diff buffer, so without a clear the
/// first frame only writes its non-blank cells and any earlier screen bytes
/// (a previous main-screen session, or a multiplexer that preserved the
/// alternate buffer) show through every blank cell. Clearing through the
/// `Terminal` erases the screen and resets the diff base, so the first frame
/// paints from a clean canvas.
fn open_terminal<B: ratatui::backend::Backend>(
    backend: B,
) -> std::io::Result<ratatui::Terminal<B>> {
    let mut terminal = ratatui::Terminal::new(backend)?;
    terminal.clear()?;
    Ok(terminal)
}

/// Forces a full repaint after the screen buffer changed underneath ratatui
/// (the `/config` `tui-mode` alternate-screen switch).
///
/// `apply_tui_mode` clears the screen through the raw writer, leaving
/// ratatui's previous buffer pointing at the old screen's cells and the
/// existing frame buffer out of sync with the freshly cleared screen. The
/// clear through `Terminal` resets that diff base so the next draw emits the
/// whole frame instead of only the cells that changed since the old mode.
fn refresh_after_mode_switch<B: ratatui::backend::Backend>(
    terminal: &mut ratatui::Terminal<B>,
) -> Result<(), String> {
    terminal
        .clear()
        .map_err(|error| format!("TUI mode switched, but refreshing the terminal failed: {error}"))
}

/// The main UI loop.
#[expect(
    clippy::too_many_arguments,
    reason = "the loop threads the entry facts, the channels, and the render settings"
)]
#[expect(
    clippy::too_many_lines,
    reason = "the select loop is the entry state machine"
)]
#[expect(
    clippy::similar_names,
    reason = "session/session_id name the service field and the model field"
)]
async fn ui_loop(
    link: HostLink,
    args: &Args,
    mut session_id: String,
    cwd: String,
    mut model_name: Option<String>,
    mut provider: Option<String>,
    mut effort: Option<String>,
    show_reasoning: bool,
    boot_agent_preset: Option<String>,
    bus: &BoundedQueue<BusEvent>,
    ask_rx: &mut Receiver<Ask>,
    key_rx: &mut Receiver<UiEvent>,
    terminal: &mut ratatui::Terminal<ratatui::backend::CrosstermBackend<std::fs::File>>,
    guard: &mut TerminalGuard<env::CrosstermControl>,
    stop: Arc<AtomicBool>,
    palette: Palette,
    theme: Theme,
    color: ColorMode,
    presets: crate::details::PresetLister,
    exit_transcript: ExitOutput,
    keybindings: crate::keymap::Bindings,
    mut alternate_screen: bool,
    editor_padding_x: u16,
    output_pad: u16,
    show_hardware_cursor: bool,
    autocomplete_max_visible: u16,
    terminal_scrollback: usize,
    startup_warning: Option<String>,
    interaction_timeout_ms: u64,
) -> Result<(u32, String), String> {
    let mut palette = palette;
    // `/clear` needs the route after the first view is built, so the initial
    // view takes clones and the loop keeps the originals.
    let mut core = UiCore::new(&session_id, &cwd, model_name.clone(), provider.clone());
    core.model.theme = theme;
    core.model.show_reasoning = show_reasoning;
    core.model.git_branch = read_git_branch(&cwd);
    core.model.keybindings = keybindings;
    core.model.editor_padding_x = editor_padding_x;
    core.model.output_pad = output_pad;
    core.model.show_hardware_cursor = show_hardware_cursor;
    core.model.autocomplete_max_visible = autocomplete_max_visible;
    core.model.terminal_scrollback = terminal_scrollback;
    core.model.interaction_timeout_ms = interaction_timeout_ms;
    core.model.tui_mode = if alternate_screen {
        "fullscreen".to_owned()
    } else {
        "regular".to_owned()
    };
    core.model.reasoning_effort = effort.clone();
    {
        let writer = terminal.backend_mut().writer_mut();
        let _ = writer.write_all(crate::env::OSC133_IDLE.as_bytes());
        let _ = writer.write_all(crate::env::progress_sequence(false).as_bytes());
        let _ = writer.flush();
    }
    if let Some(warning) = startup_warning {
        core.model.notice(warning, Level::Warn);
    }
    let mut last_running_phase = core.model.running;
    let mut last_progress_active = core.model.running || core.model.compacting;
    // The fresh-session preset resolved before the loop: the boot footer
    // names it rather than waiting for the first session event. An adopted
    // session re-reads its own projection through the backfill below.
    core.model.agent_preset = boot_agent_preset;
    // The patch view is snapshotted once for this process: there is no HMR,
    // so later profile edits apply only after restart and must not make the
    // running TUI advertise or hide commands ahead of the loaded assembly.
    let disabled_modules = Arc::new(fetch_disabled_modules(&link));
    // The adopted-session boot backfill runs before the task submission and
    // the first live consumption, so the timeline carries the persisted
    // transcript when the first frame renders (PRD 18.2 会话恢复显示).
    crate::history::attach(&mut core.model);
    crate::backfill::boot_backfill(&link, &mut core.model, args.session_id.as_deref())?;
    crate::backfill::resolve_route_info(&link, &mut core.model);
    crate::backfill::resolve_context_pressure(&link, &mut core.model);
    core.model.git_branch = read_git_branch(&core.model.cwd);
    let worker_stop = Arc::new(AtomicBool::new(false));
    let (worker_reply_tx, mut worker_rx) = channel::<WorkerReport>(256);
    let (worker_tx, worker_thread) = spawn_aux_worker(
        link,
        session_id.clone(),
        Arc::clone(&worker_stop),
        worker_reply_tx,
    );
    let mut worker_guard = AuxWorkerGuard {
        stop: worker_stop,
        handles: vec![worker_thread],
    };
    let (history_tx, mut history_rx) = channel::<HistoryImport>(64);
    let history_handle = spawn_history_import(
        link,
        core.model.cwd.clone(),
        session_id.clone(),
        Arc::clone(&worker_guard.stop),
        history_tx,
    );
    worker_guard.push_handle(history_handle);
    let mut worker_session = session_id.clone();
    let mut last_changes_seq: Option<u64> = None;
    let mut active_follow: Option<String> = None;
    let _ = worker_tx.try_send(WorkerRequest::SetSession(session_id.clone()));
    let (cmd_tx, mut cmd_rx) = channel::<CommandReply>(COMMAND_CAPACITY);
    let (completion_tx, mut completion_rx) = channel::<CompletionReply>(COMPLETION_CAPACITY);
    // At most one completion universe computes at a time. A query needs a
    // synchronous `require` that can park on a busy instance lock, so
    // unbounded per-keystroke spawns would pile up blocked threads; the
    // single-in-flight guard coalesces a burst — the newest query wins once
    // the parked one returns (its result is dropped by the stale guard).
    let completion_in_flight = Arc::new(AtomicBool::new(false));
    let mut exit_code = 0_u32;
    let mut ticker = tokio::time::interval(TICK);
    let mut next_frame = tokio::time::Instant::now();
    // The dirty flag: frames paint only when something visible changed
    // (a bus event, a key, an ask, a command reply, or a tick that
    // advances a running clock or keeps the completion menu alive). An
    // idle TUI parks on the select instead of repainting at the ticker
    // rate (the shadow contract-176 discipline).
    let mut dirty = true;
    // The last 500ms clock bucket a running turn painted, so the ticker
    // redraws only when the visible clock actually advances (bug.md R8b).
    let mut last_clock_bucket: Option<i64> = None;
    // Allocator trim cadence: once when a turn settles, then every 30s of
    // idle so freed turn pages do not stay resident.
    let mut was_running = false;
    let mut last_trim = std::time::Instant::now();
    let mut last_preview_refresh = std::time::Instant::now();
    let mut last_subagent_refresh = std::time::Instant::now()
        .checked_sub(std::time::Duration::from_secs(1))
        .unwrap_or_else(std::time::Instant::now);
    let mut last_subagent_refresh_error: Option<String> = None;
    // Approval asks whose tool card has not been folded yet (the ask lane
    // can beat the session-event lane; retried after every bus event).
    let mut deferred: Vec<Ask> = Vec::new();
    if let Some(task) = &args.task
        && !task.trim().is_empty()
    {
        submit_prompt(&link, &mut core.model, task, false)?;
    }
    let now_ms = || {
        i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_millis()),
        )
        .unwrap_or(0)
    };
    loop {
        if stop.load(Ordering::SeqCst) {
            exit_code = 0;
            break;
        }
        tokio::select! {
            pop = bus.recv() => {
                fold_bus_pop(&link, &mut core, pop, &mut deferred);
                dirty = true;
            }
            Some(ask) = ask_rx.recv() => {
                if let Some(pending) = core.try_apply_ask(ask) {
                    deferred.push(pending);
                }
                dirty = true;
            }
            Some(event) = key_rx.recv() => {
                dirty = true;
                let key = match event {
                    UiEvent::Paste(text) => {
                        // Input paints immediately (DrawNow); streaming
                        // events stay on the 100ms tick cadence.
                        next_frame = tokio::time::Instant::now();
                        let now = now_ms();
                        if let KeyAction::TerminalSend(data) =
                            handle_paste(&mut core.model, &text, now)
                        {
                            dispatch_terminal_send(&link, &mut core.model, &data);
                        }
                        None
                    }
                    UiEvent::Mouse(mouse) => {
                        next_frame = tokio::time::Instant::now();
                        match crate::mouse::handle_mouse_outcome(&mut core.model, mouse) {
                            crate::mouse::MouseOutcome::Key(key) => Some(key),
                            crate::mouse::MouseOutcome::Action(KeyAction::TerminalSend(data)) => {
                                dispatch_terminal_send(&link, &mut core.model, &data);
                                None
                            }
                            crate::mouse::MouseOutcome::Action(
                                KeyAction::CopySelection(text),
                            ) => {
                                let copied = copy_text(
                                    terminal.backend_mut().writer_mut(),
                                    &text,
                                );
                                let message = match copied {
                                    Ok(()) => "Copied selection.".to_owned(),
                                    Err(ref message) => message.clone(),
                                };
                                let level = if copied.is_ok() {
                                    Level::Info
                                } else {
                                    Level::Error
                                };
                                if let Some(view) = core.model.terminal.as_mut() {
                                    let flash = if copied.is_ok() {
                                        format!("Copied {} chars", text.chars().count())
                                    } else {
                                        message.clone()
                                    };
                                    view.set_flash(flash, now_ms());
                                }
                                core.model.notice(message, level);
                                dirty = true;
                                None
                            }
                            crate::mouse::MouseOutcome::Action(_)
                            | crate::mouse::MouseOutcome::None => None,
                        }
                    }
                    UiEvent::Resize => {
                        next_frame = tokio::time::Instant::now();
                        None
                    }
                    UiEvent::Key(key) => Some(key),
                };
                if let Some(key) = key {
                    next_frame = tokio::time::Instant::now();
                    let action = core.apply_key(key, now_ms());
                    match action {
                            KeyAction::None
                            | KeyAction::ArmExit
                            | KeyAction::AnswerApproval(_)
                            | KeyAction::AnswerQuestion(_)
                            | KeyAction::CancelQuestion => {}
                            KeyAction::SecretSubmit { reference, value } => {
                                let notice = store_credential(&link, &reference, &value);
                                core.model.notice(
                                    notice.0,
                                    if notice.1 { Level::Info } else { Level::Error },
                                );
                            }
                            KeyAction::TerminalSend(data) => {
                                dispatch_terminal_send(&link, &mut core.model, &data);
                            }
                            KeyAction::EditExternal(text) => {
                                match run_external_editor(
                                    terminal.backend_mut().writer_mut(),
                                    &text,
                                    alternate_screen,
                                ) {
                                    Ok(edited) => {
                                        core.model.input = edited;
                                        core.model.caret = core.model.input.len();
                                        core.model.pastes.clear();
                                        core.model.paste_counter = 0;
                                        core.model.preferred_visual_col = None;
                                        core.model.invalidate_completion();
                                    }
                                    Err(message) => {
                                        core.model.notice(message, Level::Error);
                                    }
                                }
                                // The editor scribbled over the shared terminal
                                // buffer; reset the diff base so the next frame
                                // repaints every cell instead of only changed ones.
                                if let Err(message) = refresh_after_mode_switch(terminal) {
                                    core.model.notice(message, Level::Error);
                                }
                                dirty = true;
                            }
                            KeyAction::PasteClipboardImage => {
                                match paste_clipboard_image(&link, &mut core.model) {
                                    Ok(path) => core.model.notice(
                                        format!("Clipboard image attached as @{}.", path.display()),
                                        Level::Info,
                                    ),
                                    Err(message) => core.model.notice(message, Level::Error),
                                }
                                dirty = true;
                            }
                            KeyAction::CopyText(text) => {
                                let notice = match copy_text(
                                    terminal.backend_mut().writer_mut(),
                                    &text,
                                ) {
                                    Ok(()) => (
                                        "Copied the last assistant message.".to_owned(),
                                        Level::Info,
                                    ),
                                    Err(message) => (message, Level::Error),
                                };
                                core.model.notice(notice.0, notice.1);
                                dirty = true;
                            }
                            KeyAction::CopySelection(text) => {
                                let copied = copy_text(
                                    terminal.backend_mut().writer_mut(),
                                    &text,
                                );
                                let message = match copied {
                                    Ok(()) => "Copied selection.".to_owned(),
                                    Err(ref message) => message.clone(),
                                };
                                let level = if copied.is_ok() {
                                    Level::Info
                                } else {
                                    Level::Error
                                };
                                if let Some(view) = core.model.terminal.as_mut() {
                                    let flash = if copied.is_ok() {
                                        format!("Copied {} chars", text.chars().count())
                                    } else {
                                        message.clone()
                                    };
                                    view.set_flash(flash, now_ms());
                                }
                                core.model.notice(message, level);
                                dirty = true;
                            }
                            KeyAction::CopyPreview(text) => {
                                let notice = match copy_text(
                                    terminal.backend_mut().writer_mut(),
                                    &text,
                                ) {
                                    Ok(()) => ("Copied preview.".to_owned(), Level::Info),
                                    Err(message) => (message, Level::Error),
                                };
                                core.model.notice(notice.0, notice.1);
                                dirty = true;
                            }
                            KeyAction::CopyPicker(text) => {
                                let notice = match copy_text(
                                    terminal.backend_mut().writer_mut(),
                                    &text,
                                ) {
                                    Ok(()) => ("Copied picker value.".to_owned(), Level::Info),
                                    Err(message) => (message, Level::Error),
                                };
                                core.model.notice(notice.0, notice.1);
                                dirty = true;
                            }
                            KeyAction::RenameSession { target, title } => {
                                match rename_session_for(
                                    &link,
                                    &mut core.model,
                                    &target,
                                    &title,
                                ) {
                                    Ok(accepted) => {
                                        if let Some(picker) =
                                            core.model.picker.as_mut()
                                        {
                                            picker.rename_value(&target, &accepted);
                                        }
                                        core.model.notice(
                                            format!("Renamed session to \"{accepted}\"."),
                                            Level::Info,
                                        );
                                    }
                                    Err(message) => {
                                        core.model.notice(message, Level::Error);
                                    }
                                }
                                dirty = true;
                            }
                            KeyAction::SettingChanged { key, value } => {
                                if key == "theme" {
                                    palette = core.model.theme.palette();
                                }
                                if key == "tui-mode" {
                                    let mode = value
                                        .as_str()
                                        .unwrap_or("fullscreen")
                                        .to_owned();
                                    if let Err(message) = apply_tui_mode(
                                        &link,
                                        &mut core.model,
                                        &mode,
                                        &mut alternate_screen,
                                        terminal.backend_mut().writer_mut(),
                                        Some(guard),
                                    ) {
                                        core.model.notice(message, Level::Error);
                                    } else if let Err(message) =
                                        refresh_after_mode_switch(terminal)
                                    {
                                        core.model.notice(message, Level::Error);
                                    }
                                } else {
                                    if let Err(message) =
                                        persist_tui_setting(&link, &key, &value)
                                    {
                                        core.model.notice(
                                            format!(
                                                "Setting applied for this session, but saving failed: {message}"
                                            ),
                                            Level::Warn,
                                        );
                                    }
                                    let shown = value
                                        .as_str()
                                        .map_or_else(|| value.to_string(), str::to_owned);
                                    core.model.set_toast(format!("{key}: {shown}"), now_ms());
                                }
                                dirty = true;
                            }
                            KeyAction::Suspend => {
                                suspend_terminal(
                                    terminal.backend_mut().writer_mut(),
                                    alternate_screen,
                                );
                                let _ = terminal.clear();
                                dirty = true;
                            }
                            KeyAction::Submit(text) => {
                                submit_prompt(&link, &mut core.model, &text, true)?;
                            }
                            KeyAction::FollowUp(text) => {
                                submit_prompt_mode(
                                    &link,
                                    &mut core.model,
                                    &text,
                                    true,
                                    QueueMode::FollowUp,
                                )?;
                            }
                            KeyAction::RestoreQueue => {
                                let (message, level, _keep_inbox) =
                                    restore_queue(&link, &mut core.model);
                                core.model.notice(message, level);
                                dirty = true;
                            }
                            KeyAction::Command(line) => {
                                // Local commands settle on the UI thread; only
                                // a non-local line reaches the commands service
                                // (PRD 19.2 item 52). `/clear` and `/exit` ask
                                // the loop itself to act, so their effect rides
                                // out of the settle call.
                                let (_, effect) = settle_command_line_with_presets(
                                    &mut core.model,
                                    &line,
                                    |input| {
                                        let tx = cmd_tx.clone();
                                        let session = session_id.clone();
                                        let input = input.to_owned();
                                        tokio::task::spawn_blocking(move || {
                                            let reply = execute_command(&link, &session, &input);
                                            if tx
                                                .try_send(CommandReply { line: input, reply })
                                                .is_err()
                                            {
                                                let _ = writeln_stderr(
                                                    "fr: tui: the command reply lane is full; dropping one result",
                                                );
                                            }
                                        });
                                    },
                                    Some(&presets),
                                );
                                match effect {
                                    Some(LocalEffect::Exit(code)) => {
                                        exit_code = code;
                                        break;
                                    }
                                    Some(LocalEffect::Export) => {
                                        let notice = export_session(&link, &core.model);
                                        core.model.notice(
                                            notice.0,
                                            if notice.1 { Level::Info } else { Level::Error },
                                        );
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Clear) => {
                                        let current_cwd = core.model.cwd.clone();
                                        match clear_session(
                                            &link,
                                            &mut core.model,
                                            &current_cwd,
                                            provider.as_deref(),
                                            model_name.as_deref(),
                                            effort.as_deref(),
                                            &mut session_id,
                                        ) {
                                            Ok(()) => {
                                                core.abandon_session_interactions(&mut deferred);
                                                dirty = true;
                                            }
                                            Err(message) => {
                                                core.model.notice(message, Level::Error);
                                                dirty = true;
                                            }
                                        }
                                    }
                                    Some(LocalEffect::Preset(preset)) if !preset.is_empty() => {
                                        // A bare `/preset` (empty id) is
                                        // answered by the local pass with its
                                        // roster notice, so it never reaches
                                        // this guard; only a named id selects.
                                        match select_agent_preset(&link, &session_id, &preset) {
                                            Ok(committed) => {
                                                core.model.agent_preset =
                                                    Some(committed.clone());
                                                core.model.notice(
                                                    format!("Agent preset: {committed}"),
                                                    Level::Info,
                                                );
                                            }
                                            Err(message) => {
                                                core.model.notice(message, Level::Error);
                                            }
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Model(None)) => {
                                        match model_picker(&link, &core.model) {
                                            Ok(picker) => core.model.open_picker(picker),
                                            Err(message) => {
                                                core.model.notice(message, Level::Error);
                                            }
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Model(Some(choice))) => {
                                        let running = core.model.running;
                                        match select_model(
                                            &link,
                                            &mut core.model,
                                            &choice,
                                            running,
                                        ) {
                                            Ok(notice) => {
                                                provider.clone_from(&core.model.provider);
                                                model_name.clone_from(&core.model.model);
                                                effort.clone_from(&core.model.reasoning_effort);
                                                core.model.notice(notice, Level::Info);
                                            }
                                            Err(message) => {
                                                core.model.notice(message, Level::Error);
                                            }
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Status) => {
                                        let text = status_notice(&link, &core.model);
                                        core.model.notice(text, Level::Info);
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Resume(None)) => {
                                        if core.model.running {
                                            core.model.notice(
                                                "Cannot switch sessions while a turn is running; cancel it first.",
                                                Level::Warn,
                                            );
                                        } else {
                                            match resume_picker(&link, &core.model) {
                                                Ok(picker) if picker.rows.is_empty() => {
                                                    core.model.notice(
                                                        format!(
                                                            "No stored sessions in {} are resumable.",
                                                            core.model.cwd
                                                        ),
                                                        Level::Info,
                                                    );
                                                }
                                                Ok(picker) => core.model.open_picker(picker),
                                                Err(message) => {
                                                    core.model.notice(message, Level::Error);
                                                }
                                            }
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Resume(Some(target))) => {
                                        let current_cwd = core.model.cwd.clone();
                                        match switch_session(
                                            &link,
                                            &mut core.model,
                                            &target,
                                            &current_cwd,
                                            provider.as_deref(),
                                            model_name.as_deref(),
                                            effort.as_deref(),
                                        ) {
                                            Ok(()) => {
                                                session_id = target;
                                                core.abandon_session_interactions(&mut deferred);
                                                core.model.notice(resumed_notice(&core.model), Level::Info);
                                            }
                                            Err(message) => {
                                                core.model.notice(message, Level::Error);
                                            }
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Rename(None)) => {
                                        let text = core.model.title.as_ref().map_or_else(
                                            || "This session has no title yet. Use /rename <title>.".to_owned(),
                                            |title| format!(
                                                "Session title: {title}\nUse /rename <title> to change it."
                                            ),
                                        );
                                        core.model.notice(text, Level::Info);
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Rename(Some(title))) => {
                                        match rename_session(&link, &mut core.model, &title) {
                                            Ok(title) => core.model.notice(
                                                format!("Session title: {title}"),
                                                Level::Info,
                                            ),
                                            Err(message) => {
                                                core.model.notice(message, Level::Error);
                                            }
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Fork(None)) => {
                                        match fork_picker(&link, &core.model) {
                                            Ok(picker) => core.model.open_picker(picker),
                                            Err(message) => {
                                                core.model.notice(message, Level::Error);
                                            }
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Fork(Some(boundary))) => {
                                        let current_cwd = core.model.cwd.clone();
                                        match fork_session(
                                            &link,
                                            &mut core.model,
                                            Some(boundary),
                                            &current_cwd,
                                            provider.as_deref(),
                                            model_name.as_deref(),
                                            effort.as_deref(),
                                        ) {
                                            Ok(child) => {
                                                session_id.clone_from(&child);
                                                core.abandon_session_interactions(&mut deferred);
                                                core.model.notice(
                                                    format!("Forked to session {child}."),
                                                    Level::Info,
                                                );
                                            }
                                            Err(message) => {
                                                core.model.notice(message, Level::Error);
                                            }
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Schedule(args)) => {
                                        let picker_kind = match args.as_slice() {
                                            [verb] if verb == "delete" => {
                                                Some(PickerKind::ScheduleDelete)
                                            }
                                            [verb] if verb == "history" => {
                                                Some(PickerKind::ScheduleHistory)
                                            }
                                            _ => None,
                                        };
                                        if let Some(kind) = picker_kind {
                                            match schedule_picker(&link, &core.model, kind) {
                                                Ok(picker) if picker.rows.is_empty() => {
                                                    core.model.notice(
                                                        "No active reminders for this session.",
                                                        Level::Info,
                                                    );
                                                }
                                                Ok(picker) => core.model.open_picker(picker),
                                                Err(message) => {
                                                    core.model.notice(message, Level::Error);
                                                }
                                            }
                                        } else {
                                            let (text, ok) =
                                                schedule_notice(&link, &core.model, &args);
                                            core.model.notice(
                                                text,
                                                if ok { Level::Info } else { Level::Error },
                                            );
                                        }
                                        let _ = worker_tx
                                            .try_send(WorkerRequest::RefreshSchedule);
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Queue(args)) => {
                                        let picker_kind = match args.as_slice() {
                                            [verb] if verb == "drop" => {
                                                Some(PickerKind::QueueDrop)
                                            }
                                            [verb] if verb == "steer" => {
                                                Some(PickerKind::QueueSteer)
                                            }
                                            [verb] if verb == "edit" => {
                                                Some(PickerKind::QueueEdit)
                                            }
                                            _ => None,
                                        };
                                        if let Some(kind) = picker_kind {
                                            let pending = core
                                                .model
                                                .queue
                                                .iter()
                                                .any(|queued| !queued.claimed);
                                            if pending {
                                                core.model
                                                    .open_picker(queue_picker(&core.model, kind));
                                            } else {
                                                core.model.notice(
                                                    "No pending queue items.",
                                                    Level::Info,
                                                );
                                            }
                                        } else {
                                            let (text, ok) =
                                                queue_notice(&link, &mut core.model, &args);
                                            core.model.notice(
                                                text,
                                                if ok { Level::Info } else { Level::Error },
                                            );
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Attach(path)) => {
                                        if path.is_empty() {
                                            if let Err(message) = open_files_picker(
                                                &link,
                                                &mut core.model,
                                                ".",
                                                PickerKind::Attach,
                                            ) {
                                                core.model.notice(message, Level::Error);
                                            }
                                        } else {
                                            let text = attach_path(&mut core.model, &path);
                                            core.model.notice(
                                                text.0,
                                                if text.1 {
                                                    Level::Info
                                                } else {
                                                    Level::Error
                                                },
                                            );
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Pin(pinned)) => {
                                        match set_session_pin(&link, &core.model.session_id, pinned) {
                                            Ok(()) => core.model.notice(
                                                if pinned { "Session pinned." } else { "Session unpinned." },
                                                Level::Info,
                                            ),
                                            Err(message) => {
                                                core.model.notice(message, Level::Error);
                                            }
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Archive(archived)) => {
                                        match set_session_archive(
                                            &link,
                                            &core.model.session_id,
                                            archived,
                                        ) {
                                            Ok(()) => core.model.notice(
                                                if archived {
                                                    "Session archived."
                                                } else {
                                                    "Session restored from the archive."
                                                },
                                                Level::Info,
                                            ),
                                            Err(message) => {
                                                core.model.notice(message, Level::Error);
                                            }
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Files(args)) => {
                                        if args.is_empty() {
                                            if let Err(message) = open_files_picker(
                                                &link,
                                                &mut core.model,
                                                ".",
                                                PickerKind::Files,
                                            ) {
                                                core.model.notice(message, Level::Error);
                                            }
                                        } else {
                                            match run_files_command(
                                                &link,
                                                &mut core.model,
                                                &args,
                                            ) {
                                                Ok(Some(notice)) => core
                                                    .model
                                                    .notice(notice, Level::Info),
                                                Ok(None) => {}
                                                Err(message) => core
                                                    .model
                                                    .notice(message, Level::Error),
                                            }
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Jobs(args)) => match args.as_slice() {
                                        [] => {
                                            if !core.model.job_panel {
                                                core.model.job_panel_pending_open = true;
                                            }
                                            if worker_tx
                                                .try_send(WorkerRequest::RefreshJobs)
                                                .is_err()
                                            {
                                                core.model.job_panel_pending_open = false;
                                                core.model.notice(
                                                    "Jobs refresh failed: the background worker queue is full."
                                                        .to_owned(),
                                                    Level::Error,
                                                );
                                            }
                                        }
                                        [verb, id] if verb == "show" => {
                                            begin_job_follow(
                                                &mut core.model,
                                                &worker_tx,
                                                id,
                                            );
                                        }
                                        [verb, id] if verb == "kill" => {
                                            request_kill_job(
                                                &mut core.model,
                                                &worker_tx,
                                                id,
                                            );
                                        }
                                        [verb] if verb == "kill" || verb == "show" => {
                                            core.model.notice(
                                                format!("/jobs {verb} needs a job id."),
                                                Level::Error,
                                            );
                                        }
                                        _ => core.model.notice(
                                            "/jobs takes [kill|show] <id> only.",
                                            Level::Error,
                                        ),
                                    },
                                    Some(LocalEffect::Terminal(args)) => {
                                        match run_terminal(&link, &mut core.model, &args) {
                                            Ok(()) => {}
                                            Err(message) => core
                                                .model
                                                .notice(message, Level::Error),
                                        }
                                        let _ = worker_tx
                                            .try_send(WorkerRequest::RefreshTerminals);
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Plugins) => {
                                        match show_plugins(&link, &mut core.model) {
                                            Ok(()) => {}
                                            Err(message) => core
                                                .model
                                                .notice(message, Level::Error),
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Mcp) => {
                                        match show_mcp(&link, &mut core.model) {
                                            Ok(()) => {}
                                            Err(message) => core
                                                .model
                                                .notice(message, Level::Error),
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Config(args)) => {
                                        match run_config(&link, &mut core.model, &args) {
                                            Ok(()) => {}
                                            Err(message) => core
                                                .model
                                                .notice(message, Level::Error),
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Key(args)) => {
                                        match run_key(&link, &mut core.model, &args) {
                                            Ok(()) => {}
                                            Err(message) => core
                                                .model
                                                .notice(message, Level::Error),
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Changes(args)) => {
                                        match run_changes(&link, &mut core.model, &args) {
                                            Ok(()) => {}
                                            Err(message) => core
                                                .model
                                                .notice(message, Level::Error),
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Workflows) => {
                                        core.model.preview_search = None;
                                        core.model.workflow_overlay =
                                            Some(WorkflowOverlay {
                                                selected: 0,
                                                detail: None,
                                            });
                                        dirty = true;
                                    }
                                    Some(LocalEffect::PlanShow) => {
                                        match core.model.latest_plan() {
                                            Some(preview) => {
                                                core.model.preview_search = None;
                                                core.model.plan_preview = Some(preview);
                                            }
                                            None => core.model.notice(
                                                "No submitted plan is in this session.",
                                                Level::Info,
                                            ),
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Hotkeys) => {
                                        core.model.preview_search = None;
                                        core.model.info_panel = Some(InfoPanel {
                                            title: "Hotkeys".to_owned(),
                                            lines: crate::keymap::hotkey_lines(
                                                &core.model.keybindings,
                                            ),
                                            scroll: 0,
                                        });
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Settings) => {
                                        core.model.settings = Some(
                                            crate::model::SettingsOverlay::default(),
                                        );
                                        core.model.invalidate_completion();
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Theme(choice)) => {
                                        let choice = choice.unwrap_or_else(|| "menu".to_owned());
                                        if choice == "menu" {
                                            let index = crate::model::THEME_CHOICES
                                                .iter()
                                                .position(|name| {
                                                    *name == core.model.theme.spelling()
                                                })
                                                .unwrap_or(0);
                                            core.model.settings = Some(
                                                crate::model::SettingsOverlay {
                                                    theme_menu: Some(index),
                                                    ..crate::model::SettingsOverlay::default()
                                                },
                                            );
                                            core.model.invalidate_completion();
                                        } else {
                                            let normalized = if choice == "system" {
                                                "auto"
                                            } else {
                                                choice.as_str()
                                            };
                                            let value = json!(normalized);
                                            if let Some(applied) =
                                                core.model.apply_setting("theme", &value)
                                            {
                                                palette = core.model.theme.palette();
                                                if let Err(message) =
                                                    persist_tui_setting(&link, "theme", &applied)
                                                {
                                                    core.model.notice(
                                                        format!(
                                                            "Theme applied for this session, but saving failed: {message}"
                                                        ),
                                                        Level::Warn,
                                                    );
                                                } else {
                                                    core.model.notice(
                                                        format!(
                                                            "Theme: {}",
                                                            core.model.theme.spelling()
                                                        ),
                                                        Level::Info,
                                                    );
                                                }
                                            }
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Tree) => {
                                        match tree_picker(&link, &core.model) {
                                            Ok(picker) => {
                                                if picker.rows.is_empty() {
                                                    core.model.notice(
                                                        "No stored sessions in this folder.",
                                                        Level::Info,
                                                    );
                                                } else {
                                                    core.model.open_picker(picker);
                                                }
                                            }
                                            Err(message) => {
                                                core.model.notice(message, Level::Error);
                                            }
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::TuiMode(choice)) => {
                                        match choice {
                                            None => core.model.notice(
                                                format!(
                                                    "TUI mode: {}",
                                                    core.model.tui_mode
                                                ),
                                                Level::Info,
                                            ),
                                            Some(mode) => {
                                                let alternate = &mut alternate_screen;
                                                if let Err(message) = apply_tui_mode(
                                                    &link,
                                                    &mut core.model,
                                                    &mode,
                                                    alternate,
                                                    terminal.backend_mut().writer_mut(),
                                                    Some(guard),
                                                ) {
                                                    core.model.notice(message, Level::Error);
                                                } else if let Err(message) =
                                                    refresh_after_mode_switch(terminal)
                                                {
                                                    core.model.notice(message, Level::Error);
                                                }
                                            }
                                        }
                                        dirty = true;
                                    }
                                    Some(LocalEffect::Preset(_)) | None => {}
                                }
                            }
                            KeyAction::Interrupt => {
                                if let Some((message, level)) =
                                    interrupt_turn(&link, &mut core.model, &session_id)
                                {
                                    core.model.notice(message, level);
                                    dirty = true;
                                }
                            }
                            KeyAction::Exit(code) => {
                                exit_code = code;
                                break;
                            }
                            KeyAction::CyclePreset => {
                                // The footer's mode segment is the single
                                // display face; a transcript notice would
                                // fake a conversation event.
                                cycle_preset(&link, &mut core.model, &session_id);
                                dirty = true;
                            }
                            KeyAction::SubagentOpen(target) => {
                                match open_subagent_preview(&link, &mut core.model, &target) {
                                    Ok(()) => {}
                                    Err(message) => {
                                        core.model.notice(message, Level::Error);
                                    }
                                }
                                dirty = true;
                            }
                            KeyAction::SubagentInterrupt(target) => {
                                match interrupt_subagent(&link, &core.model, &target) {
                                    Ok(()) => core.model.notice(
                                        format!("Subagent {target} interrupted."),
                                        Level::Info,
                                    ),
                                    Err(message) => {
                                        core.model.notice(
                                            format!("Subagent interrupt failed: {message}"),
                                            Level::Error,
                                        );
                                    }
                                }
                                dirty = true;
                            }
                            KeyAction::SubagentSend { target, text } => {
                                match send_subagent_message(&link, &core.model, &target, &text) {
                                    Ok(()) => core.model.notice(
                                        format!("Message queued for {target}."),
                                        Level::Info,
                                    ),
                                    Err(message) => {
                                        // Keep the draft so the operator can retry.
                                        core.model.subagent_prompt =
                                            Some(crate::model::SubagentPrompt {
                                                target: target.clone(),
                                                text: text.clone(),
                                            });
                                        core.model.subagent_prompt_caret = Some(text.len());
                                        core.model.notice(
                                            format!("Subagent message failed: {message}"),
                                            Level::Error,
                                        );
                                    }
                                }
                                dirty = true;
                            }
                            KeyAction::JobShow(id) => {
                                begin_job_follow(&mut core.model, &worker_tx, &id);
                                dirty = true;
                            }
                            KeyAction::JobKill(id) => {
                                request_kill_job(&mut core.model, &worker_tx, &id);
                                dirty = true;
                            }
                            KeyAction::PickerPreview(choice) => {
                                if choice.kind == PickerKind::Resume
                                    && let Err(message) = open_session_preview(
                                        &link,
                                        &mut core.model,
                                        &choice.value,
                                    )
                                {
                                    let title = choice.value.chars().take(8).collect::<String>();
                                    core.model.subagent_preview =
                                        Some(crate::model::SubagentPreview {
                                            heading: "Session".to_owned(),
                                            id: choice.value.clone(),
                                            title,
                                            lines: vec![format!(
                                                "preview unavailable: {message}"
                                            )],
                                            scroll: 0,
                                        });
                                }
                                dirty = true;
                            }
                            KeyAction::PickerConfirm(choice) => {
                                match choice.kind {
                                    PickerKind::Resume | PickerKind::Tree => {
                                        if core.model.running {
                                            core.model.notice(
                                                "Cannot switch sessions while a turn is running; cancel it first.",
                                                Level::Warn,
                                            );
                                        } else {
                                            let current_cwd = core.model.cwd.clone();
                                            match switch_session(
                                                &link,
                                                &mut core.model,
                                                &choice.value,
                                                &current_cwd,
                                                provider.as_deref(),
                                                model_name.as_deref(),
                                                effort.as_deref(),
                                            ) {
                                                Ok(()) => {
                                                    session_id.clone_from(&choice.value);
                                                    core.abandon_session_interactions(
                                                        &mut deferred,
                                                    );
                                                    core.model.notice(
                                                        resumed_notice(&core.model),
                                                        Level::Info,
                                                    );
                                                }
                                                Err(message) => {
                                                    core.model.notice(message, Level::Error);
                                                }
                                            }
                                        }
                                    }
                                    PickerKind::Fork => {
                                        let boundary = match choice.value.as_str() {
                                            "end" => Some(None),
                                            other => other.parse::<u64>().ok().map(Some),
                                        };
                                        if let Some(boundary) = boundary {
                                            let current_cwd = core.model.cwd.clone();
                                            match fork_session(
                                                &link,
                                                &mut core.model,
                                                boundary,
                                                &current_cwd,
                                                provider.as_deref(),
                                                model_name.as_deref(),
                                                effort.as_deref(),
                                            ) {
                                                Ok(child) => {
                                                    session_id.clone_from(&child);
                                                    core.abandon_session_interactions(
                                                        &mut deferred,
                                                    );
                                                    core.model.notice(
                                                        format!("Forked to session {child}."),
                                                        Level::Info,
                                                    );
                                                }
                                                Err(message) => {
                                                    core.model.notice(message, Level::Error);
                                                }
                                            }
                                        } else {
                                            core.model.notice(
                                                format!(
                                                    "Invalid fork point \"{}\".",
                                                    choice.value
                                                ),
                                                Level::Error,
                                            );
                                        }
                                    }
                                    PickerKind::Model => {
                                        if let Some((route_provider, route_model)) =
                                            choice.value.split_once('/')
                                        {
                                            let route_provider = route_provider.to_owned();
                                            let route_model = route_model.to_owned();
                                            let running = core.model.running;
                                            match effort_picker(
                                                &link,
                                                &core.model,
                                                &route_provider,
                                                &route_model,
                                            ) {
                                                Ok(Some(picker)) => {
                                                    core.model.open_picker(picker);
                                                }
                                                Ok(None) => {
                                                    let selection = ModelChoice {
                                                        provider: route_provider,
                                                        model: route_model,
                                                        reasoning_effort: None,
                                                    };
                                                    match select_model(
                                                        &link,
                                                        &mut core.model,
                                                        &selection,
                                                        running,
                                                    ) {
                                                        Ok(notice) => {
                                                            provider.clone_from(
                                                                &core.model.provider,
                                                            );
                                                            model_name.clone_from(
                                                                &core.model.model,
                                                            );
                                                            effort.clone_from(
                                                                &core.model.reasoning_effort,
                                                            );
                                                            core.model
                                                                .notice(notice, Level::Info);
                                                        }
                                                        Err(message) => {
                                                            core.model
                                                                .notice(message, Level::Error);
                                                        }
                                                    }
                                                }
                                                Err(message) => {
                                                    // The route came from the
                                                    // catalog, so it is still
                                                    // selectable; only the
                                                    // effort metadata is
                                                    // unknown.
                                                    core.model.notice(
                                                        format!(
                                                            "Reasoning metadata unavailable: {message}"
                                                        ),
                                                        Level::Warn,
                                                    );
                                                    let selection = ModelChoice {
                                                        provider: route_provider,
                                                        model: route_model,
                                                        reasoning_effort: None,
                                                    };
                                                    match select_model(
                                                        &link,
                                                        &mut core.model,
                                                        &selection,
                                                        running,
                                                    ) {
                                                        Ok(notice) => {
                                                            provider.clone_from(
                                                                &core.model.provider,
                                                            );
                                                            model_name.clone_from(
                                                                &core.model.model,
                                                            );
                                                            effort.clone_from(
                                                                &core.model.reasoning_effort,
                                                            );
                                                            core.model
                                                                .notice(notice, Level::Info);
                                                        }
                                                        Err(message) => {
                                                            core.model
                                                                .notice(message, Level::Error);
                                                        }
                                                    }
                                                }
                                            }
                                        } else {
                                            core.model.notice(
                                                format!(
                                                    "Model route \"{}\" is not spelled <provider>/<model>.",
                                                    choice.value
                                                ),
                                                Level::Error,
                                            );
                                        }
                                    }
                                    PickerKind::Effort => {
                                        if let Some((route_provider, route_model)) = choice.target
                                        {
                                            let running = core.model.running;
                                            let selection = ModelChoice {
                                                provider: route_provider,
                                                model: route_model,
                                                reasoning_effort: Some(choice.value),
                                            };
                                            match select_model(
                                                &link,
                                                &mut core.model,
                                                &selection,
                                                running,
                                            ) {
                                                Ok(notice) => {
                                                    provider.clone_from(&core.model.provider);
                                                    model_name.clone_from(&core.model.model);
                                                    effort.clone_from(
                                                        &core.model.reasoning_effort,
                                                    );
                                                    core.model.notice(notice, Level::Info);
                                                }
                                                Err(message) => {
                                                    core.model.notice(message, Level::Error);
                                                }
                                            }
                                        } else {
                                            core.model.notice(
                                                "The effort picker lost its pending route.",
                                                Level::Error,
                                            );
                                        }
                                    }
                                    PickerKind::Preset => {
                                        match select_agent_preset(
                                            &link,
                                            &session_id,
                                            &choice.value,
                                        ) {
                                            Ok(committed) => {
                                                core.model.agent_preset =
                                                    Some(committed.clone());
                                                core.model.notice(
                                                    format!("Agent preset: {committed}"),
                                                    Level::Info,
                                                );
                                            }
                                            Err(message) => {
                                                core.model.notice(message, Level::Error);
                                            }
                                        }
                                    }
                                    PickerKind::ScheduleDelete => {
                                        let args =
                                            vec!["delete".to_owned(), choice.value.clone()];
                                        let (text, ok) =
                                            schedule_notice(&link, &core.model, &args);
                                        core.model.notice(
                                            text,
                                            if ok { Level::Info } else { Level::Error },
                                        );
                                        if ok {
                                            let _ = worker_tx
                                                .try_send(WorkerRequest::RefreshSchedule);
                                        }
                                    }
                                    PickerKind::ScheduleHistory => {
                                        let args =
                                            vec!["history".to_owned(), choice.value.clone()];
                                        let (text, ok) =
                                            schedule_notice(&link, &core.model, &args);
                                        core.model.notice(
                                            text,
                                            if ok { Level::Info } else { Level::Error },
                                        );
                                    }
                                    PickerKind::QueueEdit => {
                                        match restore_queue_item(
                                            &link,
                                            &mut core.model,
                                            &choice.value,
                                        ) {
                                            Ok(message) => {
                                                core.model.notice(message, Level::Info);
                                            }
                                            Err(message) => {
                                                core.model.notice(message, Level::Warn);
                                            }
                                        }
                                    }
                                    PickerKind::QueueDrop | PickerKind::QueueSteer => {
                                        if let Some(position) = core
                                            .model
                                            .queue
                                            .iter()
                                            .position(|queued| queued.id == choice.value)
                                        {
                                            let verb = if choice.kind
                                                == PickerKind::QueueDrop
                                            {
                                                "drop"
                                            } else {
                                                "steer"
                                            };
                                            let args = vec![
                                                verb.to_owned(),
                                                (position + 1).to_string(),
                                            ];
                                            let (text, ok) = queue_notice(
                                                &link,
                                                &mut core.model,
                                                &args,
                                            );
                                            core.model.notice(
                                                text,
                                                if ok { Level::Info } else { Level::Error },
                                            );
                                        } else {
                                            core.model.notice(
                                                "That queued prompt is no longer pending.",
                                                Level::Warn,
                                            );
                                        }
                                    }
                                    PickerKind::Files => {
                                        if let Some(path) = choice.value.strip_prefix("d:") {
                                            if let Err(message) = open_files_picker(
                                                &link,
                                                &mut core.model,
                                                path,
                                                PickerKind::Files,
                                            ) {
                                                core.model.notice(message, Level::Error);
                                            }
                                        } else if let Some(path) =
                                            choice.value.strip_prefix("f:")
                                        {
                                            if let Err(message) = read_file_preview(
                                                &link,
                                                &mut core.model,
                                                path,
                                            ) {
                                                core.model.notice(message, Level::Error);
                                            }
                                        } else {
                                            core.model.notice(
                                                format!(
                                                    "Unknown file-picker entry \"{}\".",
                                                    choice.value
                                                ),
                                                Level::Error,
                                            );
                                        }
                                    }
                                    PickerKind::Attach => {
                                        if let Some(path) = choice.value.strip_prefix("d:") {
                                            if let Err(message) = open_files_picker(
                                                &link,
                                                &mut core.model,
                                                path,
                                                PickerKind::Attach,
                                            ) {
                                                core.model.notice(message, Level::Error);
                                            }
                                        } else if let Some(path) =
                                            choice.value.strip_prefix("f:")
                                        {
                                            let text = attach_path(&mut core.model, path);
                                            core.model.notice(
                                                text.0,
                                                if text.1 {
                                                    Level::Info
                                                } else {
                                                    Level::Error
                                                },
                                            );
                                        } else {
                                            core.model.notice(
                                                format!(
                                                    "Unknown file-picker entry \"{}\".",
                                                    choice.value
                                                ),
                                                Level::Error,
                                            );
                                        }
                                    }
                                    PickerKind::Config => {
                                        if let Err(message) = show_config_namespace(
                                            &link,
                                            &mut core.model,
                                            &choice.value,
                                        ) {
                                            core.model.notice(message, Level::Error);
                                        }
                                    }
                                    PickerKind::Changes => {
                                        if let Err(message) = show_changes_diff(
                                            &link,
                                            &mut core.model,
                                            &choice.value,
                                        ) {
                                            core.model.notice(message, Level::Error);
                                        }
                                    }
                                    PickerKind::Terminal => {
                                        if let Err(message) = attach_terminal(
                                            &link,
                                            &mut core.model,
                                            &choice.value,
                                        ) {
                                            core.model.notice(message, Level::Error);
                                        }
                                    }
                                    PickerKind::Shell => {
                                        if let Err(message) = create_terminal(
                                            &link,
                                            &mut core.model,
                                            Some(&choice.value),
                                        ) {
                                            core.model.notice(message, Level::Error);
                                        }
                                    }
                                }
                                dirty = true;
                            }
                        }
                    }
            }
            Some(reply) = cmd_rx.recv() => {
                // An unknown `/name` is plain text (the dsh enter decision
                // table): send it so the pre-step gesture can claim it. A
                // refused send keeps the draft visible.
                if let Some(line) = core.apply_command_reply(reply)
                    && let Err(message) = submit_prompt(&link, &mut core.model, &line, true)
                {
                    core.model.notice(message, Level::Error);
                }
                dirty = true;
            }
            Some(reply) = completion_rx.recv() => {
                core.apply_completion_reply(reply, now_ms());
                dirty = true;
            }
            Some(batch) = history_rx.recv() => {
                if core.model.cwd == batch.cwd {
                    crate::history::import_prompts(
                        &mut core.model,
                        &batch.session,
                        &batch.prompts,
                    );
                    dirty = true;
                }
            }
            Some(report) = worker_rx.recv() => {
                if report.session == session_id {
                    apply_worker_reply(&mut core.model, report.reply);
                    dirty = true;
                }
            }
            _ = ticker.tick() => {
                let now = now_ms();
                let blocks_changed = core.tick(now);
                core.model.refresh_completion(now);
                // Poll only when nothing computes: `poll_completion` consumes
                // the debounce, so polling during an in-flight run would burn
                // the newest query's timer with no spawn. Leaving the due
                // timer armed lets the next tick after the parked run returns
                // pick up the newest query.
                if !completion_in_flight.load(Ordering::SeqCst)
                    && let Some(query) = core.model.poll_completion(now)
                {
                    // The completion universe needs a synchronous `require`
                    // into the commands/skills services. That call parks on a
                    // plugin instance lock while a command runs inside that
                    // instance (`/compact`'s handler nests the compaction
                    // service call), so computing it here froze the whole TUI
                    // until the command finished. The blocking worker computes
                    // it and the reply lane folds the result back. Only one
                    // runs at a time (see `completion_in_flight`).
                    completion_in_flight.store(true, Ordering::SeqCst);
                    let tx = completion_tx.clone();
                    let session = session_id.clone();
                    let query_cwd = core.model.cwd.clone();
                    let in_flight = Arc::clone(&completion_in_flight);
                    let mut hints = completion_hints(&core.model);
                    hints.disabled_modules = Some(Arc::clone(&disabled_modules));
                    tokio::task::spawn_blocking(move || {
                        let _clear = CompletionGuard(move || {
                            in_flight.store(false, Ordering::SeqCst);
                        });
                        let (items, diagnostic) =
                            completion_items(&link, &session, &query_cwd, &query, &hints);
                        if tx
                            .try_send(CompletionReply {
                                query,
                                items,
                                diagnostic,
                            })
                            .is_err()
                        {
                            let _ = writeln_stderr(
                                "fr: tui: the completion reply lane is full; dropping one result",
                            );
                        }
                    });
                }
                if core
                    .model
                    .terminal
                    .as_mut()
                    .is_some_and(|view| view.expire_flash(now))
                {
                    dirty = true;
                }
                // A tick that mutates settled blocks (the Queued->Running
                // tool-card flip) must repaint immediately; it is a discrete
                // lifecycle change, not a periodic clock advance, so it must
                // not wait for the 500ms bucket (bug.md R8b).
                if core
                    .model
                    .terminal
                    .as_ref()
                    .is_some_and(|view| !view.closed)
                {
                    match poll_terminal(&link, &mut core.model) {
                        Ok(true) => dirty = true,
                        Ok(false) => {}
                        Err(message) => {
                            core.model.notice(message, Level::Error);
                            core.model.terminal = None;
                            dirty = true;
                        }
                    }
                    sync_terminal_resize(&link, &mut core.model);
                }
                let tree_wanted = core.model.subagent_panel
                    || !core.model.running_delegations().is_empty();
                if tree_wanted
                    && last_subagent_refresh.elapsed() >= std::time::Duration::from_millis(500)
                {
                    last_subagent_refresh = std::time::Instant::now();
                    match refresh_subagent_tree(&link, &mut core.model) {
                        Ok(true) => {
                            dirty = true;
                            last_subagent_refresh_error = None;
                        }
                        Ok(false) => last_subagent_refresh_error = None,
                        Err(message) => {
                            if last_subagent_refresh_error.as_deref() != Some(message.as_str()) {
                                core.model.notice(
                                    format!("Subagent refresh failed: {message}"),
                                    Level::Error,
                                );
                                last_subagent_refresh_error = Some(message);
                                dirty = true;
                            }
                        }
                    }
                }
                if last_preview_refresh.elapsed() >= std::time::Duration::from_millis(500)
                    && let Some(target) = core
                        .model
                        .subagent_preview
                        .as_ref()
                        .filter(|preview| preview.heading == "Subagent")
                        .map(|preview| preview.id.clone())
                {
                    last_preview_refresh = std::time::Instant::now();
                    if open_subagent_preview(&link, &mut core.model, &target).is_ok() {
                        dirty = true;
                    }
                }
                if blocks_changed {
                    dirty = true;
                }
                // Running turns advance visible clocks (the 500ms tool-duration
                // bucket and the tok/s readout); an open completion menu stays
                // repaintable. The clock redraw is quantized to the 500ms phase
                // so a running-but-static turn paints at 2fps instead of the
                // 10fps ticker rate (bug.md R8b); stream growth arrives on the
                // bus lane and is not gated here.
                // Trim on a short fixed cadence, running or idle: the turn
                // churn otherwise leaves ~10–15MB of free spans resident.
                // Measured on a two-file turn: steady RSS 95MB -> ~83MB with
                // the same CPU budget (one syscall per interval, and freed
                // pages that are reused fault back from the zero page). Also
                // trim once at the running→settled edge; the previous
                // condition fired on every tick of a running turn, so a large
                // transcript paid a heap walk ten times a second.
                let running = core.model.running;
                if (was_running && !running)
                    || last_trim.elapsed() >= std::time::Duration::from_secs(2)
                {
                    trim_allocator();
                    last_trim = std::time::Instant::now();
                }
                was_running = running;
                if core.model.running
                    || core.model.compacting
                    || core.model.approval.is_some()
                    || core.model.completion.is_some()
                    || core.model.toast.is_some()
                    || core.model.active_job_count() > 0
                    || core.model.job_output.is_some()
                    || core.model.schedule_next_ms.is_some()
                {
                    let bucket = now_ms().div_euclid(500);
                    if core.model.completion.is_some() || last_clock_bucket != Some(bucket) {
                        last_clock_bucket = Some(bucket);
                        dirty = true;
                    }
                }
            }
            () = tokio::time::sleep_until(next_frame), if dirty => {}
            else => break,
        }
        // Coalesce the burst a select wake-up may have left queued: a
        // token stream costs one frame per budget, not one per chunk.
        while let Some(pop) = bus.try_pop() {
            let continue_folding = fold_bus_pop(&link, &mut core, pop, &mut deferred);
            dirty = true;
            if !continue_folding {
                break;
            }
        }
        while let Ok(ask) = ask_rx.try_recv() {
            if let Some(pending) = core.try_apply_ask(ask) {
                deferred.push(pending);
            }
            // An approval question is an interaction surface: paint it
            // immediately instead of waiting for the stream cadence.
            next_frame = tokio::time::Instant::now();
            dirty = true;
        }
        while let Ok(reply) = cmd_rx.try_recv() {
            next_frame = tokio::time::Instant::now();
            if let Some(line) = core.apply_command_reply(reply)
                && let Err(message) = submit_prompt(&link, &mut core.model, &line, true)
            {
                core.model.notice(message, Level::Error);
            }
            dirty = true;
        }
        while let Ok(report) = worker_rx.try_recv() {
            if report.session == session_id {
                apply_worker_reply(&mut core.model, report.reply);
                dirty = true;
            }
        }
        if worker_session != session_id
            && worker_tx
                .try_send(WorkerRequest::SetSession(session_id.clone()))
                .is_ok()
        {
            worker_session.clone_from(&session_id);
            last_changes_seq = None;
        }
        let worker_session_synced = worker_session == session_id;
        let current_follow = core
            .model
            .job_output
            .as_ref()
            .map(|preview| preview.id.clone());
        if active_follow != current_follow {
            if active_follow.is_some() && current_follow.is_none() {
                let _ = worker_tx.try_send(WorkerRequest::StopFollow);
            }
            active_follow = current_follow;
        }
        if worker_session_synced && core.schedule_refresh_pending {
            core.schedule_refresh_pending = false;
            let _ = worker_tx.try_send(WorkerRequest::RefreshSchedule);
        }
        if worker_session_synced {
            if core.changes_refresh_pending {
                core.changes_refresh_pending = false;
                if let Some(marker) = core.model.changes {
                    last_changes_seq = Some(marker.seq);
                    let _ = worker_tx.try_send(WorkerRequest::ChangesFor(marker.seq));
                } else {
                    last_changes_seq = None;
                }
            } else if let Some(marker) = core.model.changes {
                if last_changes_seq != Some(marker.seq) {
                    last_changes_seq = Some(marker.seq);
                    let _ = worker_tx.try_send(WorkerRequest::ChangesFor(marker.seq));
                }
            } else {
                last_changes_seq = None;
            }
        }
        if !dirty {
            continue;
        }
        // The frame budget: the sleep arm above wakes the loop when the
        // deadline passes; until then the events keep folding.
        if tokio::time::Instant::now() < next_frame {
            continue;
        }
        dirty = false;
        let draw_started = std::time::Instant::now();
        let drawn = (|| -> std::io::Result<()> {
            // The TUI renders to the stderr TTY handle (stdout stays data-only).
            // Bracket that same backend writer so the sync markers land on the
            // terminal and never contaminate the stdout stream.
            let running_phase = core.model.running;
            let progress_active = running_phase || core.model.compacting;
            let writer = terminal.backend_mut().writer_mut();
            writer.write_all(crate::sync_output::BEGIN)?;
            if running_phase != last_running_phase
                && let Some(sequence) =
                    crate::env::osc133_transition(last_running_phase, running_phase)
            {
                writer.write_all(sequence.as_bytes())?;
            }
            if progress_active != last_progress_active {
                writer.write_all(crate::env::progress_sequence(progress_active).as_bytes())?;
            }
            writer.flush()?;
            last_running_phase = running_phase;
            last_progress_active = progress_active;
            let draw_result = terminal
                .draw(|frame| ui::draw(frame, &mut core.model, &palette, color, now_ms()))
                .map(|_| ());
            // The frame positions the hardware cursor at the focused caret for
            // IME anchoring; keep it hidden when the visual is the fake block.
            let hide_result = if core.model.show_hardware_cursor {
                Ok(())
            } else {
                terminal.hide_cursor()
            };
            let writer = terminal.backend_mut().writer_mut();
            let end_result = writer
                .write_all(crate::sync_output::END)
                .and_then(|()| writer.flush());
            end_result?;
            draw_result?;
            hide_result
        })();
        drawn.map_err(|error| format!("draw failed: {error}"))?;
        // Keep the renderer's duty cycle bounded when a frame is expensive
        // (a huge uninterrupted markdown block, a wide terminal). Normal
        // frames stay at the 33ms budget; a frame costing N ms is followed
        // by at least 10N ms of quiet (<=10% duty), so the UI thread cannot
        // pin a core while the token stream is saturating the parser.
        let spacing = frame_spacing(draw_started.elapsed());
        next_frame = tokio::time::Instant::now() + spacing;
    }
    core.settle();
    worker_guard.stop_and_join();
    {
        let writer = terminal.backend_mut().writer_mut();
        let _ = writer.write_all(crate::env::progress_sequence(false).as_bytes());
        if last_running_phase {
            let _ = writer.write_all(crate::env::OSC133_READY.as_bytes());
        }
        let _ = writer.flush();
    }
    let transcript = match exit_transcript {
        ExitOutput::Transcript => core.model.plain_transcript(),
        ExitOutput::ResumeHint => {
            format!("\nResume this session with: fr tui --session-id {session_id}\n")
        }
        ExitOutput::None => String::new(),
    };
    Ok((exit_code, transcript))
}

/// Releases freed allocator pages back to the kernel (glibc).
///
/// The TUI's turn churn leaves free spans in the single arena; without an
/// explicit trim they stay resident until process exit. Called when a turn
/// settles and every 30s while idle, never on the per-frame path.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[expect(
    unsafe_code,
    reason = "glibc returns free heap pages only through malloc_trim; the call takes no pointers"
)]
fn trim_allocator() {
    // SAFETY: `malloc_trim` is a process-wide allocator maintenance call
    // with no pointer arguments; it is thread-safe.
    unsafe {
        libc::malloc_trim(0);
    }
}

/// Non-glibc targets have no trim knob.
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
const fn trim_allocator() {}

/// Maps one crossterm event to the UI loop's event, or `None` for events the
/// TUI does not consume.
fn map_poll_event(event: crossterm::event::Event) -> Option<UiEvent> {
    match event {
        crossterm::event::Event::Key(key) => Some(UiEvent::Key(key)),
        crossterm::event::Event::Paste(text) => Some(UiEvent::Paste(text)),
        crossterm::event::Event::Mouse(mouse) => Some(UiEvent::Mouse(mouse)),
        crossterm::event::Event::Resize(_, _) => Some(UiEvent::Resize),
        _ => None,
    }
}

/// The polling thread: crossterm events into the key channel.
fn poll_keys(tx: &Sender<UiEvent>, stop: &Arc<AtomicBool>) {
    // A full lane drops the newest synthetic event instead of blocking the
    // terminal poller; a closed lane means the UI loop is gone.
    let send = |event: UiEvent| !matches!(tx.try_send(event), Err(TrySendError::Closed(_)));
    while !stop.load(Ordering::SeqCst) {
        if matches!(crossterm::event::poll(TICK), Ok(true))
            && let Ok(event) = crossterm::event::read()
            && let Some(event) = map_poll_event(event)
            && !send(event)
        {
            return;
        }
    }
}

/// Writes the session's canonical JSONL log and every referenced
/// attachment under one export directory (`/export`).
///
/// The entry layout mirrors the dsh archive exactly: the root log at
/// `session.v4.jsonl`, each subagent descendant at
/// `subagents/<id>/session.v4.jsonl`, each referenced image at
/// `media/<attachmentId>.<ext>`, and each referenced file at
/// `files/<prefix>/<digest>/<name>`. The split between this orchestration
/// and [`crate::export`] is deliberate: the path derivations and the
/// reference walk are pure and tested there, while the service calls stay
/// here beside the other wire arms.
///
/// Log text comes from the persistence owner's `PERSISTED_EXPORT_TEXT`
/// selector, which rebuilds the physical header line through the writer's
/// own `to_header_line` (the `type` discriminant, the constant format
/// version, and the `delegationDepth ?? 0` default) before appending one
/// line per committed event. This plugin cannot link `fr-session` (two
/// plugin rlibs collide on `DOUGONG_PLUGIN_EXPORTS`), so the canonical
/// rules live in their one owner and cross the wire as finished text.
///
/// The destination is the OS temp directory, named for the session. The
/// directory segment is sanitized the way the dsh archive sanitizes session
/// ids, so a host-minted id can never shape a path outside the temp
/// directory. A backend that cannot read the root log (a corrupt artifact,
/// or no persistence at all) reports the refusal instead of leaving a
/// partial tree; a descendant or attachment that cannot be read aborts the
/// export the same way, because a silent hole in an archive is worse than a
/// refusal.
fn export_session(link: &HostLink, model: &Model) -> (String, bool) {
    let root_text = match read_exported_log(link, &model.session_id) {
        Ok(Some(text)) => text,
        Ok(None) => {
            return (
                format!(
                    "Export failed: session \"{}\" has no readable log.",
                    model.session_id
                ),
                false,
            );
        }
        Err(message) => return (format!("Export failed: {message}"), false),
    };
    let root = std::env::temp_dir().join(format!(
        "fr-session-{}",
        crate::export::export_path_segment(&model.session_id)
    ));
    if let Err(error) = std::fs::remove_dir_all(&root)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        return (
            format!("Export failed: cannot clear {}: {error}", root.display()),
            false,
        );
    }
    let mut collected = crate::export::CollectedAttachments::default();
    crate::export::collect_attachments(&root_text, &mut collected);
    if let Err(message) =
        write_export_file(&root.join(crate::export::SESSION_LOG_FILENAME), &root_text)
    {
        return (format!("Export failed: {message}"), false);
    }
    let mut written = 1_usize;
    for ancestor in descendant_ids(link, &model.session_id) {
        let text = match read_exported_log(link, &ancestor) {
            Ok(Some(text)) => text,
            Ok(None) => {
                return (
                    format!("Export failed: subagent \"{ancestor}\" has no readable log."),
                    false,
                );
            }
            Err(message) => return (format!("Export failed: {message}"), false),
        };
        crate::export::collect_attachments(&text, &mut collected);
        let path = root
            .join(crate::export::SUBAGENTS_DIR)
            .join(crate::export::export_path_segment(&ancestor))
            .join(crate::export::SESSION_LOG_FILENAME);
        if let Err(message) = write_export_file(&path, &text) {
            return (format!("Export failed: {message}"), false);
        }
        written += 1;
    }
    let mut media = 0_usize;
    for reference in collected.images.values() {
        let Some(path) = read_exported_image(link, reference) else {
            return (
                format!(
                    "Export failed: image {} could not be read.",
                    reference.attachment_id
                ),
                false,
            );
        };
        let target = root.join(crate::export::media_entry_path(reference));
        if let Err(message) = write_export_bytes(&target, &path) {
            return (format!("Export failed: {message}"), false);
        }
        media += 1;
    }
    let mut files = 0_usize;
    for reference in collected.files.values() {
        let Some(bytes) = read_exported_file(link, reference) else {
            return (
                format!(
                    "Export failed: file {} could not be read.",
                    reference.attachment_id
                ),
                false,
            );
        };
        let target = root.join(crate::export::file_entry_path(reference));
        if let Err(message) = write_export_bytes(&target, &bytes) {
            return (format!("Export failed: {message}"), false);
        }
        files += 1;
    }
    (
        format!(
            "Session exported to {} ({} log(s), {media} image(s), {files} file(s)).",
            root.display(),
            written
        ),
        true,
    )
}

/// Reads one session's canonical export text through the persistence
/// owner (`None` for an absent session, an error for a refused read).
fn read_exported_log(link: &HostLink, id: &str) -> Result<Option<String>, String> {
    let payload = json!({ "id": id });
    let bytes =
        serde_json::to_vec(&payload).map_err(|error| format!("request encode failed: {error}"))?;
    let reply = link.require(
        fr_wire::services::session_persistence::SERVICE_NAME,
        fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
        &bytes,
    )?;
    let value = serde_json::from_slice::<Value>(&reply)
        .map_err(|error| format!("read reply decode failed: {error}"))?;
    Ok(value.get("text").and_then(Value::as_str).map(str::to_owned))
}

/// Enumerates every descendant session id in lineage order (the dsh
/// `traceSession` descendants walk, flattened).
///
/// The catalog's `list_descendants` answers flat rows carrying `id` and
/// `depth`; the rows are already in depth-first pre-order, so the order is
/// kept as answered. A refused catalog query yields no descendants rather
/// than failing the root export: the root log is still the operator's
/// primary artifact, and an architecture without a subagent service simply
/// has no lineage to walk.
fn descendant_ids(link: &HostLink, root_id: &str) -> Vec<String> {
    let payload = json!({ "rootSessionId": root_id });
    let Ok(bytes) = serde_json::to_vec(&payload) else {
        return Vec::new();
    };
    let Ok(reply) = link.require(
        fr_wire::services::subagents::SERVICE_NAME,
        fr_wire::services::subagents::METHOD_LIST_DESCENDANTS,
        &bytes,
    ) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_slice::<Value>(&reply) else {
        return Vec::new();
    };
    let Some(entries) = value.get("entries").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut seen = std::collections::BTreeSet::new();
    entries
        .iter()
        .filter(|entry| entry.get("kind").and_then(Value::as_str) == Some("child"))
        .filter_map(|entry| entry.get("id").and_then(Value::as_str))
        .filter(|id| *id != root_id)
        .filter(|id| seen.insert((*id).to_owned()))
        .map(str::to_owned)
        .collect()
}

/// Reads one stored image and answers its bytes, or `None` on any refusal.
fn read_exported_image(
    link: &HostLink,
    reference: &fr_wire::ImageAttachmentRef,
) -> Option<Vec<u8>> {
    let payload = json!({ "ref": reference });
    let bytes = serde_json::to_vec(&payload).ok()?;
    let reply = link
        .require(
            fr_wire::services::attachments::SERVICE_NAME,
            fr_wire::services::attachments::METHOD_READ_IMAGE,
            &bytes,
        )
        .ok()?;
    let value = serde_json::from_slice::<Value>(&reply).ok()?;
    fr_wire::base64::decode_base64(value.get("data")?.as_str()?).ok()
}

/// Reads one stored file and answers its bytes, or `None` on any refusal
/// (a missing or digest-mismatched object never exports forged bytes).
fn read_exported_file(link: &HostLink, reference: &fr_wire::FileAttachmentRef) -> Option<Vec<u8>> {
    let payload = json!({ "ref": reference });
    let bytes = serde_json::to_vec(&payload).ok()?;
    let reply = link
        .require(
            fr_wire::services::attachments::SERVICE_NAME,
            fr_wire::services::attachments::METHOD_READ_FILE,
            &bytes,
        )
        .ok()?;
    let value = serde_json::from_slice::<Value>(&reply).ok()?;
    fr_wire::base64::decode_base64(value.get("data")?.as_str()?).ok()
}

/// Creates the parent directories and writes one export entry.
fn write_export_file(path: &std::path::Path, text: &str) -> Result<(), String> {
    write_export_bytes(path, text.as_bytes())
}

/// Creates the parent directories and writes one export entry's bytes.
fn write_export_bytes(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && let Err(error) = std::fs::create_dir_all(parent)
    {
        return Err(format!("cannot create {}: {error}", parent.display()));
    }
    std::fs::write(path, bytes).map_err(|error| format!("cannot write {}: {error}", path.display()))
}

/// Replaces the live session with a fresh one (`/clear`).
///
/// The old session stays on disk and keeps its projection; only this view
/// moves to a new conversation. The model is rebuilt from scratch so the
/// timeline, completion state, and in-flight flags cannot leak across the
/// boundary, and `session_id` is updated in place for the loop's later
/// submissions and cancels.
fn clear_session(
    link: &HostLink,
    model: &mut Model,
    cwd: &str,
    provider: Option<&str>,
    model_name: Option<&str>,
    effort: Option<&str>,
    session_id: &mut String,
) -> Result<(), String> {
    let fresh = format!("session-{}", uuid::Uuid::new_v4());
    // The default Agent preset, exactly as the initial create resolves it:
    // `/clear` starts the same kind of session the boot session is, so it
    // must not silently drop to plain native. A resolve refusal leaves it
    // plain native with the same stderr diagnostic.
    let agent_preset = resolve_default_agent_preset(link);
    if agent_preset.is_none() {
        let _ =
            writeln_stderr("fr: tui: no agent preset resolved; creating the session plain native");
    }
    create_session_with_preset(
        link,
        &fresh,
        cwd,
        provider,
        model_name,
        effort,
        agent_preset.as_deref(),
    )?;
    let previous = std::mem::take(session_id);
    let show_reasoning = model.show_reasoning;
    let keybindings = model.keybindings.clone();
    let git_branch = model.git_branch.clone();
    *model = Model::new(&fresh, cwd);
    model.show_reasoning = show_reasoning;
    model.keybindings = keybindings;
    model.git_branch = git_branch;
    model.provider = provider.map(str::to_owned);
    model.model = model_name.map(str::to_owned);
    model.reasoning_effort = effort.map(str::to_owned);
    crate::history::attach(model);
    crate::backfill::resolve_route_info(link, model);
    model.agent_preset = agent_preset;
    *session_id = fresh;
    dispose_abandoned_session(link, &previous);
    Ok(())
}

/// Releases an abandoned session's in-memory scope (the dsh
/// `detachSession` tail): the agent realm's driver first, then the
/// session-store handle. The log file stays on disk; a later resume
/// re-reads it. Best-effort by contract — a refused dispose must not
/// block the fresh session the operator just created.
fn dispose_abandoned_session(link: &HostLink, id: &str) {
    let payload = serde_json::json!({ "sessionId": id });
    if let Ok(bytes) = serde_json::to_vec(&payload) {
        let _ = link.require(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_DISPOSE,
            &bytes,
        );
    }
    let payload = serde_json::json!({ "id": id });
    if let Ok(bytes) = serde_json::to_vec(&payload) {
        let _ = link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_DISPOSE,
            &bytes,
        );
    }
}

/// Builds the user-message content blocks for one submission: the raw text,
/// then one `file` block per resolvable `@path` mention.
///
/// The mention grammar lives in [`crate::complete`] so the completion menu and
/// the submit face read one spelling. A mention whose file does not exist (or
/// resolves outside the workspace root, or cannot be read) contributes no
/// block: the operator sees the literal text they typed, exactly as before the
/// mention existed, rather than an error for prose that merely started with
/// `@`.
fn user_content_blocks(link: &HostLink, cwd: &str, text: &str) -> Vec<serde_json::Value> {
    let mut blocks = vec![json!({ "type": "text", "text": text })];
    for mention in crate::complete::mentions_in(text) {
        let Some(path) = resolve_mention_path(cwd, &mention.path) else {
            continue;
        };
        let Ok(data) = std::fs::read(&path) else {
            continue;
        };
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        // A raster mention goes through the image admission pipeline (the
        // dsh `saveImage`), so the model receives an `image` block with the
        // normalized dimensions. A refused image falls back to the verbatim
        // file block (the model can still read the path through a tool).
        if let Some(media_type) = image_media_type(&path) {
            let payload = json!({
                "data": fr_wire::base64::encode_base64(&data),
                "mediaType": media_type,
                "name": name,
            });
            if let Ok(bytes) = serde_json::to_vec(&payload)
                && let Ok(reply) = link.require(
                    fr_wire::services::attachments::SERVICE_NAME,
                    fr_wire::services::attachments::METHOD_SAVE_IMAGE,
                    &bytes,
                )
                && let Ok(reference) = serde_json::from_slice::<serde_json::Value>(&reply)
                && reference.get("attachmentId").is_some()
            {
                blocks.push(json!({ "type": "image", "attachment": reference }));
                continue;
            }
        }
        let payload = json!({
            "data": fr_wire::base64::encode_base64(&data),
            "name": name,
        });
        let Ok(bytes) = serde_json::to_vec(&payload) else {
            continue;
        };
        let Ok(reply) = link.require(
            fr_wire::services::attachments::SERVICE_NAME,
            fr_wire::services::attachments::METHOD_SAVE_FILE,
            &bytes,
        ) else {
            continue;
        };
        // The service answers either the reference or its error document; a
        // refusal keeps the turn without that block (the same quiet arm).
        if let Ok(reference) = serde_json::from_slice::<serde_json::Value>(&reply)
            && reference.get("attachmentId").is_some()
        {
            blocks.push(json!({ "type": "file", "attachment": reference }));
        }
    }
    // `@session:<id>` references ride one additive text block each: the
    // referenced conversation's tail, bounded, so the request stays small.
    for id in session_references(text) {
        if let Some(reference) = session_reference_text(link, &id) {
            blocks.push(json!({ "type": "text", "text": reference }));
        }
    }
    blocks
}

/// The media type of one raster file by extension (the admission pipeline
/// verifies the actual bytes; this only picks the service arm).
fn image_media_type(path: &std::path::Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        _ => None,
    }
}

/// The `@session:<id>` ids named in one prompt (deduplicated, in first
/// appearance order).
fn session_references(text: &str) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for token in text.split_whitespace() {
        let Some(id) = token.strip_prefix("@session:") else {
            continue;
        };
        let id: String = id
            .chars()
            .take_while(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
            .collect();
        if !id.is_empty() && !ids.iter().any(|seen| seen == &id) {
            ids.push(id);
        }
    }
    ids
}

/// Renders one referenced session's bounded tail as an additive text block
/// body (the dsh `SessionReferenceResolver` context projection; fr carries
/// the last message texts, never the whole log).
fn session_reference_text(link: &HostLink, id: &str) -> Option<String> {
    use fr_wire::event::SessionEvent;
    let observed = observe_session_via_persistence(link, id).ok()?;
    let header = observed.header.filter(|header| !header.is_null())?;
    let cwd = header
        .get("cwd")
        .and_then(Value::as_str)
        .unwrap_or("(unknown)");
    let mut lines: Vec<String> = Vec::new();
    for event in observed.events {
        let Ok(event) = serde_json::from_value::<SessionEvent>(event) else {
            continue;
        };
        let (role, message) = match &event.data {
            SessionEventData::UserMessage(message) => ("user", message),
            SessionEventData::AssistantMessage(data) => ("assistant", &data.message),
            _ => continue,
        };
        let text = crate::model::message_text(message);
        if text.is_empty() {
            continue;
        }
        let mut entry = format!("{role}: {}", text.replace('\n', " "));
        if entry.chars().count() > 400 {
            entry = entry.chars().take(400).collect::<String>() + "…";
        }
        lines.push(entry);
    }
    if lines.is_empty() {
        return None;
    }
    let start = lines.len().saturating_sub(12);
    let mut lines = lines.split_off(start);
    // The byte cap keeps one reference from crowding out the prompt.
    while lines.iter().map(String::len).sum::<usize>() > 4_000 {
        lines.remove(0);
    }
    let cwd = cwd.replace('"', "'");
    Some(format!(
        "<session_reference id=\"{id}\" cwd=\"{cwd}\">\n{}\n</session_reference>",
        lines.join("\n")
    ))
}

/// Resolves one `@` mention path against the session directory.
///
/// Absolute mention paths are taken as written; relative ones join the cwd.
/// The result must name an existing regular file, so a directory mention
/// (which the menu offers with a trailing `/`) contributes nothing until the
/// operator drills into a file.
fn resolve_mention_path(cwd: &str, mention: &str) -> Option<std::path::PathBuf> {
    if mention.is_empty() {
        return None;
    }
    let path = std::path::Path::new(mention);
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::path::Path::new(cwd).join(path)
    };
    joined.is_file().then_some(joined)
}

/// Submits one prompt: idle follows up, running steers (the dsh semantics).
fn submit_prompt(
    link: &HostLink,
    model: &mut Model,
    text: &str,
    clear: bool,
) -> Result<(), String> {
    let mode = if model.running {
        QueueMode::Steer
    } else {
        QueueMode::FollowUp
    };
    submit_prompt_mode(link, model, text, clear, mode)
}

/// Submits one prompt with an explicit queue mode (Alt+Enter while running
/// sends a `FollowUp` even though the default Enter path uses `Steer`).
fn submit_prompt_mode(
    link: &HostLink,
    model: &mut Model,
    text: &str,
    clear: bool,
    mode: QueueMode,
) -> Result<(), String> {
    if text.trim().is_empty() {
        return Ok(());
    }
    let method = match mode {
        QueueMode::Steer => fr_wire::services::agent::METHOD_STEER,
        QueueMode::FollowUp => fr_wire::services::agent::METHOD_FOLLOWUP,
    };
    // The inbox splice validation requires a stable message id; the
    // preview row carries the same id so the durable splices and the
    // admission event can retire it.
    let id = uuid::Uuid::new_v4().to_string();
    let content = user_content_blocks(link, &model.cwd, text);
    let payload = json!({
        "sessionId": model.session_id,
        "message": {
            "role": "user",
            "id": &id,
            "content": content,
            "source": { "kind": "user" },
        },
    });
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    link.require(fr_wire::services::agent::SERVICE_NAME, method, &bytes)?;
    model.enqueue_with_mode(&id, text, mode);
    model.push_history(text.to_owned());
    model.history_cursor = None;
    if clear {
        model.clear_input();
    }
    Ok(())
}

/// Executes one command through the command service.
fn execute_command(link: &HostLink, session: &str, raw_input: &str) -> Result<Value, String> {
    let payload = json!({ "agent": session, "rawInput": raw_input });
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    let reply = link.require(
        fr_wire::services::commands::SERVICE_NAME,
        fr_wire::services::commands::METHOD_EXECUTE,
        &bytes,
    )?;
    serde_json::from_slice(&reply).map_err(|error| error.to_string())
}

/// Restores queued text to the editor and then cancels the running turn.
/// The restore completes (or records its warning) before `CANCEL` is sent, so
/// the queued text survives `Operation aborted` and is never auto-resent.
fn interrupt_turn(link: &HostLink, model: &mut Model, session: &str) -> Option<(String, Level)> {
    let (message, level, keep_inbox) = restore_queue(link, model);
    let cancel = cancel_turn(link, session, keep_inbox);
    match (message.starts_with("No queued"), cancel) {
        (true, Ok(())) => None,
        (true, Err(error)) => Some((format!("Cancel failed: {error}"), Level::Error)),
        (false, Ok(())) => Some((message, level)),
        (false, Err(error)) => Some((format!("{message}; cancel failed: {error}"), Level::Error)),
    }
}

/// Applies and persists one TUI presentation mode, switching the terminal's
/// alternate screen and mouse capture when the mode changes.
fn apply_tui_mode<W: std::io::Write>(
    link: &HostLink,
    model: &mut Model,
    mode: &str,
    alternate_screen: &mut bool,
    writer: &mut W,
    guard: Option<&mut TerminalGuard<env::CrosstermControl>>,
) -> Result<(), String> {
    let want_fullscreen = match mode {
        "fullscreen" => true,
        "regular" => false,
        other => {
            return Err(format!(
                "unknown TUI mode \"{other}\"; expected fullscreen|regular"
            ));
        }
    };
    if want_fullscreen != *alternate_screen {
        if let Some(guard) = guard {
            guard
                .set_alternate_screen(want_fullscreen)
                .and_then(|()| guard.set_mouse_capture(want_fullscreen))
                .map_err(|error| error.to_string())?;
        } else if want_fullscreen {
            crossterm::execute!(
                writer,
                crossterm::terminal::EnterAlternateScreen,
                crossterm::event::EnableMouseCapture
            )
            .map_err(|error| error.to_string())?;
        } else {
            crossterm::execute!(
                writer,
                crossterm::terminal::LeaveAlternateScreen,
                crossterm::event::DisableMouseCapture
            )
            .map_err(|error| error.to_string())?;
        }
        writer
            .write_all(b"\x1b[2J\x1b[H")
            .and_then(|()| writer.flush())
            .map_err(|error| error.to_string())?;
        *alternate_screen = want_fullscreen;
    }
    let applied = model
        .apply_setting("tui-mode", &json!(mode))
        .ok_or_else(|| format!("unknown TUI mode \"{mode}\""))?;
    if let Err(message) = persist_tui_setting(link, "tui-mode", &applied) {
        model.notice(
            format!("TUI mode applied for this session, but saving failed: {message}"),
            Level::Warn,
        );
    }
    model.notice(format!("TUI mode: {}", model.tui_mode), Level::Info);
    Ok(())
}

/// Persists one TUI setting into the `tui-entry` settings namespace.
fn persist_tui_setting(link: &HostLink, key: &str, value: &Value) -> Result<(), String> {
    use fr_wire::services::settings;
    let request = json!({
        "ns": "tui-entry",
        "ops": [{ "op": "set", "path": [key], "value": value }],
    });
    let bytes = serde_json::to_vec(&request).map_err(|error| error.to_string())?;
    link.require(settings::SERVICE_NAME, settings::METHOD_MUTATE, &bytes)
        .map(|_| ())
}

/// Suspends the process on SIGTSTP after restoring the terminal, then
/// re-enters the TUI modes when the process resumes.
fn suspend_terminal<W: std::io::Write>(out: &mut W, alternate_screen: bool) {
    use crossterm::event::{
        DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    };
    use crossterm::terminal::{
        EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
    };
    let _ = disable_raw_mode();
    if alternate_screen {
        let _ = crossterm::execute!(
            out,
            LeaveAlternateScreen,
            DisableBracketedPaste,
            DisableMouseCapture
        );
    } else {
        let _ = crossterm::execute!(out, DisableBracketedPaste);
    }
    // SAFETY: SIGTSTP is a POSIX constant; raising it suspends this process
    // and returns only after SIGCONT.
    unsafe {
        libc::raise(libc::SIGTSTP);
    }
    if alternate_screen {
        let _ = crossterm::execute!(
            out,
            EnterAlternateScreen,
            EnableBracketedPaste,
            EnableMouseCapture
        );
    } else {
        let _ = crossterm::execute!(out, EnableBracketedPaste);
    }
    let _ = enable_raw_mode();
}

/// Requests one turn cancellation. `keepInbox: false` is explicit: the abort
/// path restores queued text to the editor first and then lets the host clear
/// anything left in the durable inbox so nothing is auto-delivered twice.
fn cancel_turn(link: &HostLink, session: &str, keep_inbox: bool) -> Result<(), String> {
    let payload = json!({
        "sessionId": session,
        "cause": { "kind": "user" },
        "keepInbox": keep_inbox,
    });
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    link.require(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_CANCEL,
        &bytes,
    )
    .map(|_| ())
}

/// Cycles the permission preset in the catalog's declaration order (the
/// dsh `permissionPresets.catalog` read; the built-in three are the
/// fallback when the face is absent).
fn cycle_preset(link: &HostLink, model: &mut Model, session: &str) -> Option<String> {
    let catalog = permission_catalog(link);
    let fallback = [
        "read-only".to_owned(),
        "workspace-write".to_owned(),
        "danger-full-access".to_owned(),
    ];
    let presets: &[String] = if catalog.is_empty() {
        &fallback
    } else {
        &catalog
    };
    let current = presets
        .iter()
        .position(|preset| preset == &model.preset)
        .unwrap_or_else(|| presets.len().saturating_sub(1));
    let next = presets[(current + 1) % presets.len()].as_str();
    let payload = json!({ "agent": session, "rawInput": next });
    let bytes = serde_json::to_vec(&payload).ok()?;
    let reply = link
        .require(
            fr_wire::services::permission_presets::SERVICE_NAME,
            fr_wire::services::permission_presets::METHOD_COMMAND,
            &bytes,
        )
        .ok()?;
    let value: Value = serde_json::from_slice(&reply).ok()?;
    let success = value.get("kind").and_then(Value::as_str) == Some("success");
    if success {
        next.clone_into(&mut model.preset);
    }
    success.then(|| next.to_owned())
}

/// The permission preset values from the catalog face (empty when the
/// service is absent or declares no options).
fn permission_catalog(link: &HostLink) -> Vec<String> {
    use fr_wire::services::permission_presets;
    let Ok(reply) = link.require(
        permission_presets::SERVICE_NAME,
        permission_presets::METHOD_CATALOG,
        b"{}",
    ) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_slice::<Value>(&reply) else {
        return Vec::new();
    };
    value
        .get("options")
        .and_then(Value::as_array)
        .map(|options| {
            options
                .iter()
                .filter_map(|option| option.get("value").and_then(Value::as_str))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Resolves the approval's command/operation text from the folded tool
/// card; `None` means the card has not arrived yet.
fn resolve_command_card(model: &Model, call_id: Option<&str>) -> Option<String> {
    let call_id = call_id?;
    for block in model.blocks.iter().rev() {
        if let Block::Tool(card) = block
            && card.call_id == call_id
        {
            let parsed: Value = serde_json::from_str(&card.arguments).unwrap_or(Value::Null);
            for key in ["command", "file_path", "path"] {
                if let Some(text) = parsed.get(key).and_then(Value::as_str) {
                    return Some(text.trim().to_owned());
                }
            }
            return Some(card.name.clone());
        }
    }
    None
}

/// Whether the session allowlist covers one command text.
fn allowlist_hit(model: &Model, command: &str) -> bool {
    model.allow_session.iter().any(|entry| {
        command == entry
            || (command.starts_with(entry.as_str())
                && command.as_bytes().get(entry.len()) == Some(&b' '))
    })
}

#[cfg(test)]
mod test_support;

#[cfg(test)]
mod tests_lifecycle;

#[cfg(test)]
mod tests_interactions;

#[cfg(test)]
mod tests_presets;

#[cfg(test)]
mod tests_completion;

#[cfg(test)]
mod tests_queue;

#[cfg(test)]
mod tests_panels;

#[cfg(test)]
mod tests_rendering;
