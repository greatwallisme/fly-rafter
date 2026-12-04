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
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use serde_json::{Value, json};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::bus::{BoundedQueue, Pop};

use crate::complete::{
    CompletionItem, MAX_FILE_CANDIDATES, fuzzy_score, is_excluded_directory, rank_files,
    score_candidate, visible_for_global_query,
};
use crate::details::{LocalEffect, settle_command_line_with_presets};
use crate::env::{self, ColorMode, Mode, TermContext, TerminalGuard};
use crate::keys::{ApprovalChoice, KeyAction, handle_key, handle_paste};
use crate::model::{
    ApprovalDialog, Block, CompletionKind, CompletionQuery, Level, Model, QuestionDialog,
    QuestionOptionView, QuestionView,
};
use crate::theme::Palette;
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

/// The frame budget: a burst of bus events (a token stream arrives as
/// one event per chunk) coalesces into at most one draw per budget, so
/// the terminal work tracks wall time instead of chunk count. Streaming
/// repaints ride the same 100ms cadence as the idle ticker (the shadow
/// contract 176 `MarkDirty` discipline); keystrokes, asks, and command
/// replies reset the deadline to paint immediately (`DrawNow`).
const FRAME: Duration = Duration::from_millis(100);

/// The minimum quiet time after a frame, as a multiple of the frame's own
/// render cost. A normal frame is governed by [`FRAME`]; an expensive one
/// (a huge markdown block) yields a duty cycle at or below 6.7%, so
/// token-stream rendering cannot pin a core.
fn frame_spacing(draw_cost: Duration) -> Duration {
    FRAME.max(draw_cost.saturating_mul(15))
}

/// The idle double-Ctrl+C window (PRD 18.2: three seconds).
const EXIT_WINDOW_MS: i64 = 3000;

const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-tui\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"tui-startup\",\"tui-interaction\"],\"inject\":[\"agent\",\
     \"session-persistence\",\"session-query\",\"session-projections\",\"subagents\",\
     \"approval\",\"user-questions\",\"permission-presets\",\"commands\",\"attachments\",\
     \"session-title\",\"llm\",\"skills\",\"agent-default-model\",\"agentPresets\"],\
     \"listen\":{\"agent/status\":1,\"agent/error\":2,\"agent/assistant-stream\":3,\
     \"session/event\":4,\"session/created\":5,\"commands/change\":6,\
     \"command/executed\":7,\
     \"subagent/start\":9,\"subagent/end\":10}}"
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

/// The shell state.
pub struct ShellState {
    link: HostLink,
    facts: Mutex<Option<Value>>,
    /// The reasoning-display gate resolved from the activation config
    /// (`show-reasoning`, default true; read once by `adopt`).
    show_reasoning: Mutex<bool>,
    bus: Arc<BoundedQueue<BusEvent>>,
    ask_tx: UnboundedSender<Ask>,
    ask_rx: Mutex<Option<UnboundedReceiver<Ask>>>,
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
        let (ask_tx, ask_rx) = unbounded_channel();
        Self {
            link,
            facts: Mutex::new(None),
            show_reasoning: Mutex::new(true),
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
        let spawned = std::thread::Builder::new()
            .name("fr-tui:ui".to_owned())
            .spawn(move || run_ui(link, &facts, &bus, ask_rx, &stop, show_reasoning));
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
fn writeln_stderr(message: &str) -> std::io::Result<()> {
    let mut stderr = std::io::stderr().lock();
    writeln!(stderr, "{message}")
}

// Host response from a `std::io::Write`-based log line; the code-quality hook
// flags print macros, so the shell uses the explicit writer above.

/// The bus queue's bound: enough to ride out a slow frame without letting a
/// stalled UI thread grow memory without limit.
const BUS_CAPACITY: usize = 256;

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
        Pop::Event(event) => core.apply_bus(event),
        Pop::Lagged => core.resync_from_log(link),
        Pop::Closed => return false,
    }
    let pending = std::mem::take(deferred);
    *deferred = pending
        .into_iter()
        .filter_map(|ask| core.try_apply_ask(ask))
        .collect();
    true
}

/// Decodes one bus event payload.
fn decode_event(event: u32, payload: &[u8]) -> Option<BusEvent> {
    let value: Value = serde_json::from_slice(payload).ok()?;
    match event {
        1 => Some(BusEvent::Status {
            session_id: value.get("sessionId")?.as_str()?.to_owned(),
            status: value.get("status")?.as_str()?.to_owned(),
        }),
        2 => Some(BusEvent::Error {
            session_id: value.get("sessionId")?.as_str()?.to_owned(),
            message: value
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("agent boundary failure")
                .to_owned(),
        }),
        3 => {
            let frames = serde_json::from_value::<
                Vec<fr_agent_loop::assistant_stream::AssistantStreamFrame>,
            >(value.get("frames")?.clone())
            .ok()?;
            Some(BusEvent::Frames {
                session_id: value.get("sessionId")?.as_str()?.to_owned(),
                frames: Box::new(frames),
            })
        }
        4 => Some(BusEvent::SessionEvent {
            session_id: value.get("sessionId")?.as_str()?.to_owned(),
            event: serde_json::from_value(value.get("event")?.clone()).ok()?,
        }),
        6 => Some(BusEvent::CommandsChanged),
        7 => Some(BusEvent::CommandExecuted {
            session_id: value.get("sessionId")?.as_str()?.to_owned(),
            name: value.get("name")?.as_str()?.to_owned(),
            result: value.get("result")?.clone(),
        }),
        9 => Some(BusEvent::SubagentStart(value)),
        10 => Some(BusEvent::SubagentEnd(value)),
        _ => None,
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
            if state.ask_tx.send(Ask { kind, reply: tx }).is_err() {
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
            if state.ask_tx.send(Ask { kind, reply: tx }).is_err() {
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
        if let Ok(value) = serde_json::from_slice::<Value>(bytes)
            && let Ok(mut slot) = state.show_reasoning.lock()
        {
            let section = if value.get("app").is_some() {
                value
                    .get("entryConfig")
                    .filter(|section| !section.is_null())
            } else {
                Some(&value)
            };
            *slot = resolve_show_reasoning(section);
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

/// Runs the UI thread: session setup, terminal guard, and the select loop.
#[expect(
    clippy::similar_names,
    reason = "argv/args are the conventional CLI terms"
)]
#[expect(
    clippy::too_many_lines,
    reason = "the entry setup is one ordered boot sequence (args, session, terminal, loop)"
)]
fn run_ui(
    link: HostLink,
    facts: &Value,
    bus: &BoundedQueue<BusEvent>,
    mut ask_rx: UnboundedReceiver<Ask>,
    stop: &Arc<AtomicBool>,
    show_reasoning: bool,
) {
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
    let args = match parse_args(&argv) {
        Ok(args) => args,
        Err(message) => {
            let _ = writeln_stderr(&format!("fr: {message}"));
            let _ = writeln_stderr(USAGE);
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
    let context = TermContext::detect();
    if context.mode() != Mode::Tui {
        let _ = writeln_stderr("fr: tui requires an interactive terminal");
        link.emit("tui/exit", &json!({ "code": 1 }).to_string());
        return;
    }
    // Terminal ownership: the render handles are dups of the original
    // stderr captured before the diagnostics redirect. From the redirect
    // on, every process stderr writer — every plugin warn sink included —
    // lands in the per-boot diagnostics log and the alternate screen never
    // sees a foreign byte.
    let dup = |link: &HostLink| -> Option<std::fs::File> {
        match crate::diagnostics::dup_stderr_handle() {
            Ok(handle) => Some(handle),
            Err(error) => {
                let _ = writeln_stderr(&format!("fr: cannot capture the tty: {error}"));
                link.emit("tui/exit", &json!({ "code": 1 }).to_string());
                None
            }
        }
    };
    let Some(control_render) = dup(&link) else {
        return;
    };
    let Some(mut probe_render) = dup(&link) else {
        return;
    };
    let Some(notice) = dup(&link) else {
        return;
    };
    let Some(render) = dup(&link) else {
        return;
    };
    let diagnostics = crate::diagnostics::redirect_diagnostics_to_log();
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
                    let _ = writeln_stderr(&format!("fr: {message}"));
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
                let _ = writeln_stderr(&format!("fr: {message}"));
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
            let _ = writeln_stderr(&format!("fr: cannot build the tui runtime: {error}"));
            link.emit("tui/exit", &json!({ "code": 1 }).to_string());
            return;
        }
    };
    let palette = Palette::default();
    let color = context.color_mode();
    let mut guard = match TerminalGuard::enter(
        env::CrosstermControl::new(control_render),
        context.use_alternate_screen(),
        context.use_bracketed_paste(),
        false,
        true,
    ) {
        Ok(guard) => guard,
        Err(error) => {
            let _ = writeln_stderr(&format!("fr: cannot enter the terminal modes: {error}"));
            link.emit("tui/exit", &json!({ "code": 1 }).to_string());
            return;
        }
    };
    // The kitty CSI-u probe runs in raw mode before the crossterm reader
    // starts; a failed negotiation keeps the legacy key encoding.
    if env::keyboard_probe_applicable(context.stdin_tty, context.stdout_tty)
        && runtime.block_on(env::probe_keyboard_enhancement(&mut probe_render))
    {
        let _ignored = guard.enable_keyboard_enhancement();
    }
    let backend = ratatui::backend::CrosstermBackend::new(render);
    let mut terminal = match ratatui::Terminal::new(backend) {
        Ok(terminal) => terminal,
        Err(error) => {
            let _ = writeln_stderr(&format!("fr: cannot create the terminal: {error}"));
            link.emit("tui/exit", &json!({ "code": 1 }).to_string());
            return;
        }
    };
    let (key_tx, mut key_rx) = unbounded_channel::<UiEvent>();
    let poll_stop = Arc::clone(stop);
    let poller = match std::thread::Builder::new()
        .name("fr-tui:poll".to_owned())
        .spawn(move || poll_keys(&key_tx, &poll_stop))
    {
        Ok(poller) => poller,
        Err(error) => {
            let _ = writeln_stderr(&format!("fr: cannot spawn the key reader: {error}"));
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
        Arc::clone(stop),
        palette,
        color,
        host_preset_lister(link),
    ));
    stop.store(true, Ordering::SeqCst);
    let _ = poller.join();
    let _ = guard.restore();
    // Surface the diagnostics log when it captured anything, so the
    // rerouted warnings stay discoverable after the session.
    if let Some(path) = &diagnostics {
        let size = std::fs::metadata(path).map_or(0, |meta| meta.len());
        if size > 0 {
            let mut notice = notice;
            let _ = writeln!(notice, "fr: tui diagnostics: {}", path.display());
        }
    }
    let code = match result {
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
    let observe = json!({ "id": session_id });
    let observe_bytes = serde_json::to_vec(&observe).map_err(|error| error.to_string())?;
    let reply = link.require(
        fr_wire::services::session_query::SERVICE_NAME,
        fr_wire::services::session_query::METHOD_OBSERVE,
        &observe_bytes,
    )?;
    let value: Value = serde_json::from_slice(&reply).map_err(|error| error.to_string())?;
    let Some(header) = value.get("header").filter(|header| !header.is_null()) else {
        return Err(format!(
            "session \"{session_id}\" does not exist; omit --session-id to start a new Session"
        ));
    };
    let header: fr_wire::event::SessionHeader =
        serde_json::from_value(header.clone()).map_err(|error| error.to_string())?;
    // A preset-carrying session is adoptable: the registry row ships in
    // every entry bundle and the driver mount re-applies the recorded
    // preset's restriction/presentation/caps faces on attach (Phase 9f;
    // the fr-agent-preset registry composes on the TUI entry too). The
    // former refusal here guarded the web-only registry era (W3-b); dsh's
    // own terminal adopts preset sessions the same way.
    if header.origin.is_some() || header.parent_session.is_some() {
        return Err(format!(
            "session \"{session_id}\" is a subagent or forked session and cannot be driven directly"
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

/// One key or paste delivered by the polling thread.
#[derive(Debug)]
enum UiEvent {
    Key(crossterm::event::KeyEvent),
    Paste(String),
    Scroll(i32),
}

/// One command execution's reply.
#[derive(Debug)]
struct CommandReply {
    line: String,
    reply: Result<Value, String>,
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
        }
    }

    /// Rebuilds the log-derived view from the durable log after the bus
    /// dropped events. Keeps the local UI state; a failed read leaves the
    /// stale view and surfaces a notice instead of aborting the session.
    fn resync_from_log(&mut self, link: &HostLink) {
        match crate::backfill::read_session_log(link, &self.model.session_id)
            .and_then(|events| self.model.resync(&events))
        {
            Ok(()) => {}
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
                    self.model.apply_event(&event);
                }
            }
            // The registry broadcast and the submitter-side ack only; the
            // result text renders once, from the durable `command/done`
            // session event (decision 28).
            BusEvent::CommandsChanged | BusEvent::CommandExecuted { .. } => {}
            BusEvent::SubagentStart(payload) => self.model.apply_subagent_start(&payload),
            BusEvent::SubagentEnd(payload) => self.model.apply_subagent_end(&payload),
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
                self.model.question = Some(QuestionDialog {
                    selected,
                    other: vec![String::new(); questions.len()],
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
                self.model.input.clear();
                self.model.caret = 0;
                self.model.invalidate_completion();
                self.model.history.push(reply.line);
                None
            }
            Ok(_) => Some(reply.line),
            Err(message) => {
                self.model.notice(message, crate::model::Level::Error);
                None
            }
        }
    }

    /// Advances the ticker: running clocks, the exit window, and the
    /// completion debounce.
    fn tick(&mut self, now_ms: i64) -> bool {
        let blocks_changed = self.model.tick(now_ms);
        if self.model.exit_armed
            && self
                .last_exit_arm
                .is_some_and(|armed| now_ms - armed > EXIT_WINDOW_MS)
        {
            self.model.exit_armed = false;
            self.last_exit_arm = None;
        }
        blocks_changed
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

/// Computes the candidate universe for one due completion query.
fn completion_items(
    link: &HostLink,
    session: &str,
    cwd: &str,
    query: &CompletionQuery,
) -> (Vec<CompletionItem>, Option<String>) {
    match query.kind {
        CompletionKind::Command => command_completion_items(link, session, &query.query),
        CompletionKind::File => (file_completion_items(Path::new(cwd), &query.query), None),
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

/// The commands service descriptors ranked for one `/` query, plus the
/// diagnostic of a skills-catalog refusal (the commands service itself stays
/// silent exactly as before — a composition without it is a supported shape,
/// while a `skills` selector that exists on the export table but refuses is a
/// wiring signal worth one line).
fn command_completion_items(
    link: &HostLink,
    session: &str,
    query: &str,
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
    let mut scored: Vec<(i64, String, String)> = value
        .get("commands")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    let name = row.get("name")?.as_str()?;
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
        if let Some(row) = local_command_row(name, description, query) {
            scored.push(row);
        }
    }
    // Skills are named with the same leading slash, so one directory answers
    // both. The pre-step gesture pass recognizes a leading `/name` and injects
    // the skill body, which means a skill row here is a real, loadable pick —
    // not a suggestion the submit face then ignores.
    let (skill_rows, diagnostic) = skill_completion_rows(link, session, query);
    scored.extend(skill_rows);
    scored.sort_by(|left, right| left.0.cmp(&right.0).then(left.1.cmp(&right.1)));
    let items = scored
        .into_iter()
        .map(|(_, label, description)| CompletionItem { label, description })
        .collect();
    (items, diagnostic)
}

/// The local commands the TUI serves without the commands service, with the
/// one-line descriptions the menu shows.
///
/// `/details` toggles view state; `/clear` starts a fresh session; `/exit`
/// ends the process; `/preset` lists or sets the Agent preset. They are
/// listed here because the commands service knows none of them (the
/// local-interception policy, PRD 19.2 item 52).
const LOCAL_COMMANDS: &[(&str, &str)] = &[
    ("clear", "Start a new conversation"),
    (
        "details",
        "Select tool-card visibility and reasoning display",
    ),
    ("exit", "Exit Fly Rafter"),
    ("export", "Write this session's log to a file"),
    ("preset", "List or select the Agent preset for this session"),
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
        let paths = collect_project_paths(root);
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
            label: path,
            description: String::new(),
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
    model_name: Option<String>,
    provider: Option<String>,
    effort: Option<String>,
    show_reasoning: bool,
    boot_agent_preset: Option<String>,
    bus: &BoundedQueue<BusEvent>,
    ask_rx: &mut UnboundedReceiver<Ask>,
    key_rx: &mut UnboundedReceiver<UiEvent>,
    terminal: &mut ratatui::Terminal<ratatui::backend::CrosstermBackend<std::fs::File>>,
    stop: Arc<AtomicBool>,
    palette: Palette,
    color: ColorMode,
    presets: crate::details::PresetLister,
) -> Result<u32, String> {
    // `/clear` needs the route after the first view is built, so the initial
    // view takes clones and the loop keeps the originals.
    let mut core = UiCore::new(&session_id, &cwd, model_name.clone(), provider.clone());
    core.model.show_reasoning = show_reasoning;
    // The fresh-session preset resolved before the loop: the boot footer
    // names it rather than waiting for the first session event. An adopted
    // session re-reads its own projection through the backfill below.
    core.model.agent_preset = boot_agent_preset;
    // The adopted-session boot backfill runs before the task submission and
    // the first live consumption, so the timeline carries the persisted
    // transcript when the first frame renders (PRD 18.2 会话恢复显示).
    crate::backfill::boot_backfill(&link, &mut core.model, args.session_id.as_deref())?;
    crate::backfill::resolve_context_window(&link, &mut core.model);
    let (cmd_tx, mut cmd_rx) = unbounded_channel::<CommandReply>();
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
                match event {
                    UiEvent::Paste(text) => {
                        // Input paints immediately (DrawNow); streaming
                        // events stay on the 100ms tick cadence.
                        next_frame = tokio::time::Instant::now();
                        let now = now_ms();
                        handle_paste(&mut core.model, &text, now);
                    }
                    UiEvent::Scroll(delta) => core.model.scroll_by(delta),
                    UiEvent::Key(key) => {
                        next_frame = tokio::time::Instant::now();
                        let action = core.apply_key(key, now_ms());
                        match action {
                            KeyAction::None
                            | KeyAction::ArmExit
                            | KeyAction::AnswerApproval(_)
                            | KeyAction::AnswerQuestion(_)
                            | KeyAction::CancelQuestion => {}
                            KeyAction::Submit(text) => {
                                submit_prompt(&link, &mut core.model, &text, true)?;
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
                                            let _ = tx.send(CommandReply { line: input, reply });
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
                                        match clear_session(
                                            &link,
                                            &mut core.model,
                                            &cwd,
                                            provider.as_deref(),
                                            model_name.as_deref(),
                                            effort.as_deref(),
                                            &mut session_id,
                                        ) {
                                            Ok(()) => dirty = true,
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
                                    Some(LocalEffect::Preset(_)) | None => {}
                                }
                            }
                            KeyAction::Interrupt => {
                                let _ = cancel_turn(&link, &session_id);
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
                            }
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
            _ = ticker.tick() => {
                let now = now_ms();
                let blocks_changed = core.tick(now);
                core.model.refresh_completion(now);
                if let Some(query) = core.model.poll_completion(now) {
                    let (items, diagnostic) = completion_items(&link, &session_id, &cwd, &query);
                    if let Some(diagnostic) = diagnostic {
                        // One line per query the operator asked for, so a
                        // broken skill catalog is visible instead of looking
                        // like an empty catalog.
                        core.model.notice(diagnostic, Level::Warn);
                    }
                    if items.is_empty() && query.kind == CompletionKind::File {
                        // A directory route can legitimately answer nothing
                        // mid-word (`@doc/deep/nest` names no directory YET);
                        // dsh keeps the directory mention open, so the menu
                        // parks on its stale rows instead of flashing shut.
                        core.model.defer_completion(query, now);
                    } else {
                        core.model.set_completion(items);
                    }
                }
                // A tick that mutates settled blocks (the Queued->Running
                // tool-card flip) must repaint immediately; it is a discrete
                // lifecycle change, not a periodic clock advance, so it must
                // not wait for the 500ms bucket (bug.md R8b).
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
                // pages that are reused fault back from the zero page).
                if was_running
                    || last_trim.elapsed() >= std::time::Duration::from_secs(2)
                {
                    trim_allocator();
                    last_trim = std::time::Instant::now();
                }
                was_running = core.model.running;
                if core.model.running || core.model.completion.is_some() {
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
        terminal
            .draw(|frame| ui::draw(frame, &mut core.model, &palette, color, now_ms()))
            .map_err(|error| format!("draw failed: {error}"))?;
        // Keep the renderer's duty cycle bounded when a frame is expensive
        // (a huge uninterrupted markdown block, a wide terminal). Normal
        // frames stay at the 33ms budget; a frame costing N ms is followed
        // by at least 10N ms of quiet (<=10% duty), so the UI thread cannot
        // pin a core while the token stream is saturating the parser.
        let spacing = frame_spacing(draw_started.elapsed());
        next_frame = tokio::time::Instant::now() + spacing;
    }
    core.settle();
    Ok(exit_code)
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

/// The polling thread: crossterm events into the key channel.
fn poll_keys(tx: &UnboundedSender<UiEvent>, stop: &Arc<AtomicBool>) {
    while !stop.load(Ordering::SeqCst) {
        if matches!(crossterm::event::poll(TICK), Ok(true)) {
            match crossterm::event::read() {
                Ok(crossterm::event::Event::Key(key)) => {
                    if tx.send(UiEvent::Key(key)).is_err() {
                        return;
                    }
                }
                Ok(crossterm::event::Event::Paste(text)) => {
                    let _ = tx.send(UiEvent::Paste(text));
                }
                Ok(crossterm::event::Event::Mouse(mouse)) => {
                    let delta = match mouse.kind {
                        crossterm::event::MouseEventKind::ScrollUp => Some(-1),
                        crossterm::event::MouseEventKind::ScrollDown => Some(1),
                        _ => None,
                    };
                    if let Some(delta) = delta {
                        let _ = tx.send(UiEvent::Scroll(delta));
                    }
                }
                Ok(_) | Err(_) => {}
            }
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
    *model = Model::new(&fresh, cwd);
    model.show_reasoning = show_reasoning;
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
    blocks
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
    if text.trim().is_empty() {
        return Ok(());
    }
    let method = if model.running {
        fr_wire::services::agent::METHOD_STEER
    } else {
        fr_wire::services::agent::METHOD_FOLLOWUP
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
    model.enqueue(&id, text);
    model.history.push(text.to_owned());
    model.history_cursor = None;
    if clear {
        model.input.clear();
        model.caret = 0;
        model.invalidate_completion();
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

/// Requests one turn cancellation.
fn cancel_turn(link: &HostLink, session: &str) -> Result<(), String> {
    let payload = json!({ "sessionId": session, "cause": { "kind": "user" } });
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    link.require(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_CANCEL,
        &bytes,
    )
    .map(|_| ())
}

/// Cycles the permission preset (read-only → workspace-write → danger-full-access).
fn cycle_preset(link: &HostLink, model: &mut Model, session: &str) -> Option<String> {
    let presets = ["read-only", "workspace-write", "danger-full-access"];
    let current = presets
        .iter()
        .position(|preset| *preset == model.preset)
        .unwrap_or(1);
    let next = presets[(current + 1) % presets.len()];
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
mod tests {
    use super::{
        Args, Ask, AskKind, BusEvent, CommandReply, DESCRIPTOR, FRAME, HostLink,
        INTERACTION_METHOD_APPROVAL, INTERACTION_METHOD_QUESTION, INTERACTION_WAIT_SLICE,
        LOCAL_COMMANDS, ShellState, UiCore, adopt_session, clear_session, coalesce_bus,
        collect_project_paths, command_completion_items, create_session_with_preset, cycle_preset,
        decode_event, export_session, file_completion_items, frame_spacing, local_command_row,
        parse_args, preset_roster, read_default_model, resolve_default_agent_preset,
        resolve_show_reasoning, select_agent_preset, serve_interaction, setup, submit_prompt,
        teardown,
    };
    use crate::details::{CommandDisposition, settle_command_line};
    use crate::export::export_path_segment;
    use crate::keys::{ApprovalChoice, KeyAction};
    use crate::model::{Block, Model};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use dougong_abi::HostExports;
    use fr_wire::content::RawObject;
    use fr_wire::event::{SessionEvent, SessionEventData, ToolCallData, UnknownEventData};
    use fr_wire::ids::{SessionSeq, ToolCallId};
    use serde_json::{Value, json};
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc::channel;

    #[test]
    fn frame_spacing_bounds_expensive_frames_and_keeps_normal_ones_at_budget() {
        assert_eq!(
            frame_spacing(std::time::Duration::from_millis(1)),
            FRAME,
            "a cheap frame keeps the normal 100ms stream budget"
        );
        assert_eq!(
            frame_spacing(std::time::Duration::from_millis(20)),
            std::time::Duration::from_millis(300),
            "an expensive frame gets fifteen times its cost as quiet time (<=6.7% duty)"
        );
    }

    #[test]
    fn descriptor_declares_the_entry_and_interaction_faces() {
        let parsed: Value = serde_json::from_slice(DESCRIPTOR).expect("descriptor json");
        assert_eq!(parsed["name"], serde_json::json!("fr-tui"));
        assert_eq!(
            parsed["provide"],
            serde_json::json!(["tui-startup", "tui-interaction"])
        );
        assert_eq!(parsed["listen"]["agent/status"], serde_json::json!(1));
        assert_eq!(parsed["listen"]["command/executed"], serde_json::json!(7));
        assert_eq!(parsed["listen"]["subagent/start"], serde_json::json!(9));
        assert_eq!(parsed["listen"]["subagent/end"], serde_json::json!(10));
        // The preset registry is a descriptor static inject: the create
        // arm's resolve and the `/preset` face both require it (the
        // assembler parks this activation until the registry commits).
        assert!(
            parsed["inject"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| row == "agentPresets")),
            "the TUI injects agentPresets"
        );
    }

    #[test]
    fn decodes_the_subagent_lifecycle_edges() {
        let start = decode_event(9, br#"{"id":"c1","parent":"p1","local":true}"#)
            .expect("the start edge decodes");
        assert!(
            matches!(start, BusEvent::SubagentStart(payload) if payload["id"] == serde_json::json!("c1"))
        );
        let end = decode_event(10, br#"{"id":"c1","stopReason":"completed"}"#)
            .expect("the end edge decodes");
        assert!(
            matches!(end, BusEvent::SubagentEnd(payload) if payload["stopReason"] == serde_json::json!("completed"))
        );
    }

    #[test]
    fn parses_the_tui_cli_surface() {
        let argv = [
            "task".to_owned(),
            "--session-id".to_owned(),
            "s1".to_owned(),
        ];
        assert_eq!(
            parse_args(&argv).expect("args"),
            Args {
                task: Some("task".to_owned()),
                session_id: Some("s1".to_owned()),
                help: false,
            }
        );
        parse_args(&["--bogus".to_owned()]).expect_err("unknown flag");
        parse_args(&["--session-id".to_owned(), " ".to_owned()]).expect_err("blank id");
    }

    /// One recorded fake host: the calls, grants, and emissions the shell
    /// makes, plus a per-method script queue for the responses.
    #[derive(Debug, Default)]
    struct FakeLink {
        calls: Mutex<Vec<(String, u32, Value)>>,
        grants: Mutex<Vec<(String, String)>>,
        emits: Mutex<Vec<(String, Value)>>,
        scripts: Mutex<VecDeque<((String, u32), Value)>>,
        failures: Mutex<Vec<(String, u32)>>,
        tokens: AtomicU64,
    }

    impl FakeLink {
        fn script(&self, service: &str, method: u32, reply: Value) {
            self.scripts
                .lock()
                .expect("scripts")
                .push_back(((service.to_owned(), method), reply));
        }

        fn calls(&self) -> Vec<(String, u32, Value)> {
            self.calls.lock().expect("calls").clone()
        }
    }

    fn write_reply(value: &Value, out: *mut u8, cap: usize, out_len: *mut usize) -> i32 {
        let bytes = serde_json::to_vec(value).unwrap_or_default();
        // SAFETY: the host supplied the caller-owned out buffer per the
        // export-table contract.
        if unsafe { dougong_abi::write_out(&bytes, out, cap, out_len) } {
            dougong_abi::STATUS_OK
        } else {
            dougong_abi::STATUS_CAPACITY
        }
    }

    fn default_reply(link: &FakeLink, service: &str, method: u32, payload: &Value) -> Value {
        use fr_wire::services::{agent, approval, session_query, user_questions};
        match (service, method) {
            (
                approval::SERVICE_NAME,
                approval::METHOD_REGISTER_ANSWERER | approval::METHOD_UNREGISTER_ANSWERER,
            )
            | (
                user_questions::SERVICE_NAME,
                user_questions::METHOD_REGISTER_ANSWERER
                | user_questions::METHOD_UNREGISTER_ANSWERER,
            ) => {
                if method == approval::METHOD_UNREGISTER_ANSWERER
                    || method == user_questions::METHOD_UNREGISTER_ANSWERER
                {
                    json!({ "removed": true })
                } else {
                    json!({ "token": link.tokens.fetch_add(1, Ordering::Relaxed) + 1 })
                }
            }
            (agent::SERVICE_NAME, agent::METHOD_LIVE) => json!({ "live": false }),
            (agent::SERVICE_NAME, agent::METHOD_CREATE | agent::METHOD_RESUME) => {
                json!({ "sessionId": payload.get("sessionId").cloned().unwrap_or(Value::Null) })
            }
            (session_query::SERVICE_NAME, session_query::METHOD_OBSERVE) => {
                json!({ "header": null })
            }
            _ => json!({}),
        }
    }

    unsafe extern "C" fn fake_require(
        host: *mut std::ffi::c_void,
        service: *const u8,
        service_len: usize,
        method: u32,
        in_data: *const u8,
        in_len: usize,
        out: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the host handle is the FakeLink pointer supplied in
        // `host_exports`, alive for the call.
        let link = unsafe { &*host.cast::<FakeLink>() };
        let service = if service.is_null() || service_len == 0 {
            String::new()
        } else {
            // SAFETY: the caller passes a service-name byte slice.
            String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(service, service_len) })
                .into_owned()
        };
        let payload: Value = if in_len == 0 || in_data.is_null() {
            Value::Null
        } else {
            // SAFETY: the caller passes a payload byte slice.
            serde_json::from_slice(unsafe { std::slice::from_raw_parts(in_data, in_len) })
                .unwrap_or(Value::Null)
        };
        link.calls
            .lock()
            .expect("calls")
            .push((service.clone(), method, payload.clone()));
        let failing = link
            .failures
            .lock()
            .expect("failures")
            .contains(&(service.clone(), method));
        if failing {
            return dougong_abi::STATUS_FAILED;
        }
        let scripted = {
            let mut scripts = link.scripts.lock().expect("scripts");
            scripts
                .iter()
                .position(|((name, selector), _)| name == &service && *selector == method)
                .map(|index| scripts.remove(index).expect("scripted reply").1)
        };
        let reply = scripted.unwrap_or_else(|| default_reply(link, &service, method, &payload));
        write_reply(&reply, out, cap, out_len)
    }

    unsafe extern "C" fn fake_emit(
        host: *mut std::ffi::c_void,
        event: *const u8,
        event_len: usize,
        payload: *const u8,
        payload_len: usize,
    ) -> i32 {
        // SAFETY: the host handle follows the export contract.
        let link = unsafe { &*host.cast::<FakeLink>() };
        // SAFETY: the event-name slice follows the export contract.
        let name = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(event, event_len) })
            .into_owned();
        // SAFETY: the payload slice follows the export contract.
        let value: Value =
            serde_json::from_slice(unsafe { std::slice::from_raw_parts(payload, payload_len) })
                .unwrap_or(Value::Null);
        link.emits.lock().expect("emits").push((name, value));
        dougong_abi::STATUS_OK
    }

    unsafe extern "C" fn fake_grant(
        host: *mut std::ffi::c_void,
        target: *const u8,
        target_len: usize,
        granted: *const u8,
        granted_len: usize,
    ) -> i32 {
        // SAFETY: the host handle follows the export contract.
        let link = unsafe { &*host.cast::<FakeLink>() };
        // SAFETY: the target-name slice follows the export contract.
        let target =
            String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(target, target_len) })
                .into_owned();
        // SAFETY: the granted-name slice follows the export contract.
        let granted =
            String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(granted, granted_len) })
                .into_owned();
        link.grants.lock().expect("grants").push((target, granted));
        dougong_abi::STATUS_OK
    }

    const unsafe extern "C" fn noop_dispatch(
        _host: *mut std::ffi::c_void,
        _event: *const u8,
        _event_len: usize,
        _mode: u32,
        _payload: *const u8,
        _payload_len: usize,
        _out: *mut u8,
        _cap: usize,
        _out_len: *mut usize,
    ) -> i32 {
        dougong_abi::STATUS_FAILED
    }

    fn host_exports(link: &FakeLink) -> HostExports {
        HostExports {
            grant: fake_grant,
            dispatch: noop_dispatch,
            host_handle: std::ptr::from_ref(link).cast_mut().cast(),
            require: fake_require,
            emit: fake_emit,
            realm_spawn: fr_wire::vtable::realm_stubs::spawn,
            realm_retire: fr_wire::vtable::realm_stubs::retire,
            realm_require: fr_wire::vtable::realm_stubs::require,
            ..fr_wire::vtable::inert_host_exports()
        }
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(ch: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
    }

    fn unknown(seq: u64, type_name: &str, data: Value) -> SessionEvent {
        let Value::Object(data) = data else {
            panic!("unknown-event data must be an object");
        };
        SessionEvent {
            seq: SessionSeq::new(seq).expect("seq"),
            time: i64::try_from(seq).unwrap_or(0),
            data: SessionEventData::Unknown(UnknownEventData {
                type_name: type_name.to_owned(),
                data,
            }),
            ignorable: None,
            surface_op: None,
            source_event_seqs: None,
        }
    }

    #[test]
    fn setup_registers_and_teardown_unregisters_the_answerers() {
        let link = FakeLink::default();
        let host = host_exports(&link);
        // SAFETY: the fake vtable stays alive for the activation.
        let handle = unsafe { setup(std::ptr::from_ref(&host), std::ptr::null(), 0) };
        assert!(!handle.is_null(), "activation commits");
        let grants = link.grants.lock().expect("grants").clone();
        assert_eq!(
            grants,
            vec![
                ("approval".to_owned(), "tui-interaction".to_owned()),
                ("user-questions".to_owned(), "tui-interaction".to_owned()),
            ]
        );
        let registers: Vec<(String, u32, Value)> = link
            .calls()
            .into_iter()
            .filter(|(service, method, _)| {
                (service == "approval" && *method == 4)
                    || (service == "user-questions" && *method == 1202)
            })
            .collect();
        assert_eq!(registers.len(), 2);
        assert_eq!(
            registers[0].2["endpoint"],
            json!({"service": "tui-interaction", "method": 11})
        );
        assert_eq!(
            registers[1].2["endpoint"],
            json!({"service": "tui-interaction", "method": 12})
        );
        // SAFETY: one activation, one teardown.
        unsafe { teardown(handle) };
        let unregisters: Vec<(String, u32, Value)> = link
            .calls()
            .into_iter()
            .filter(|(service, method, _)| {
                (service == "approval" && *method == 5)
                    || (service == "user-questions" && *method == 1203)
            })
            .collect();
        assert_eq!(unregisters.len(), 2);
        assert_eq!(unregisters[0].2["token"], json!(1));
        assert_eq!(unregisters[1].2["token"], json!(2));
    }

    #[test]
    fn serve_interaction_round_trips_an_approval_answer() {
        let link = FakeLink::default();
        let state = ShellState::new(HostLink::new(host_exports(&link)));
        let mut ask_rx = state
            .ask_rx
            .lock()
            .expect("ask rx")
            .take()
            .expect("ui lane");
        let responder = std::thread::spawn(move || {
            let ask = ask_rx.blocking_recv().expect("approval ask");
            let AskKind::Approval {
                agent,
                tool,
                kind,
                call_id,
                subject,
                ..
            } = ask.kind
            else {
                panic!("approval ask kind");
            };
            assert_eq!(agent, "s1");
            assert_eq!(tool, "bash");
            assert_eq!(kind, "command");
            assert_eq!(call_id.as_deref(), Some("c1"));
            assert_eq!(subject.as_deref(), Some("cargo test"));
            ask.reply
                .send(json!({"answer": "allowed-once"}))
                .expect("reply lane");
        });
        let payload = br#"{"agent":"s1","tool_name":"bash","call_id":"c1","subject":"cargo test"}"#;
        let reply = serve_interaction(&state, INTERACTION_METHOD_APPROVAL, payload).expect("serve");
        let value: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(value, json!({"answer": "allowed-once"}));
        responder.join().expect("responder joins");
        assert_eq!(
            link.calls(),
            Vec::new(),
            "the serve arm never requires itself"
        );
    }

    #[test]
    fn serve_interaction_round_trips_a_question_batch() {
        let link = FakeLink::default();
        let state = ShellState::new(HostLink::new(host_exports(&link)));
        let mut ask_rx = state
            .ask_rx
            .lock()
            .expect("ask rx")
            .take()
            .expect("ui lane");
        let responder = std::thread::spawn(move || {
            let ask = ask_rx.blocking_recv().expect("question ask");
            let AskKind::Question { questions, .. } = ask.kind else {
                panic!("question ask kind");
            };
            assert_eq!(questions.len(), 1);
            assert_eq!(questions[0].id, "q1");
            assert_eq!(questions[0].options.len(), 2);
            ask.reply
                .send(json!({"answers": [{"id": "q1", "selected": ["Red"]}]}))
                .expect("reply lane");
        });
        let payload = br#"{"questions":[{"id":"q1","question":"Pick","options":[{"label":"Red"},{"label":"Blue"}]}]}"#;
        let reply = serve_interaction(&state, INTERACTION_METHOD_QUESTION, payload).expect("serve");
        let value: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(
            value,
            json!({"answers": [{"id": "q1", "selected": ["Red"]}]})
        );
        responder.join().expect("responder joins");
    }

    #[test]
    fn serve_interaction_delegates_when_the_ui_lane_is_closed() {
        let link = FakeLink::default();
        let state = ShellState::new(HostLink::new(host_exports(&link)));
        drop(state.ask_rx.lock().expect("ask rx").take());
        let reply = serve_interaction(&state, INTERACTION_METHOD_APPROVAL, b"{}").expect("serve");
        assert_eq!(
            serde_json::from_slice::<Value>(&reply).expect("json"),
            json!({"answer": "delegate"})
        );
        let reply = serve_interaction(&state, INTERACTION_METHOD_QUESTION, b"{}").expect("serve");
        assert_eq!(
            serde_json::from_slice::<Value>(&reply).expect("json"),
            json!({"delegate": true})
        );
    }

    #[test]
    fn a_stopped_ui_answers_the_approval_delegate_within_a_bounded_time() {
        let link = FakeLink::default();
        let state = ShellState::new(HostLink::new(host_exports(&link)));
        // The UI lane stays open, mirroring the exit race: the ask is still
        // deliverable, but the UI loop has already left, so nobody will
        // apply it. Only the stop gate can end the wait. A short budget
        // makes the bound meaningful without sleeping out the ceiling.
        let budget = 3 * INTERACTION_WAIT_SLICE;
        state.set_interaction_budget(budget);
        state.stop.store(true, Ordering::SeqCst);
        let started = std::time::Instant::now();
        let reply = serve_interaction(&state, INTERACTION_METHOD_APPROVAL, b"{}").expect("serve");
        assert_eq!(
            serde_json::from_slice::<Value>(&reply).expect("json"),
            json!({"answer": "delegate"})
        );
        assert!(
            started.elapsed() < budget,
            "a preset stop must break the wait without parking to the budget"
        );
    }

    #[test]
    fn a_stopped_ui_answers_the_question_delegate_within_a_bounded_time() {
        let link = FakeLink::default();
        let state = ShellState::new(HostLink::new(host_exports(&link)));
        let budget = 3 * INTERACTION_WAIT_SLICE;
        state.set_interaction_budget(budget);
        state.stop.store(true, Ordering::SeqCst);
        let started = std::time::Instant::now();
        let reply = serve_interaction(&state, INTERACTION_METHOD_QUESTION, b"{}").expect("serve");
        assert_eq!(
            serde_json::from_slice::<Value>(&reply).expect("json"),
            json!({"delegate": true})
        );
        assert!(
            started.elapsed() < budget,
            "a preset stop must break the wait without parking to the budget"
        );
    }

    #[test]
    fn an_elapsed_wait_budget_answers_the_fail_closed_delegate() {
        let link = FakeLink::default();
        let state = ShellState::new(HostLink::new(host_exports(&link)));
        // The ask stays deliverable and the stop flag stays clear: this is
        // the wedged-UI shape, where only the budget can end the wait. A
        // short budget is injected so the proof does not sleep out the
        // production ceiling.
        let budget = 3 * INTERACTION_WAIT_SLICE;
        state.set_interaction_budget(budget);
        let ask_rx = state
            .ask_rx
            .lock()
            .expect("ask rx")
            .take()
            .expect("ui lane");
        let started = std::time::Instant::now();
        let approval =
            serve_interaction(&state, INTERACTION_METHOD_APPROVAL, b"{}").expect("approval serve");
        let question =
            serve_interaction(&state, INTERACTION_METHOD_QUESTION, b"{}").expect("question serve");
        assert_eq!(
            serde_json::from_slice::<Value>(&approval).expect("json"),
            json!({"answer": "delegate"}),
            "the budget must end the approval wait with the fail-closed answer"
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&question).expect("json"),
            json!({"delegate": true}),
            "the budget must end the question wait with the fail-closed answer"
        );
        let elapsed = started.elapsed();
        assert!(
            elapsed >= 2 * INTERACTION_WAIT_SLICE,
            "the wait must actually park on the lane, not return instantly"
        );
        // Both arms park to their own budget (~600 ms each); the sum bound
        // carries one slice of scheduling slack (F1-5's per-arm shape would
        // flake under the documented load family, so the sum is the pin).
        assert!(
            elapsed < 2 * budget + INTERACTION_WAIT_SLICE,
            "the budget must end the wait near its value, not park toward infinity"
        );
        // The two asks are still queued for the (slow) UI; drain them so
        // the senders do not dangle into the next assertion.
        drop(ask_rx);
    }

    #[test]
    fn ui_core_merges_every_source_through_the_loop_channels() {
        let mut core = UiCore::new("s1", "/work", Some("m".to_owned()), Some("p".to_owned()));
        core.apply_bus(BusEvent::Status {
            session_id: "s1".to_owned(),
            status: "running".to_owned(),
        });
        assert!(core.model.running);
        core.apply_bus(BusEvent::SessionEvent {
            session_id: "s1".to_owned(),
            event: unknown(
                1,
                "command/run",
                json!({"commandId": "c1", "name": "compact"}),
            ),
        });
        assert!(matches!(
            core.model.blocks.last(),
            Some(Block::Command { .. })
        ));
        core.apply_bus(BusEvent::SessionEvent {
            session_id: "s1".to_owned(),
            event: unknown(
                2,
                "command/done",
                json!({"commandId": "c1", "kind": "success", "text": "ok"}),
            ),
        });
        assert!(matches!(
            core.model.blocks.last(),
            Some(Block::Notice(notice)) if notice.text == "ok"
        ));
        core.model.input = "/compact".to_owned();
        core.model.caret = 8;
        core.apply_command_reply(CommandReply {
            line: "/compact".to_owned(),
            reply: Ok(json!({"matched": true, "commandId": "c1", "result": {"kind": "success", "text": "ok"}})),
        });
        assert_eq!(core.model.input, "");
        assert_eq!(core.model.history, vec!["/compact".to_owned()]);
        core.apply_bus(BusEvent::Status {
            session_id: "s1".to_owned(),
            status: "idle".to_owned(),
        });
        assert!(!core.model.running);

        let (tx, rx) = channel();
        core.apply_ask(Ask {
            kind: AskKind::Approval {
                agent: "s1".to_owned(),
                tool: "bash".to_owned(),
                kind: "command".to_owned(),
                call_id: None,
                subject: None,
                reason: None,
            },
            reply: tx,
        });
        assert!(core.model.approval.is_some());
        assert_eq!(
            core.apply_key(key(KeyCode::Char('y')), 1_000),
            KeyAction::AnswerApproval(ApprovalChoice::AllowedOnce)
        );
        assert_eq!(
            rx.recv().expect("approval reply"),
            json!({"answer": "allowed-once"})
        );

        assert_eq!(core.apply_key(ctrl('c'), 2_000), KeyAction::ArmExit);
        assert_eq!(core.apply_key(ctrl('c'), 2_000), KeyAction::Exit(0));
        core.tick(2_001);
        assert!(core.model.exit_armed);
    }

    #[test]
    fn approval_allowlist_short_circuits_the_modal() {
        let mut core = UiCore::new("s1", "/work", None, None);
        core.model.blocks.push(Block::Tool(crate::model::ToolCard {
            call_id: "c1".to_owned(),
            name: "bash".to_owned(),
            arguments: json!({"command": "cargo test"}).to_string(),
            created_ms: 0,
            started_ms: None,
            finished_ms: None,
            error: None,
            result: None,
            expanded: false,
        }));
        core.model.allow_session = vec!["cargo test".to_owned()];

        let (tx, rx) = channel();
        core.apply_ask(Ask {
            kind: AskKind::Approval {
                agent: "s1".to_owned(),
                tool: "bash".to_owned(),
                kind: "command".to_owned(),
                call_id: Some("c1".to_owned()),
                subject: None,
                reason: None,
            },
            reply: tx,
        });
        assert!(
            core.model.approval.is_none(),
            "no modal on an allowlist hit"
        );
        assert_eq!(rx.recv().expect("reply"), json!({"answer": "allowed-once"}));

        core.model.allow_session.clear();
        let (tx, rx) = channel();
        core.apply_ask(Ask {
            kind: AskKind::Approval {
                agent: "s1".to_owned(),
                tool: "bash".to_owned(),
                kind: "command".to_owned(),
                call_id: Some("c1".to_owned()),
                subject: None,
                reason: None,
            },
            reply: tx,
        });
        let dialog = core.model.approval.as_ref().expect("modal on a miss");
        assert_eq!(dialog.command, "cargo test");
        assert_eq!(
            core.apply_key(key(KeyCode::Char('n')), 0),
            KeyAction::AnswerApproval(ApprovalChoice::Rejected)
        );
        assert_eq!(rx.recv().expect("reply"), json!({"answer": "rejected"}));
    }

    #[test]
    fn double_ctrl_c_within_the_window_exits_and_expiry_rearms() {
        let mut core = UiCore::new("s1", "/work", None, None);
        assert_eq!(core.apply_key(ctrl('c'), 1_000), KeyAction::ArmExit);
        assert!(core.model.exit_armed);
        core.tick(4_001);
        assert!(!core.model.exit_armed, "the three-second window lapses");
        assert_eq!(core.apply_key(ctrl('c'), 4_002), KeyAction::ArmExit);
        assert_eq!(core.apply_key(ctrl('c'), 4_003), KeyAction::Exit(0));
    }

    #[test]
    fn submit_targets_followup_when_idle_and_steer_when_running() {
        let link = FakeLink::default();
        let host = HostLink::new(host_exports(&link));
        let mut model = Model::new("s1", "/work");
        submit_prompt(&host, &mut model, "first", true).expect("followup");
        let calls = link.calls();
        assert_eq!(calls[0].1, fr_wire::services::agent::METHOD_FOLLOWUP);
        assert_eq!(model.queue.len(), 1);
        assert_eq!(model.input, "");
        // The submitted message id is the preview row's join key.
        let sent: Value = calls[0].2.clone();
        assert_eq!(model.queue[0].id, sent["message"]["id"]);

        model.running = true;
        submit_prompt(&host, &mut model, "second", true).expect("steer");
        let calls = link.calls();
        assert_eq!(calls[1].1, fr_wire::services::agent::METHOD_STEER);
        assert_eq!(model.queue.len(), 2);
    }

    #[test]
    fn command_results_render_once_from_the_done_event() {
        let mut core = UiCore::new("s1", "/work", None, None);
        core.model.input = "/nope".to_owned();
        core.model.caret = 5;
        // An unmatched `/name` is plain text in dsh's enter decision table
        // (`machine.ts:174-176`), so the reply hands the line back for a
        // prompt submit instead of rendering an "Unknown command" notice.
        let unmatched = core.apply_command_reply(CommandReply {
            line: "/nope".to_owned(),
            reply: Ok(json!({"matched": false})),
        });
        assert_eq!(
            unmatched.as_deref(),
            Some("/nope"),
            "an unmatched line falls through to the prompt submit"
        );
        assert!(
            core.model.blocks.is_empty(),
            "an unmatched line is not an error notice"
        );
        assert_eq!(core.model.input, "/nope", "the draft is untouched here");

        core.model.blocks.clear();
        core.apply_bus(BusEvent::CommandExecuted {
            session_id: "s1".to_owned(),
            name: "compact".to_owned(),
            result: json!({"kind": "success", "text": "No compactable history yet."}),
        });
        assert!(core.model.blocks.is_empty(), "the ack renders nothing");
        core.apply_bus(BusEvent::SessionEvent {
            session_id: "s1".to_owned(),
            event: unknown(9, "command/done", json!({"commandId": "c1", "kind": "success", "text": "No compactable history yet."})),
        });
        let rendered = core
            .model
            .blocks
            .iter()
            .filter(|block| matches!(block, Block::Notice(_)))
            .count();
        assert_eq!(rendered, 1, "the durable done event is the only render");
    }

    #[test]
    fn adopt_session_preflight_rejections() {
        let link = FakeLink::default();
        let host = HostLink::new(host_exports(&link));

        link.script(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_LIVE,
            json!({"live": true}),
        );
        let error = adopt_session(&host, "s1", "/work", None, None, None).expect_err("live");
        assert!(error.contains("live in this process"), "{error}");

        let error = adopt_session(&host, "s1", "/work", None, None, None).expect_err("missing");
        assert!(error.contains("does not exist"), "{error}");

        let header = |extra: Value| {
            let mut value = json!({
                "version": 4,
                "id": "s1",
                "createdAt": 0,
                "cwd": "/work",
                "isSeeded": false,
            });
            value
                .as_object_mut()
                .expect("object")
                .extend(extra.as_object().expect("object").clone());
            value
        };
        let observe = (
            fr_wire::services::session_query::SERVICE_NAME,
            fr_wire::services::session_query::METHOD_OBSERVE,
        );
        link.script(
            observe.0,
            observe.1,
            json!({"header": header(json!({"agentPreset": "custom"}))}),
        );
        // A preset-carrying header adopts (Phase 9f): the registry row
        // ships in every entry bundle and the driver mount re-applies the
        // recorded preset's faces on attach, so the former "the TUI runner
        // does not compose" refusal guarded a fact that no longer holds.
        // The header's preset rides back out so the footer names it from
        // the first frame (Phase 9h).
        let preset = adopt_session(&host, "s1", "/work", None, None, None).expect("preset adopts");
        assert_eq!(preset.as_deref(), Some("custom"));
        assert!(link.calls().iter().any(|(service, method, _)| {
            service == fr_wire::services::agent::SERVICE_NAME
                && *method == fr_wire::services::agent::METHOD_RESUME
        }));

        link.script(
            observe.0,
            observe.1,
            json!({"header": header(json!({"origin": "subagent"}))}),
        );
        let error = adopt_session(&host, "s1", "/work", None, None, None).expect_err("subagent");
        assert!(error.contains("subagent or forked"), "{error}");

        let mut no_cwd = header(json!({}));
        no_cwd.as_object_mut().expect("object").remove("cwd");
        link.script(observe.0, observe.1, json!({"header": no_cwd}));
        let error = adopt_session(&host, "s1", "/work", None, None, None).expect_err("cwd missing");
        assert!(error.contains("recorded no working directory"), "{error}");

        link.script(
            observe.0,
            observe.1,
            json!({"header": header(json!({"cwd": "/other"}))}),
        );
        let error =
            adopt_session(&host, "s1", "/work", None, None, None).expect_err("cwd mismatch");
        assert!(error.contains(r#"was recorded in "/other""#), "{error}");

        link.script(observe.0, observe.1, json!({"header": header(json!({}))}));
        adopt_session(&host, "s1", "/work", None, None, None).expect("adopted");
        assert!(link.calls().iter().any(|(service, method, _)| {
            service == fr_wire::services::agent::SERVICE_NAME
                && *method == fr_wire::services::agent::METHOD_RESUME
        }));
    }

    /// The adopted-session resume carries the configured route — the dsh
    /// resumer obligation: the driver seeds its first request from
    /// `AgentOptions` only, so a route-less resume fails the first turn
    /// with `has no provider/model` before any request is made (the TUI
    /// followup that never started a turn). Pins the resume payload
    /// fields against the headless runner's shape.
    #[test]
    fn adopt_session_resumes_with_the_configured_route() {
        let link = FakeLink::default();
        let host = HostLink::new(host_exports(&link));
        link.script(
            fr_wire::services::session_query::SERVICE_NAME,
            fr_wire::services::session_query::METHOD_OBSERVE,
            json!({"header": {
                "version": 4,
                "id": "s1",
                "createdAt": 0,
                "cwd": "/work",
                "isSeeded": false,
            }}),
        );
        adopt_session(
            &host,
            "s1",
            "/work",
            Some("deepseek-official"),
            Some("deepseek-flash"),
            Some("high"),
        )
        .expect("adopted");
        let resume = link
            .calls()
            .into_iter()
            .find(|(service, method, _)| {
                service == fr_wire::services::agent::SERVICE_NAME
                    && *method == fr_wire::services::agent::METHOD_RESUME
            })
            .expect("the resume call");
        assert_eq!(resume.2["provider"], "deepseek-official");
        assert_eq!(resume.2["model"], "deepseek-flash");
        assert_eq!(resume.2["reasoningEffort"], "high");
    }

    /// The TUI reads the default model selection through the
    /// `agent-default-model` service (the dsh `agentDefaultModel`), so a
    /// fresh session's create carries the row's route rather than no route at
    /// all (the W6-f defect).
    #[test]
    fn create_session_carries_the_default_model_selection() {
        let link = FakeLink::default();
        let host = HostLink::new(host_exports(&link));
        link.script(
            fr_wire::services::agent_default_model::SERVICE_NAME,
            fr_wire::services::agent_default_model::METHOD_CURRENT_SELECTION,
            json!({"provider": "deepseek-official", "model": "deepseek-flash", "reasoningEffort": "high"}),
        );
        link.script(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_CREATE,
            json!({"sessionId": "s-new"}),
        );
        let selection = read_default_model(&host);
        let provider = selection.get("provider").and_then(Value::as_str);
        let model_name = selection.get("model").and_then(Value::as_str);
        let effort = selection
            .get("reasoningEffort")
            .and_then(Value::as_str)
            .map(str::to_owned);
        create_session_with_preset(
            &host,
            "s-new",
            "/work",
            provider,
            model_name,
            effort.as_deref(),
            None,
        )
        .expect("created");
        let create = link
            .calls()
            .into_iter()
            .find(|(service, method, _)| {
                service == fr_wire::services::agent::SERVICE_NAME
                    && *method == fr_wire::services::agent::METHOD_CREATE
            })
            .expect("the create call");
        assert_eq!(create.2["provider"], "deepseek-official");
        assert_eq!(create.2["model"], "deepseek-flash");
        assert_eq!(create.2["reasoningEffort"], "high");
    }

    /// A fresh session carries the resolved default Agent preset in
    /// `meta.agentPreset` (the dsh `createAgent` meta arm), and the
    /// resolve call reads the registry's default with no id.
    #[test]
    fn create_session_carries_the_resolved_default_preset() {
        let link = FakeLink::default();
        let host = HostLink::new(host_exports(&link));
        link.script(
            fr_wire::services::agent_presets::SERVICE_NAME,
            fr_wire::services::agent_presets::METHOD_RESOLVE,
            json!({ "agentPreset": "standard" }),
        );
        link.script(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_CREATE,
            json!({ "sessionId": "s-new" }),
        );
        let preset = resolve_default_agent_preset(&host).expect("resolved");
        assert_eq!(preset, "standard");
        create_session_with_preset(&host, "s-new", "/work", None, None, None, Some(&preset))
            .expect("created");
        let calls = link.calls();
        let resolve = calls
            .iter()
            .find(|(service, method, _)| {
                service == fr_wire::services::agent_presets::SERVICE_NAME
                    && *method == fr_wire::services::agent_presets::METHOD_RESOLVE
            })
            .expect("the resolve call");
        assert_eq!(resolve.2, json!({}), "the default arm names no id");
        let create = calls
            .iter()
            .find(|(service, method, _)| {
                service == fr_wire::services::agent::SERVICE_NAME
                    && *method == fr_wire::services::agent::METHOD_CREATE
            })
            .expect("the create call");
        assert_eq!(create.2["meta"]["agentPreset"], "standard");
        assert_eq!(create.2["meta"]["cwd"], "/work");
    }

    /// A refused resolve leaves the session plain native: the create
    /// payload names no preset at all.
    #[test]
    fn create_session_without_a_preset_omits_the_meta_key() {
        let link = FakeLink::default();
        let host = HostLink::new(host_exports(&link));
        link.failures.lock().expect("failures").push((
            fr_wire::services::agent_presets::SERVICE_NAME.to_owned(),
            fr_wire::services::agent_presets::METHOD_RESOLVE,
        ));
        link.script(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_CREATE,
            json!({ "sessionId": "s-new" }),
        );
        assert!(resolve_default_agent_preset(&host).is_none());
        create_session_with_preset(&host, "s-new", "/work", None, None, None, None)
            .expect("created");
        let create = link
            .calls()
            .into_iter()
            .find(|(service, method, _)| {
                service == fr_wire::services::agent::SERVICE_NAME
                    && *method == fr_wire::services::agent::METHOD_CREATE
            })
            .expect("the create call");
        assert!(
            create.2["meta"].get("agentPreset").is_none(),
            "a plain session carries no preset key"
        );
    }

    /// A `/preset <id>` selection rides the registry write chain and
    /// answers the committed id; a refusal rides the error text verbatim
    /// so the loop's notice names the real cause.
    #[test]
    fn select_agent_preset_forwards_the_request_and_returns_the_committed_id() {
        let link = FakeLink::default();
        let host = HostLink::new(host_exports(&link));
        link.script(
            fr_wire::services::agent_presets::SERVICE_NAME,
            fr_wire::services::agent_presets::METHOD_SELECT,
            json!({ "agentPreset": "minimal" }),
        );
        let committed = select_agent_preset(&host, "s1", "minimal").expect("the selection commits");
        assert_eq!(committed, "minimal");
        let select = link
            .calls()
            .into_iter()
            .find(|(service, method, _)| {
                service == fr_wire::services::agent_presets::SERVICE_NAME
                    && *method == fr_wire::services::agent_presets::METHOD_SELECT
            })
            .expect("the select call");
        assert_eq!(select.2["agentId"], "s1");
        assert_eq!(select.2["agentPreset"], "minimal");
        // A refused selection surfaces the registry text verbatim.
        link.failures.lock().expect("failures").push((
            fr_wire::services::agent_presets::SERVICE_NAME.to_owned(),
            fr_wire::services::agent_presets::METHOD_SELECT,
        ));
        select_agent_preset(&host, "s1", "ptc").expect_err("the refusal surfaces");
    }

    /// `/clear` starts the same kind of session the boot create does: it
    /// re-resolves the default preset and carries it, rather than
    /// silently dropping to plain native.
    #[test]
    fn clear_session_carries_the_resolved_default_preset() {
        let link = FakeLink::default();
        let host = HostLink::new(host_exports(&link));
        link.script(
            fr_wire::services::agent_presets::SERVICE_NAME,
            fr_wire::services::agent_presets::METHOD_RESOLVE,
            json!({ "agentPreset": "standard" }),
        );
        // The create reply also rides the default echo (the freshly
        // minted id), so only the resolve is scripted.
        let mut model = Model::new("old", "/work");
        let mut session_id = "old".to_owned();
        clear_session(
            &host,
            &mut model,
            "/work",
            None,
            None,
            None,
            &mut session_id,
        )
        .expect("cleared");
        assert_ne!(session_id, "old", "a fresh session id");
        assert_eq!(model.agent_preset.as_deref(), Some("standard"));
        let calls = link.calls();
        let create = calls
            .iter()
            .find(|(service, method, _)| {
                service == fr_wire::services::agent::SERVICE_NAME
                    && *method == fr_wire::services::agent::METHOD_CREATE
            })
            .expect("the create call");
        assert_eq!(create.2["meta"]["agentPreset"], "standard");
        assert!(
            calls.iter().any(|(service, method, body)| {
                service == fr_wire::services::agent::SERVICE_NAME
                    && *method == fr_wire::services::agent::METHOD_DISPOSE
                    && body["sessionId"] == "old"
            }),
            "the abandoned agent scope is disposed"
        );
        assert!(
            calls.iter().any(|(service, method, body)| {
                service == fr_wire::services::session_persistence::SERVICE_NAME
                    && *method == fr_wire::services::session_persistence::METHOD_SESSION_DISPOSE
                    && body["id"] == "old"
            }),
            "the abandoned session handle is disposed"
        );
    }

    /// The roster read renders `(id, label)` rows in registry order, and a
    /// missing name falls back to the id.
    #[test]
    fn preset_roster_renders_id_and_label_rows() {
        let link = FakeLink::default();
        let host = HostLink::new(host_exports(&link));
        link.script(
            fr_wire::services::agent_presets::SERVICE_NAME,
            fr_wire::services::agent_presets::METHOD_ROSTER,
            json!({ "presets": [
                { "id": "standard", "name": "Standard", "isDefault": true },
                { "id": "ptc", "isDefault": false },
            ]}),
        );
        let rows = preset_roster(&host).expect("the roster reads");
        assert_eq!(
            rows,
            vec![
                ("standard".to_owned(), "Standard".to_owned()),
                ("ptc".to_owned(), "ptc".to_owned()),
            ]
        );
    }

    /// Absent route facts stay absent in the resume payload: the driver
    /// then fails the first request with the dsh error text instead of a
    /// fabricated route.
    #[test]
    fn adopt_session_omits_an_absent_route() {
        let link = FakeLink::default();
        let host = HostLink::new(host_exports(&link));
        link.script(
            fr_wire::services::session_query::SERVICE_NAME,
            fr_wire::services::session_query::METHOD_OBSERVE,
            json!({"header": {
                "version": 4,
                "id": "s1",
                "createdAt": 0,
                "cwd": "/work",
                "isSeeded": false,
            }}),
        );
        adopt_session(&host, "s1", "/work", None, None, None).expect("adopted");
        let resume = link
            .calls()
            .into_iter()
            .find(|(service, method, _)| {
                service == fr_wire::services::agent::SERVICE_NAME
                    && *method == fr_wire::services::agent::METHOD_RESUME
            })
            .expect("the resume call");
        assert!(resume.2.get("provider").is_none());
        assert!(resume.2.get("model").is_none());
        assert!(resume.2.get("reasoningEffort").is_none());
    }

    /// One persisted log slice with the timeline surfaces this slice
    /// exercises: a user prompt, an assistant text with one tool call, and
    /// the paired tool result.
    #[expect(
        dead_code,
        reason = "the adopted-timeline scenario exercises this slice through the tmux smoke chain; the unit arms use lighter fixtures"
    )]
    fn persisted_log_slice() -> Vec<Value> {
        let mut events: Vec<Value> = Vec::new();
        let mut push = |data: Value| {
            let mut event = json!({
                "type": "user/message",
                "seq": events.len() as u64 + 1,
                "time": 0,
                "data": data,
            });
            event["surfaceOp"] = json!("append");
            events.push(event);
        };
        push(json!({
            "id": "m1",
            "role": "user",
            "content": [{"type": "text", "text": "hello"}],
            "source": {"kind": "user"},
        }));
        push(json!({
            "turn": 1,
            "step": 1,
            "message": {
                "id": "m2",
                "role": "assistant",
                "content": [
                    {"type": "text", "text": "answer"},
                    {"type": "tool-call", "id": "c1", "name": "bash", "arguments": "{}"},
                ],
                "source": {"kind": "model", "provider": "deepseek-official", "model": "deepseek-flash"},
            },
            "stream": [],
        }));
        let call = json!({
            "turn": 1,
            "step": 1,
            "callId": "c1",
            "name": "bash",
            "arguments": "{}",
        });
        events.push(json!({"type": "tool/call", "seq": 3, "time": 0, "data": call}));
        let result = json!({
            "turn": 1,
            "step": 1,
            "message": {
                "id": "m3",
                "role": "tool",
                "content": [{"type": "text", "text": "ok"}],
                "source": {"kind": "tool", "callId": "c1"},
                "toolCallId": "c1",
            },
        });
        events.push(json!({"type": "tool/result", "seq": 4, "time": 0, "data": result}));
        events
    }

    #[test]
    fn backfill_read_failure_fails_the_launch() {
        let link = FakeLink::default();
        let host = HostLink::new(host_exports(&link));
        link.failures.lock().expect("failures").push((
            fr_wire::services::session_persistence::SERVICE_NAME.to_owned(),
            fr_wire::services::session_persistence::METHOD_SESSION_READ,
        ));
        let mut model = Model::new("s1", "/work");
        let error = crate::backfill::boot_backfill(&host, &mut model, Some("s1"))
            .expect_err("read failure must fail closed");
        assert!(error.contains("session cannot be loaded"), "{error}");
    }

    #[test]
    fn fresh_session_boot_skips_the_backfill_read() {
        let link = FakeLink::default();
        let host = HostLink::new(host_exports(&link));
        let mut model = Model::new("s1", "/work");
        crate::backfill::boot_backfill(&host, &mut model, None).expect("no read for a fresh boot");
        assert!(
            link.calls().iter().all(|(service, method, _)| !(service
                == fr_wire::services::session_persistence::SERVICE_NAME
                && *method == fr_wire::services::session_persistence::METHOD_SESSION_READ)),
            "a fresh boot must not touch the persistence read face"
        );
    }

    #[test]
    fn empty_adopted_log_boots_an_empty_timeline() {
        let link = FakeLink::default();
        let host = HostLink::new(host_exports(&link));
        link.script(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_READ,
            json!({"events": [], "total": 0}),
        );
        let mut model = Model::new("s1", "/work");
        crate::backfill::boot_backfill(&host, &mut model, Some("s1"))
            .expect("an empty log boots cleanly");
        assert_eq!(model.blocks.len(), 0);
    }

    #[test]
    fn route_preflight_rejects_unknown_provider() {
        let link = FakeLink::default();
        let host = HostLink::new(host_exports(&link));
        link.script(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_READ,
            json!({"events": [
                {
                    "type": "request/header",
                    "seq": 1,
                    "time": 0,
                    "data": {
                        "header": {
                            "config": {
                                "provider": "ghost-official",
                                "model": "ghost-model",
                            },
                        },
                        "reason": "initial",
                    },
                },
            ]}),
        );
        link.script(
            fr_wire::services::llm::SERVICE_NAME,
            fr_wire::services::llm::METHOD_LIST_PROVIDERS,
            json!({"providers": [{"id": "deepseek-official", "name": "DeepSeek"}]}),
        );
        let mut model = Model::new("s1", "/work");
        let error = crate::backfill::boot_backfill(&host, &mut model, Some("s1"))
            .expect_err("unregistered route must fail the launch");
        assert!(
            error.contains(
                "session is complete, but route is currently unavailable (ghost-official/ghost-model)"
            ),
            "{error}"
        );
    }

    #[test]
    fn route_preflight_skips_without_a_recorded_route() {
        let link = FakeLink::default();
        let host = HostLink::new(host_exports(&link));
        link.script(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_READ,
            json!({"events": [{
                "type": "user/message",
                "seq": 1,
                "time": 0,
                "data": {
                    "id": "m1",
                    "role": "user",
                    "content": [{"type": "text", "text": "hi"}],
                    "source": {"kind": "user"},
                },
                "surfaceOp": "append",
            }]}),
        );
        let mut model = Model::new("s1", "/work");
        crate::backfill::boot_backfill(&host, &mut model, Some("s1"))
            .expect("no recorded route skips the preflight");
        assert!(
            !link.calls().iter().any(|(service, method, _)| {
                service == fr_wire::services::llm::SERVICE_NAME
                    && *method == fr_wire::services::llm::METHOD_LIST_PROVIDERS
            }),
            "no route must not query the provider registry"
        );
    }

    #[test]
    fn header_shows_the_title_when_present() {
        let link = FakeLink::default();
        let host = HostLink::new(host_exports(&link));
        link.script(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_READ,
            json!({"events": []}),
        );
        link.script(
            fr_wire::services::session_title::SERVICE_NAME,
            fr_wire::services::session_title::METHOD_GET,
            json!({"snapshot": {"title": "my session", "messageSeqs": [1], "eventSeq": 2}}),
        );
        let mut model = Model::new("s1", "/work");
        crate::backfill::boot_backfill(&host, &mut model, Some("s1")).expect("title backfill");
        assert_eq!(model.title.as_deref(), Some("my session"));
    }

    #[test]
    fn header_stays_two_lines_without_a_title() {
        let link = FakeLink::default();
        let host = HostLink::new(host_exports(&link));
        link.script(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_READ,
            json!({"events": []}),
        );
        link.script(
            fr_wire::services::session_title::SERVICE_NAME,
            fr_wire::services::session_title::METHOD_GET,
            json!({}),
        );
        let mut model = Model::new("s1", "/work");
        crate::backfill::boot_backfill(&host, &mut model, Some("s1")).expect("empty title");
        assert!(model.title.is_none());
    }

    #[test]
    fn shift_tab_cycles_through_the_three_presets() {
        let link = FakeLink::default();
        let host = HostLink::new(host_exports(&link));
        let mut model = Model::new("s1", "/work");
        model.preset = "workspace-write".to_owned();
        for expected in ["danger-full-access", "read-only", "workspace-write"] {
            link.script(
                fr_wire::services::permission_presets::SERVICE_NAME,
                fr_wire::services::permission_presets::METHOD_COMMAND,
                json!({"kind": "success", "text": format!("preset {expected}")}),
            );
            assert_eq!(
                cycle_preset(&host, &mut model, "s1").as_deref(),
                Some(expected)
            );
            assert_eq!(model.preset, expected);
        }
        link.script(
            fr_wire::services::permission_presets::SERVICE_NAME,
            fr_wire::services::permission_presets::METHOD_COMMAND,
            json!({"kind": "error", "text": "refused"}),
        );
        assert_eq!(cycle_preset(&host, &mut model, "s1"), None);
        assert_eq!(
            model.preset, "workspace-write",
            "a refusal keeps the preset"
        );
    }

    #[test]
    fn approval_answers_ride_the_endpoint_replies() {
        for (code, expected) in [
            (KeyCode::Char('y'), json!({"answer": "allowed-once"})),
            (KeyCode::Char('a'), json!({"answer": "allowed-once"})),
            (KeyCode::Char('n'), json!({"answer": "rejected"})),
            (KeyCode::Esc, json!({"answer": "rejected"})),
        ] {
            let mut core = UiCore::new("s1", "/work", None, None);
            let (tx, rx) = channel();
            core.apply_ask(Ask {
                kind: AskKind::Approval {
                    agent: "s1".to_owned(),
                    tool: "bash".to_owned(),
                    kind: "command".to_owned(),
                    call_id: None,
                    subject: Some("cargo test".to_owned()),
                    reason: None,
                },
                reply: tx,
            });
            let _action = core.apply_key(key(code), 0);
            assert_eq!(rx.recv().expect("reply"), expected, "key {code:?}");
            assert!(core.model.approval.is_none());
            if code == KeyCode::Char('a') {
                assert_eq!(core.model.allow_session, vec!["cargo test".to_owned()]);
            }
        }

        // Up/Down + Enter selects the highlighted option.
        let mut core = UiCore::new("s1", "/work", None, None);
        let (tx, rx) = channel();
        core.apply_ask(Ask {
            kind: AskKind::Approval {
                agent: "s1".to_owned(),
                tool: "bash".to_owned(),
                kind: "command".to_owned(),
                call_id: None,
                subject: Some("cargo test".to_owned()),
                reason: None,
            },
            reply: tx,
        });
        core.apply_key(key(KeyCode::Down), 0);
        let _action = core.apply_key(key(KeyCode::Enter), 0);
        assert_eq!(rx.recv().expect("reply"), json!({"answer": "allowed-once"}));
        assert_eq!(core.model.allow_session, vec!["cargo test".to_owned()]);
    }

    #[test]
    fn ctrl_c_withdraws_the_ask_with_the_cancelled_word() {
        // The card footer promises "ctrl+c cancel request", and the tool
        // pipeline maps the `cancelled` word to a cancellation (not a
        // denial). Pinning the wire word — not merely the modal closing —
        // keeps the endpoint from regressing to `rejected`, which would
        // record a refusal the user never made.
        let mut core = UiCore::new("s1", "/work", None, None);
        let (tx, rx) = channel();
        core.apply_ask(Ask {
            kind: AskKind::Approval {
                agent: "s1".to_owned(),
                tool: "bash".to_owned(),
                kind: "command".to_owned(),
                call_id: None,
                subject: Some("cargo test".to_owned()),
                reason: None,
            },
            reply: tx,
        });
        assert!(core.model.approval.is_some(), "the card parks");
        core.apply_key(ctrl('c'), 0);
        assert!(core.model.approval.is_none(), "the card closes");
        assert_eq!(rx.recv().expect("reply"), json!({"answer": "cancelled"}));
        assert!(
            core.model.allow_session.is_empty(),
            "a withdrawal grants nothing"
        );
    }

    #[test]
    fn a_voided_ask_answers_into_a_notice_instead_of_silently_dying() {
        let mut core = UiCore::new("s1", "/work", None, None);
        // The modal parks; the waiter side then leaves (the budget fired)
        // and drops its receiver, so the reply lane is closed.
        let (tx, rx) = channel();
        core.apply_ask(Ask {
            kind: AskKind::Approval {
                agent: "s1".to_owned(),
                tool: "bash".to_owned(),
                kind: "command".to_owned(),
                call_id: None,
                subject: Some("cargo test".to_owned()),
                reason: None,
            },
            reply: tx,
        });
        assert!(core.model.approval.is_some());
        drop(rx);
        let _action = core.apply_key(key(KeyCode::Char('y')), 0);
        assert!(core.model.approval.is_none(), "the modal still closes");
        assert!(
            core.model.blocks.iter().any(|block| matches!(
                block,
                Block::Notice(notice) if notice.text.contains("voided")
            )),
            "the dropped decision must surface as a notice, not vanish"
        );

        // The question path surfaces the same way.
        let (tx, rx) = channel();
        core.apply_ask(Ask {
            kind: AskKind::Question {
                agent: Some("s1".to_owned()),
                call_id: None,
                questions: vec![crate::model::QuestionView {
                    id: "q1".to_owned(),
                    header: None,
                    question: "Pick".to_owned(),
                    detail: None,
                    options: vec![],
                    multi_select: false,
                    approve: None,
                    plan_review: false,
                }],
            },
            reply: tx,
        });
        drop(rx);
        let _action = core.apply_key(key(KeyCode::Esc), 0);
        assert!(
            core.model.blocks.iter().any(|block| matches!(
                block,
                Block::Notice(notice) if notice.text.contains("voided")
            )),
            "the dropped cancellation must surface as a notice too"
        );
    }

    #[test]
    fn question_answers_and_cancellation_ride_the_endpoint_replies() {
        let mut core = UiCore::new("s1", "/work", None, None);
        let (tx, rx) = channel();
        core.apply_ask(Ask {
            kind: AskKind::Question {
                agent: Some("s1".to_owned()),
                call_id: None,
                questions: vec![crate::model::QuestionView {
                    id: "q1".to_owned(),
                    header: None,
                    question: "Pick".to_owned(),
                    detail: None,
                    options: vec![crate::model::QuestionOptionView {
                        label: "Red".to_owned(),
                        description: None,
                    }],
                    multi_select: false,
                    approve: None,
                    plan_review: false,
                }],
            },
            reply: tx,
        });
        let _action = core.apply_key(key(KeyCode::Char('1')), 0);
        let reply = rx.recv().expect("answer batch");
        assert_eq!(reply.pointer("/answers/0/selected/0"), Some(&json!("Red")));
        assert!(core.model.question.is_none());

        let (tx, cancelled) = channel();
        core.apply_ask(Ask {
            kind: AskKind::Question {
                agent: Some("s1".to_owned()),
                call_id: None,
                questions: vec![crate::model::QuestionView {
                    id: "q1".to_owned(),
                    header: None,
                    question: "Pick".to_owned(),
                    detail: None,
                    options: vec![],
                    multi_select: false,
                    approve: None,
                    plan_review: false,
                }],
            },
            reply: tx,
        });
        let _action = core.apply_key(key(KeyCode::Esc), 0);
        assert_eq!(
            cancelled.recv().expect("cancel reply"),
            json!({"cancelled": true})
        );
    }

    #[test]
    fn approval_subject_resolves_without_the_tool_card() {
        let mut core = UiCore::new("s1", "/work", None, None);
        let (tx, rx) = channel();
        let ask = Ask {
            kind: AskKind::Approval {
                agent: "s1".to_owned(),
                tool: "bash".to_owned(),
                kind: "command".to_owned(),
                call_id: Some("c1".to_owned()),
                subject: Some("echo smoke-two --more".to_owned()),
                reason: None,
            },
            reply: tx,
        };
        assert!(core.try_apply_ask(ask).is_none());
        let dialog = core
            .model
            .approval
            .as_ref()
            .expect("modal from the subject");
        assert_eq!(dialog.command, "echo smoke-two --more");
        assert_eq!(
            core.apply_key(key(KeyCode::Char('a')), 0),
            KeyAction::AnswerApproval(ApprovalChoice::AllowedSession)
        );
        assert_eq!(rx.recv().expect("reply"), json!({"answer": "allowed-once"}));
        assert_eq!(
            core.model.allow_session,
            vec!["echo smoke-two --more".to_owned()]
        );

        // A same-prefix command skips the modal next time.
        core.model.approval = None;
        let (tx, skipped) = channel();
        let ask = Ask {
            kind: AskKind::Approval {
                agent: "s1".to_owned(),
                tool: "bash".to_owned(),
                kind: "command".to_owned(),
                call_id: Some("c2".to_owned()),
                subject: Some("echo smoke-two --more again".to_owned()),
                reason: None,
            },
            reply: tx,
        };
        assert!(core.try_apply_ask(ask).is_none());
        assert!(
            core.model.approval.is_none(),
            "the prefix hits the allowlist"
        );
        assert_eq!(
            skipped.recv().expect("reply"),
            json!({"answer": "allowed-once"})
        );
    }

    #[test]
    fn a_deferred_approval_resolves_once_the_tool_card_folds() {
        let mut core = UiCore::new("s1", "/work", None, None);
        let (tx, rx) = channel();
        let ask = Ask {
            kind: AskKind::Approval {
                agent: "s1".to_owned(),
                tool: "bash".to_owned(),
                kind: "command".to_owned(),
                call_id: Some("c1".to_owned()),
                subject: None,
                reason: None,
            },
            reply: tx,
        };
        let deferred = core.try_apply_ask(ask).expect("the card is missing yet");
        assert!(core.model.approval.is_none());
        core.apply_bus(BusEvent::SessionEvent {
            session_id: "s1".to_owned(),
            event: SessionEvent {
                seq: SessionSeq::new(1).expect("seq"),
                time: 1,
                data: SessionEventData::ToolCall(ToolCallData {
                    turn: 1,
                    step: 1,
                    call_id: ToolCallId("c1".to_owned()),
                    name: "bash".to_owned(),
                    arguments: json!({"command": "echo smoke-two --more"}).to_string(),
                    extra: RawObject::new(),
                }),
                ignorable: None,
                surface_op: None,
                source_event_seqs: None,
            },
        });
        assert!(core.try_apply_ask(deferred).is_none());
        let dialog = core.model.approval.as_ref().expect("modal after the fold");
        assert_eq!(dialog.command, "echo smoke-two --more");

        // The session allowlist prefix skips the modal next time.
        core.model.approval = None;
        core.model.allow_session = vec!["echo smoke-two".to_owned()];
        let (tx, rx_skip) = channel();
        let ask = Ask {
            kind: AskKind::Approval {
                agent: "s1".to_owned(),
                tool: "bash".to_owned(),
                kind: "command".to_owned(),
                call_id: Some("c1".to_owned()),
                subject: None,
                reason: None,
            },
            reply: tx,
        };
        assert!(core.try_apply_ask(ask).is_none());
        assert!(core.model.approval.is_none());
        assert_eq!(
            rx_skip.recv().expect("reply"),
            json!({"answer": "allowed-once"})
        );
        assert!(rx.try_recv().is_err(), "the deferred reply lane is unused");
    }

    #[test]
    fn completion_file_walk_is_bounded_and_skips_build_output() {
        let root = std::env::temp_dir().join(format!("fr-tui-completion-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("src")).expect("src dir");
        std::fs::create_dir_all(root.join("target")).expect("target dir");
        std::fs::create_dir_all(root.join(".git")).expect("git dir");
        std::fs::write(root.join("src/main.rs"), "fn main() {}").expect("src file");
        std::fs::write(root.join("README.md"), "# readme").expect("readme");
        std::fs::write(root.join("target/skip.rs"), "skip").expect("target file");
        std::fs::write(root.join(".git/skip"), "skip").expect("git file");

        let paths = collect_project_paths(&root);
        assert!(paths.contains(&"src/main.rs".to_owned()));
        assert!(paths.contains(&"README.md".to_owned()));
        assert!(paths.contains(&"src/".to_owned()));
        assert!(!paths.iter().any(|path| path.starts_with("target/")));
        assert!(!paths.iter().any(|path| path.starts_with(".git/")));
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    /// Removes the fixture root even when an assertion panics: a leaked
    /// temp directory fails the workspace residue gate on every later run.
    struct TempRoot(std::path::PathBuf);
    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_directory_query_lists_its_direct_children() {
        // The reported `@doc/` defect shape: the directory-level route reads
        // the LIVE directory, so its files surface no matter how the
        // whole-tree index is budgeted.
        let root = std::env::temp_dir().join(format!("fr-tui-at-dir-{}", uuid::Uuid::new_v4()));
        let _root_guard = TempRoot(root.clone());
        std::fs::create_dir_all(root.join("doc/deep/nested")).expect("nested dir");
        std::fs::write(root.join("doc/prd.md"), "prd").expect("doc file");
        std::fs::write(root.join("doc/binding-audit.md"), "audit").expect("second doc file");
        std::fs::write(root.join("doc/deep/nested/inner.rs"), "x").expect("deep file");
        std::fs::write(root.join("doc/.hidden.md"), "h").expect("hidden file");

        let items = file_completion_items(&root, "doc/");
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert!(labels.contains(&"doc/prd.md"), "{labels:?}");
        assert!(labels.contains(&"doc/binding-audit.md"), "{labels:?}");
        assert!(labels.contains(&"doc/deep/"), "{labels:?}");
        assert!(
            !labels.contains(&"doc/.hidden.md"),
            "a hidden child stays behind a dotless fragment: {labels:?}"
        );
        assert!(
            labels.iter().all(|label| label.starts_with("doc/")),
            "only direct children, never deeper rows: {labels:?}"
        );
        // The no-slash form decides the ROUTE split: `doc` rides the bare
        // BFS index, ranks the directory ahead of its file (the dsh tie
        // chain), and never lists deeper rows.
        let bare = file_completion_items(&root, "doc");
        let bare_labels: Vec<&str> = bare.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(bare_labels.first(), Some(&"doc/"), "{bare_labels:?}");
        assert!(
            bare_labels.contains(&"doc/prd.md"),
            "the bare route still reaches the file: {bare_labels:?}"
        );
        assert!(
            bare_labels.last() == Some(&"doc/deep/nested/inner.rs"),
            "the deep row ranks LAST (deeper = longer = weaker tie chain): {bare_labels:?}"
        );
        // The hidden opt-in: a fragment starting with a dot sees dotfiles.
        let hidden_items = file_completion_items(&root, "doc/.h");
        assert!(
            hidden_items
                .iter()
                .any(|item| item.label == "doc/.hidden.md"),
            "{:?}",
            hidden_items
                .iter()
                .map(|item| &item.label)
                .collect::<Vec<_>>()
        );
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn deep_files_survive_the_candidate_universe_budget() {
        // The second half of the reported defect: a bare-word query ranks
        // the BFS index, where a shallow directory flood must not starve
        // deep files, and build/VCS names are never traversed.
        let root = std::env::temp_dir().join(format!("fr-tui-at-deep-{}", uuid::Uuid::new_v4()));
        let _root_guard = TempRoot(root.clone());
        let deep = root.join("a/b/c/d/e/f");
        std::fs::create_dir_all(&deep).expect("deep tree");
        std::fs::create_dir_all(root.join("target")).expect("build dir");
        std::fs::write(deep.join("needle.rs"), "n").expect("deep file");
        std::fs::write(root.join("target/needle.rs"), "t").expect("excluded twin");
        let items = file_completion_items(&root, "needle");
        assert_eq!(
            items
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            vec!["a/b/c/d/e/f/needle.rs"],
            "the deep file ranks through the bare-word route"
        );
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn a_directory_query_never_escapes_the_root() {
        let root = std::env::temp_dir().join(format!("fr-tui-at-esc-{}", uuid::Uuid::new_v4()));
        let _root_guard = TempRoot(root.clone());
        std::fs::create_dir_all(root.join("doc")).expect("doc dir");
        std::fs::write(root.join("doc/inside.md"), "i").expect("inside file");
        std::fs::write(std::env::temp_dir().join("fr-tui-escape-canary"), "outside")
            .expect("outside file");
        let items = file_completion_items(&root, "../");
        assert!(
            items.is_empty(),
            "a parent escape lists nothing: {:?}",
            items.iter().map(|item| &item.label).collect::<Vec<_>>()
        );
        let inside = file_completion_items(&root, "doc/");
        assert!(inside.iter().any(|item| item.label == "doc/inside.md"));
        std::fs::remove_dir_all(&root).expect("cleanup");
        let _ = std::fs::remove_file(std::env::temp_dir().join("fr-tui-escape-canary"));
    }

    #[test]
    fn details_ranks_in_the_slash_completion() {
        let row = local_command_row(
            "details",
            "Select tool-card visibility and reasoning display",
            "det",
        )
        .expect("the local row ranks");
        assert_eq!(row.1, "/details");
        assert_eq!(row.2, "Select tool-card visibility and reasoning display");
        // An unrelated query hides the entry (the same fuzzy gate as the
        // service rows).
        assert!(
            local_command_row(
                "details",
                "Select tool-card visibility and reasoning display",
                "compact",
            )
            .is_none()
        );
    }

    /// The `/` menu lists user-invocable skills next to the commands, and the
    /// same fuzzy gate ranks them — so `/ru` finds `rust-guidelines` instead
    /// of requiring the full name.
    #[test]
    fn skills_rank_in_the_slash_completion_through_the_fuzzy_gate() {
        let link = FakeLink::default();
        let host = HostLink::new(host_exports(&link));
        let script_catalog = || {
            link.script(
                fr_wire::services::commands::SERVICE_NAME,
                fr_wire::services::commands::METHOD_LIST,
                json!({"commands": [
                    {"name": "compact", "description": "Compact older conversation history"},
                ]}),
            );
            link.script(
                fr_wire::services::skills::SERVICE_NAME,
                fr_wire::services::skills::METHOD_LIST,
                json!({"skills": [
                    {"name": "rust-guidelines", "description": "Rust discipline", "whenToUse": null},
                    {"name": "rust-concurrency", "description": "Concurrency", "whenToUse": null},
                    {"name": "demo", "description": "demo skill", "whenToUse": null},
                ]}),
            );
        };

        script_catalog();
        let (items, diagnostic) = command_completion_items(&host, "s1", "");
        assert!(diagnostic.is_none(), "a healthy catalog reports nothing");
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert!(labels.contains(&"/rust-guidelines"), "{labels:?}");
        assert!(labels.contains(&"/demo"), "{labels:?}");
        assert!(labels.contains(&"/compact"), "{labels:?}");

        // A partial query must still surface the skill: this is the face the
        // operator actually types.
        script_catalog();
        let (items, _) = command_completion_items(&host, "s1", "ru");
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert!(labels.contains(&"/rust-guidelines"), "{labels:?}");
        assert!(labels.contains(&"/rust-concurrency"), "{labels:?}");
        assert!(!labels.contains(&"/demo"), "fuzzy gate filters: {labels:?}");
    }

    /// A refusing skills selector is reported instead of silently shrinking
    /// the menu: the same wire break that hid every skill had no diagnostic.
    #[test]
    fn a_refused_skill_catalog_is_reported_not_swallowed() {
        let link = FakeLink::default();
        let host = HostLink::new(host_exports(&link));
        link.script(
            fr_wire::services::commands::SERVICE_NAME,
            fr_wire::services::commands::METHOD_LIST,
            json!({"commands": [{"name": "compact", "description": "Compact"}]}),
        );
        link.failures.lock().expect("failures").push((
            fr_wire::services::skills::SERVICE_NAME.to_owned(),
            fr_wire::services::skills::METHOD_LIST,
        ));

        let (items, diagnostic) = command_completion_items(&host, "s1", "");
        let diagnostic = diagnostic.expect("the refusal is reported");
        assert!(diagnostic.contains("skill catalog"), "{diagnostic}");
        // The command rows survive the skills refusal: one broken selector
        // must not empty the whole menu.
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert!(labels.contains(&"/compact"), "{labels:?}");
    }

    #[test]
    fn the_local_command_table_covers_clear_and_exit() {
        // The menu must advertise every local command, or an operator cannot
        // discover it; the settle face is the authority on what is local, so
        // each table row must be consumed by it.
        for (name, description) in LOCAL_COMMANDS {
            let line = format!("/{name}");
            let mut model = Model::new("s", "/tmp");
            let mut forwarded = 0;
            let (disposition, _) = settle_command_line(&mut model, &line, |_| forwarded += 1);
            assert_eq!(
                disposition,
                CommandDisposition::Consumed,
                "/{name} is advertised but not local"
            );
            assert_eq!(forwarded, 0, "/{name} must not reach the commands service");
            assert_ne!(*description, "");
        }
    }

    #[test]
    fn clear_and_exit_appear_in_the_slash_menu() {
        for query in ["cl", "cle", "ex", "exi"] {
            assert!(
                LOCAL_COMMANDS
                    .iter()
                    .any(|(name, _)| local_command_row(name, "", query).is_some()),
                "no local row ranks for {query:?}"
            );
        }
        let clear =
            local_command_row("clear", "Start a new conversation", "cl").expect("clear ranks");
        assert_eq!(clear.1, "/clear");
        let exit = local_command_row("exit", "Exit Fly Rafter", "ex").expect("exit ranks");
        assert_eq!(exit.1, "/exit");
    }

    #[test]
    fn export_writes_the_canonical_log_the_persistence_owner_renders() {
        let link = FakeLink::default();
        let canonical = "{\"type\":\"session\",\"version\":4,\"id\":\"s-export\"}TRAILING";
        link.script(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
            json!({ "text": canonical.replace("TRAILING", "\n") }),
        );
        let exports = host_exports(&link);
        let host = HostLink::new(exports);
        let model = Model::new("s-export", "/work");
        let (notice, ok) = export_session(&host, &model);
        let root = std::env::temp_dir().join("fr-session-s-export");
        let path = root.join("session.v4.jsonl");
        let text = std::fs::read_to_string(&path).expect("the export file exists");
        let _ = std::fs::remove_dir_all(&root);
        assert!(ok, "{notice}");
        assert_eq!(
            text,
            canonical.replace("TRAILING", "\n"),
            "the written bytes are exactly the persistence owner's canonical text"
        );
        // The TUI never rebuilds the header itself: it must ask the
        // persistence owner for the export selector, not the cold read. The
        // lineage walk is the only other call an attachment-free export makes.
        assert_eq!(
            link.calls(),
            vec![
                (
                    fr_wire::services::session_persistence::SERVICE_NAME.to_owned(),
                    fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
                    json!({ "id": "s-export" }),
                ),
                (
                    fr_wire::services::subagents::SERVICE_NAME.to_owned(),
                    fr_wire::services::subagents::METHOD_LIST_DESCENDANTS,
                    json!({ "rootSessionId": "s-export" }),
                ),
            ],
            "the export rides the canonical-text selector and the lineage walk"
        );
    }

    /// The sanitized segment is what the directory actually lands under: an
    /// id carrying `../` never writes outside the temp directory.
    #[test]
    fn export_lands_under_the_sanitized_segment() {
        let link = FakeLink::default();
        link.script(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
            json!({ "text": "{\"type\":\"session\"}\n" }),
        );
        let exports = host_exports(&link);
        let host = HostLink::new(exports);
        let model = Model::new("../../escape", "/work");
        let (notice, ok) = export_session(&host, &model);
        let sanitized = std::env::temp_dir().join("fr-session-______escape");
        let escaped = std::env::temp_dir().join("../../escape");
        let landed =
            std::fs::read_to_string(sanitized.join("session.v4.jsonl")).expect("sanitized log");
        let _ = std::fs::remove_dir_all(&sanitized);
        assert!(ok, "{notice}");
        assert_eq!(landed, "{\"type\":\"session\"}\n");
        assert!(
            !escaped.exists(),
            "an id carrying dot segments never writes outside the temp directory"
        );
    }

    #[test]
    fn export_keeps_the_session_when_the_persistence_face_refuses() {
        let link = FakeLink::default();
        link.failures.lock().expect("failures").push((
            fr_wire::services::session_persistence::SERVICE_NAME.to_owned(),
            fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
        ));
        let exports = host_exports(&link);
        let host = HostLink::new(exports);
        let model = Model::new("s-nolog", "/work");
        let (notice, ok) = export_session(&host, &model);
        assert!(!ok, "{notice}");
        assert!(notice.contains("Export failed"), "{notice}");
        assert!(
            !std::env::temp_dir().join("fr-session-s-nolog").exists(),
            "a refused export must not leave a partial tree"
        );
    }

    /// The archive is the dsh layout: descendant logs under
    /// `subagents/<id>/`, referenced images under `media/`, and referenced
    /// files under `files/<prefix>/<digest>/`.
    #[test]
    fn export_writes_descendant_logs_under_their_own_directories() {
        let link = FakeLink::default();
        link.script(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
            json!({ "text": "{\"type\":\"session\",\"version\":4,\"id\":\"s-tree\"}\n" }),
        );
        link.script(
            fr_wire::services::subagents::SERVICE_NAME,
            fr_wire::services::subagents::METHOD_LIST_DESCENDANTS,
            json!({ "entries": [
                { "kind": "child", "id": "child-1", "label": "c", "status": "inactive" },
                { "kind": "diagnostic", "id": "broken", "reason": "unavailable" },
                { "kind": "child", "id": "child-2", "label": "d", "status": "inactive" },
            ] }),
        );
        for id in ["child-1", "child-2"] {
            link.script(
                fr_wire::services::session_persistence::SERVICE_NAME,
                fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
                json!({ "text": format!("{{\"type\":\"session\",\"id\":\"{id}\"}}\n") }),
            );
        }
        let exports = host_exports(&link);
        let host = HostLink::new(exports);
        let model = Model::new("s-tree", "/work");
        let (notice, ok) = export_session(&host, &model);
        let root = std::env::temp_dir().join("fr-session-s-tree");
        let child_log = std::fs::read_to_string(
            root.join("subagents")
                .join("child-1")
                .join("session.v4.jsonl"),
        )
        .expect("the descendant log lands under its own directory");
        let second = root
            .join("subagents")
            .join("child-2")
            .join("session.v4.jsonl");
        let second_exists = second.is_file();
        let diagnostic_exists = root.join("subagents").join("broken").exists();
        let _ = std::fs::remove_dir_all(&root);
        assert!(ok, "{notice}");
        assert_eq!(
            child_log, "{\"type\":\"session\",\"id\":\"child-1\"}\n",
            "the descendant log is the canonical text"
        );
        assert!(second_exists, "every child row exports its own log");
        assert!(notice.contains("3 log(s)"), "{notice}");
        assert!(
            !diagnostic_exists,
            "a diagnostic row is not a session and exports no log"
        );
    }

    /// Every attachment a log references lands under its dsh path, read
    /// through the attachments face with integrity verification.
    #[test]
    fn export_writes_referenced_images_and_files() {
        let link = FakeLink::default();
        let image_id = "sha256:aa11";
        let file_digest = "ab".repeat(32);
        let file_id = format!("sha256:{file_digest}");
        let user_event = json!({
            "type": "user/message",
            "seq": 0,
            "time": 1,
            "data": {
                "content": [
                    { "type": "text", "text": "look" },
                    {
                        "type": "image",
                        "attachment": {
                            "attachmentId": image_id,
                            "mediaType": "image/png",
                            "bytes": 4,
                            "width": 1,
                            "height": 1,
                        },
                    },
                    {
                        "type": "file",
                        "attachment": {
                            "attachmentId": file_id,
                            "name": "notes.txt",
                            "bytes": 7,
                        },
                    },
                ],
            },
        });
        link.script(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
            json!({ "text": format!(
                "{{\"type\":\"session\",\"version\":4,\"id\":\"s-att\"}}\n{}\n",
                serde_json::to_string(&user_event).expect("json")
            ) }),
        );
        link.script(
            fr_wire::services::attachments::SERVICE_NAME,
            fr_wire::services::attachments::METHOD_READ_IMAGE,
            json!({
                "ref": {
                    "attachmentId": image_id,
                    "mediaType": "image/png",
                    "bytes": 4,
                    "width": 1,
                    "height": 1,
                },
                "data": fr_wire::base64::encode_base64(b"\x89PNG"),
            }),
        );
        link.script(
            fr_wire::services::attachments::SERVICE_NAME,
            fr_wire::services::attachments::METHOD_READ_FILE,
            json!({
                "ref": { "attachmentId": file_id, "name": "notes.txt", "bytes": 7 },
                "data": fr_wire::base64::encode_base64(b"payload"),
            }),
        );
        let exports = host_exports(&link);
        let host = HostLink::new(exports);
        let model = Model::new("s-att", "/work");
        let (notice, ok) = export_session(&host, &model);
        let root = std::env::temp_dir().join("fr-session-s-att");
        let image = std::fs::read(root.join("media").join(format!("{image_id}.png")))
            .expect("the referenced image lands under media");
        let file = std::fs::read(
            root.join("files")
                .join("ab")
                .join(&file_digest)
                .join("notes.txt"),
        )
        .expect("the referenced file lands under files");
        let _ = std::fs::remove_dir_all(&root);
        assert!(ok, "{notice}");
        assert_eq!(image, b"\x89PNG");
        assert_eq!(file, b"payload");
        assert!(notice.contains("1 image(s)"), "{notice}");
        assert!(notice.contains("1 file(s)"), "{notice}");
    }

    /// A descendant whose log cannot be read aborts the export: a silent
    /// hole in an archive is worse than a refusal.
    #[test]
    fn export_refuses_when_a_descendant_log_is_unreadable() {
        let link = FakeLink::default();
        link.script(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
            json!({ "text": "{\"type\":\"session\"}\n" }),
        );
        link.script(
            fr_wire::services::subagents::SERVICE_NAME,
            fr_wire::services::subagents::METHOD_LIST_DESCENDANTS,
            json!({ "entries": [{ "kind": "child", "id": "gone", "label": "g", "status": "inactive" }] }),
        );
        link.script(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
            json!({}),
        );
        let exports = host_exports(&link);
        let host = HostLink::new(exports);
        let model = Model::new("s-hole", "/work");
        let (notice, ok) = export_session(&host, &model);
        let root = std::env::temp_dir().join("fr-session-s-hole");
        let _ = std::fs::remove_dir_all(&root);
        assert!(!ok, "{notice}");
        assert!(notice.contains("subagent \"gone\""), "{notice}");
    }

    /// A referenced attachment the store refuses never exports forged bytes:
    /// the archive fails loudly instead of writing a short or empty entry.
    #[test]
    fn export_refuses_when_a_referenced_attachment_is_unreadable() {
        let link = FakeLink::default();
        let file_id = format!("sha256:{}", "cd".repeat(32));
        let user_event = json!({
            "type": "user/message",
            "seq": 0,
            "time": 1,
            "data": {
                "content": [{
                    "type": "file",
                    "attachment": { "attachmentId": file_id, "name": "gone.bin", "bytes": 3 },
                }],
            },
        });
        link.script(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_PERSISTED_EXPORT_TEXT,
            json!({ "text": format!(
                "{{\"type\":\"session\"}}\n{}\n",
                serde_json::to_string(&user_event).expect("json")
            ) }),
        );
        // No script for METHOD_READ_FILE: the fake answers `{}`, which has
        // no `data` field, so the read is a refusal.
        let exports = host_exports(&link);
        let host = HostLink::new(exports);
        let model = Model::new("s-badfile", "/work");
        let (notice, ok) = export_session(&host, &model);
        let root = std::env::temp_dir().join("fr-session-s-badfile");
        let _ = std::fs::remove_dir_all(&root);
        assert!(!ok, "{notice}");
        assert!(notice.contains("could not be read"), "{notice}");
    }

    /// A host-controlled session id cannot shape the export path: every
    /// character outside `[A-Za-z0-9_-]` becomes `_`, so `../` and
    /// separators stay inside the temp directory (the dsh
    /// `safeSessionIdSegment` rule).
    #[test]
    fn export_path_segment_neutralizes_untrusted_ids() {
        assert_eq!(export_path_segment("s-export"), "s-export");
        assert_eq!(export_path_segment("abc_123-XYZ"), "abc_123-XYZ");
        // Dots and separators are both neutralized: `..` cannot survive as
        // a parent-directory hop.
        assert_eq!(export_path_segment("../../etc/passwd"), "______etc_passwd");
        assert_eq!(export_path_segment("a/b\\c"), "a_b_c");
        assert_eq!(export_path_segment(""), "");
    }

    /// The Frames filter is keyed on the batch's session: a subagent
    /// child's stream never folds into the parent's live buffer.
    #[test]
    fn coalesce_merges_only_adjacent_same_session_frames() {
        use fr_agent_loop::assistant_stream::AssistantStreamFrame;
        use fr_wire::stream::{KnownStreamChunk, StreamChunk};
        let chunk = |text: &str| AssistantStreamFrame::Chunk {
            attempt_id: fr_wire::ids::LlmAttemptId::new("a"),
            revision: 1,
            index: 0,
            time: 1,
            chunk: Box::new(StreamChunk::Known(KnownStreamChunk::TextDelta {
                index: 0,
                text: text.to_owned(),
            })),
        };
        let frames = |text: &str| BusEvent::Frames {
            session_id: "s".to_owned(),
            frames: Box::new(vec![chunk(text)]),
        };
        let frame_count = |event: &BusEvent| match event {
            BusEvent::Frames { frames, .. } => frames.len(),
            _ => 0,
        };
        // Two same-session batches merge into one entry, in order.
        let mut tail = frames("one");
        assert!(coalesce_bus(&mut tail, frames("two")).is_none());
        let BusEvent::Frames { frames: merged, .. } = &tail else {
            panic!("frames");
        };
        assert_eq!(merged.len(), 2, "adjacent same-session frames merge");
        // A different session never merges.
        let mut tail = frames("one");
        let other = BusEvent::Frames {
            session_id: "t".to_owned(),
            frames: Box::new(vec![chunk("two")]),
        };
        assert!(
            coalesce_bus(&mut tail, other).is_some(),
            "foreign session stays separate"
        );
        assert_eq!(
            frame_count(&tail),
            1,
            "the tail is untouched on a foreign session"
        );
        // A non-frame event never merges into a frame tail.
        let mut tail = frames("one");
        let status = BusEvent::Status {
            session_id: "s".to_owned(),
            status: "idle".to_owned(),
        };
        assert!(
            coalesce_bus(&mut tail, status).is_some(),
            "a status never merges"
        );
        assert_eq!(frame_count(&tail), 1, "the frame tail is untouched");
    }

    #[test]
    fn frames_from_a_foreign_session_never_reach_the_parent_view() {
        use fr_agent_loop::assistant_stream::AssistantStreamFrame;
        use fr_wire::stream::{KnownStreamChunk, StreamChunk};
        let mut core = UiCore::new("parent", "/work", None, None);
        let chunk = |text: &str, attempt: &str| AssistantStreamFrame::Chunk {
            attempt_id: fr_wire::ids::LlmAttemptId::new(attempt),
            revision: 1,
            index: 0,
            time: 1_700_000_000_000,
            chunk: Box::new(StreamChunk::Known(KnownStreamChunk::ReasoningDelta {
                index: 0,
                text: text.to_owned(),
            })),
        };
        // A child's whole attempt lands first: no parent view exists yet,
        // so its Start must not open one either.
        core.apply_bus(BusEvent::Frames {
            session_id: "child".to_owned(),
            frames: Box::new(vec![
                AssistantStreamFrame::Start {
                    attempt_id: fr_wire::ids::LlmAttemptId::new("child:1"),
                    revision: 1,
                    turn: 1,
                    step: 1,
                },
                chunk("child reasoning", "child:1"),
            ]),
        });
        assert!(
            core.model.stream.is_none(),
            "a foreign session's Start must not open the parent's buffer"
        );
        // The parent's own frames still flow.
        core.apply_bus(BusEvent::Frames {
            session_id: "parent".to_owned(),
            frames: Box::new(vec![
                AssistantStreamFrame::Start {
                    attempt_id: fr_wire::ids::LlmAttemptId::new("parent:1"),
                    revision: 1,
                    turn: 1,
                    step: 1,
                },
                chunk("parent reasoning", "parent:1"),
            ]),
        });
        let stream = core
            .model
            .stream
            .as_ref()
            .expect("the parent buffer opened");
        assert_eq!(stream.reasoning, "parent reasoning");
        assert!(
            !stream.reasoning.contains("child"),
            "the child's deltas never joined the parent buffer"
        );
    }

    #[test]
    fn show_reasoning_config_resolves_with_the_default() {
        assert!(resolve_show_reasoning(None));
        assert!(resolve_show_reasoning(Some(&json!({}))));
        assert!(resolve_show_reasoning(Some(
            &json!({"show-reasoning": true})
        )));
        assert!(!resolve_show_reasoning(Some(
            &json!({"show-reasoning": false})
        )));
        // A non-boolean keeps the default (the rail rejects it at assembly).
        assert!(resolve_show_reasoning(Some(
            &json!({"show-reasoning": "yes"})
        )));
    }
    /// The facts document (app/model/entryConfig) gates show-reasoning from
    /// the DECLARED row config preserved under `entryConfig` — the host
    /// overwrites the slot config wholesale, so reading the raw config
    /// would always answer true and defeat the spec's
    /// "初值 = TUI 行 config 键 show-reasoning" MUST (foundation.md
    /// item 13). A bare config document (no `app` key) is used as-is.
    #[test]
    fn setup_reads_show_reasoning_from_entry_config_section() {
        let link = FakeLink::default();
        let host = host_exports(&link);
        let facts = serde_json::json!({
            "app": ["run"],
            "model": {"provider": "deepseek-official", "model": "m"},
            "entryConfig": {"show-reasoning": false}
        });
        let bytes = serde_json::to_vec(&facts).expect("facts serialize");
        // SAFETY: the fake vtable stays alive for the activation; the bytes
        // live through the call.
        let handle = unsafe { setup(std::ptr::from_ref(&host), bytes.as_ptr(), bytes.len()) };
        assert!(!handle.is_null(), "activation commits");
        // The gate was seeded at setup; read it through the returned state.
        let state = unsafe {
            // SAFETY: the handle is the Box<ShellState> setup allocated —
            // a valid, aligned ShellState for the process lifetime.
            &*(handle.cast::<ShellState>())
        };
        let show_reasoning = state.show_reasoning.lock().expect("gate lock");
        assert!(
            !*show_reasoning,
            "the declared entryConfig show-reasoning=false must seed the gate"
        );
        drop(show_reasoning);
        // SAFETY: the handle is the Box<ShellState> setup allocated;
        // reclaiming it drops the state once.
        drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
    }

    /// A bare config document (no `app` key — a direct patch row or unit
    /// test) is consumed as-is: show-reasoning=false still lands.
    #[test]
    fn setup_reads_show_reasoning_from_a_bare_config_document() {
        let link = FakeLink::default();
        let host = host_exports(&link);
        let bare = serde_json::json!({"show-reasoning": false});
        let bytes = serde_json::to_vec(&bare).expect("config serialize");
        // SAFETY: the fake vtable stays alive for the activation; the bytes
        // live through the call.
        let handle = unsafe { setup(std::ptr::from_ref(&host), bytes.as_ptr(), bytes.len()) };
        assert!(!handle.is_null(), "activation commits");
        let state = unsafe {
            // SAFETY: the handle is the Box<ShellState> setup allocated.
            &*(handle.cast::<ShellState>())
        };
        let show_reasoning = state.show_reasoning.lock().expect("gate lock");
        assert!(!*show_reasoning, "the bare config seeds the gate");
        drop(show_reasoning);
        // SAFETY: the handle is the Box<ShellState> setup allocated;
        // reclaiming it drops the state once.
        drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
    }
}
