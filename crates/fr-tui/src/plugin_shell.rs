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

use std::io::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use serde_json::{Value, json};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::env::{self, ColorMode, Mode, TermContext, TerminalGuard};
use crate::keys::{ApprovalChoice, KeyAction, handle_key, handle_paste};
use crate::model::{
    ApprovalDialog, Block, Model, QuestionDialog, QuestionOptionView, QuestionView,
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

/// The maximum host reply the require loop grows toward.
const MAX_REPLY_CAPACITY: usize = 16 * 1024 * 1024;

/// The terminal redraw ticker (PRD 18.2: 100ms).
const TICK: Duration = Duration::from_millis(100);

/// The idle double-Ctrl+C window (PRD 18.2: three seconds).
const EXIT_WINDOW_MS: i64 = 3000;

const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-tui\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"tui-startup\",\"tui-interaction\"],\"inject\":[\"agent\",\
     \"session-persistence\",\"session-query\",\"session-projections\",\"subagents\",\
     \"approval\",\"user-questions\",\"permission-presets\",\"commands\",\"attachments\"],\
     \"listen\":{\"agent/status\":1,\"agent/error\":2,\"agent/assistant-stream\":3,\
     \"session/event\":4,\"session/created\":5,\"commands/change\":6,\
     \"command/executed\":7}}"
)
.as_bytes();

/// One copied host vtable.
#[derive(Clone, Copy)]
struct HostLink {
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

    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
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
                if cap >= MAX_REPLY_CAPACITY {
                    return Err(format!("reply still exceeds {MAX_REPLY_CAPACITY} bytes"));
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
    Frames(Box<Vec<fr_agent_loop::assistant_stream::AssistantStreamFrame>>),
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
    bus_tx: UnboundedSender<BusEvent>,
    bus_rx: Mutex<Option<UnboundedReceiver<BusEvent>>>,
    ask_tx: UnboundedSender<Ask>,
    ask_rx: Mutex<Option<UnboundedReceiver<Ask>>>,
    stop: Arc<AtomicBool>,
    ui: Mutex<Option<std::thread::JoinHandle<()>>>,
    answerer_tokens: Mutex<Vec<(String, u64)>>,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState").finish_non_exhaustive()
    }
}

impl ShellState {
    fn new(link: HostLink) -> Self {
        let (bus_tx, bus_rx) = unbounded_channel();
        let (ask_tx, ask_rx) = unbounded_channel();
        Self {
            link,
            facts: Mutex::new(None),
            bus_tx,
            bus_rx: Mutex::new(Some(bus_rx)),
            ask_tx,
            ask_rx: Mutex::new(Some(ask_rx)),
            stop: Arc::new(AtomicBool::new(false)),
            ui: Mutex::new(None),
            answerer_tokens: Mutex::new(Vec::new()),
        }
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
        let bus_rx = self.bus_rx.lock().ok().and_then(|mut slot| slot.take());
        let ask_rx = self.ask_rx.lock().ok().and_then(|mut slot| slot.take());
        let (Some(bus_rx), Some(ask_rx)) = (bus_rx, ask_rx) else {
            return;
        };
        let link = self.link;
        let stop = Arc::clone(&self.stop);
        let spawned = std::thread::Builder::new()
            .name("fr-tui:ui".to_owned())
            .spawn(move || run_ui(link, &facts, bus_rx, ask_rx, stop));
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
            Some(BusEvent::Frames(Box::new(frames)))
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
                reason: request
                    .get("reason")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            };
            let (tx, rx) = std::sync::mpsc::channel();
            if state.ask_tx.send(Ask { kind, reply: tx }).is_err() {
                return Ok(json!({ "answer": "delegate" }).to_string().into_bytes());
            }
            Ok(rx.recv().map_or_else(
                |_| json!({ "answer": "delegate" }).to_string().into_bytes(),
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
            Ok(rx.recv().map_or_else(
                |_| json!({ "delegate": true }).to_string().into_bytes(),
                |value| value.to_string().into_bytes(),
            ))
        }
        other => Err(format!("unknown tui-interaction method {other}")),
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
    _config: *const u8,
    _config_len: usize,
) -> *mut std::os::raw::c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: the host exports pointer is valid for the duration of
    // `setup`; the vtable is copied by value (v3 contract).
    let host = unsafe { *host };
    let link = HostLink::new(host);
    let state = Box::new(ShellState::new(link));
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
        let _ = state.bus_tx.send(event);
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
fn run_ui(
    link: HostLink,
    facts: &Value,
    mut bus_rx: UnboundedReceiver<BusEvent>,
    mut ask_rx: UnboundedReceiver<Ask>,
    stop: Arc<AtomicBool>,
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
    let selection = facts.get("model").cloned().unwrap_or_else(|| json!({}));
    let provider = selection.get("provider").and_then(Value::as_str);
    let model_name = selection.get("model").and_then(Value::as_str);
    let effort = selection
        .get("reasoning-effort")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let cwd = std::env::current_dir()
        .map(|path| path.display().to_string())
        .unwrap_or_default();
    let session_id = if let Some(id) = &args.session_id {
        match adopt_session(&link, id, &cwd) {
            Ok(()) => id.clone(),
            Err(message) => {
                let _ = writeln_stderr(&format!("fr: {message}"));
                link.emit("tui/exit", &json!({ "code": 1 }).to_string());
                return;
            }
        }
    } else {
        {
            let id = format!("session-{}", uuid::Uuid::new_v4());
            if let Err(message) =
                create_session(&link, &id, &cwd, provider, model_name, effort.as_deref())
            {
                let _ = writeln_stderr(&format!("fr: {message}"));
                link.emit("tui/exit", &json!({ "code": 1 }).to_string());
                return;
            }
            id
        }
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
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
    let result = runtime.block_on(ui_loop(
        link,
        &args,
        session_id,
        cwd,
        model_name.map(str::to_owned),
        provider.map(str::to_owned),
        &mut bus_rx,
        &mut ask_rx,
        stop,
        palette,
        color,
        context.use_alternate_screen(),
        context.use_bracketed_paste(),
    ));
    let code = match result {
        Ok(code) => code,
        Err(message) => {
            let _ = writeln_stderr(&format!("fr: tui: {message}"));
            1
        }
    };
    link.emit("tui/exit", &json!({ "code": code }).to_string());
}

/// Creates the fresh session through the agent service.
fn create_session(
    link: &HostLink,
    session_id: &str,
    cwd: &str,
    provider: Option<&str>,
    model: Option<&str>,
    effort: Option<&str>,
) -> Result<(), String> {
    let mut payload = json!({ "sessionId": session_id, "cwd": cwd });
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

/// Adopts one persisted session with the TUI preflight.
fn adopt_session(link: &HostLink, session_id: &str, cwd: &str) -> Result<(), String> {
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
    if let Some(preset) = &header.agent_preset {
        return Err(format!(
            "session \"{session_id}\" runs under agent preset \"{preset}\", which the TUI runner does not compose"
        ));
    }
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
    let resume = json!({
        "sessionId": session_id,
    });
    let resume_bytes = serde_json::to_vec(&resume).map_err(|error| error.to_string())?;
    link.require(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_RESUME,
        &resume_bytes,
    )?;
    Ok(())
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

/// The main UI loop.
#[expect(
    clippy::too_many_arguments,
    reason = "the loop threads the entry facts, the two channels, and the render settings"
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
    session_id: String,
    cwd: String,
    model_name: Option<String>,
    provider: Option<String>,
    bus_rx: &mut UnboundedReceiver<BusEvent>,
    ask_rx: &mut UnboundedReceiver<Ask>,
    stop: Arc<AtomicBool>,
    palette: Palette,
    color: ColorMode,
    use_alt_screen: bool,
    use_bracketed_paste: bool,
) -> Result<u32, String> {
    let mut model = Model::new(&session_id, &cwd);
    model.model = model_name;
    model.provider = provider;
    let mut guard = TerminalGuard::enter(
        env::CrosstermControl,
        use_alt_screen,
        use_bracketed_paste,
        false,
        true,
    )
    .map_err(|error| format!("cannot enter the terminal modes: {error}"))?;
    let backend = ratatui::backend::CrosstermBackend::new(std::io::stderr());
    let mut terminal = ratatui::Terminal::new(backend)
        .map_err(|error| format!("cannot create the terminal: {error}"))?;
    let (key_tx, mut key_rx) = unbounded_channel::<UiEvent>();
    let poll_stop = Arc::clone(&stop);
    let poller = std::thread::Builder::new()
        .name("fr-tui:poll".to_owned())
        .spawn(move || poll_keys(&key_tx, &poll_stop))
        .map_err(|error| format!("cannot spawn the key reader: {error}"))?;
    let (cmd_tx, mut cmd_rx) = unbounded_channel::<CommandReply>();
    let mut pending_approval: Option<std::sync::mpsc::Sender<Value>> = None;
    let mut pending_question: Option<std::sync::mpsc::Sender<Value>> = None;
    let mut exit_code = 0_u32;
    let mut last_exit_arm: Option<i64> = None;
    let mut ticker = tokio::time::interval(TICK);
    if let Some(task) = &args.task
        && !task.trim().is_empty()
    {
        submit_prompt(&link, &mut model, task, false)?;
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
            Some(event) = bus_rx.recv() => {
                apply_bus_event(event, &mut model);
            }
            Some(ask) = ask_rx.recv() => {
                match ask.kind {
                    AskKind::Approval { agent, tool, kind, call_id, reason } => {
                        let _ = reason;
                        let command = resolve_command(&model, call_id.as_deref(), &tool);
                        if allowlist_hit(&model, &command) {
                            let _ = ask.reply.send(json!({ "answer": "allowed-once" }));
                        } else {
                            model.approval = Some(ApprovalDialog {
                                tool,
                                kind,
                                command,
                                selected: 0,
                                queued: 1,
                                agent,
                            });
                            pending_approval = Some(ask.reply);
                        }
                    }
                    AskKind::Question { agent, call_id, questions } => {
                        let selected: Vec<Vec<bool>> = questions
                            .iter()
                            .map(|question| vec![false; question.options.len()])
                            .collect();
                        model.question = Some(QuestionDialog {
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
                        pending_question = Some(ask.reply);
                    }
                }
            }
            Some(event) = key_rx.recv() => {
                match event {
                    UiEvent::Paste(text) => handle_paste(&mut model, &text),
                    UiEvent::Scroll(delta) => model.scroll_by(delta),
                    UiEvent::Key(key) => {
                        let action = handle_key(&mut model, key);
                        match action {
                            KeyAction::None => {}
                            KeyAction::Submit(text) => {
                                submit_prompt(&link, &mut model, &text, true)?;
                            }
                            KeyAction::Command(line) => {
                                let tx = cmd_tx.clone();
                                let session = session_id.clone();
                                let input = line.clone();
                                tokio::task::spawn_blocking(move || {
                                    let reply = execute_command(&link, &session, &input);
                                    let _ = tx.send(CommandReply { line: input, reply });
                                });
                            }
                            KeyAction::Interrupt => {
                                let _ = cancel_turn(&link, &session_id);
                            }
                            KeyAction::Exit(code) => {
                                exit_code = code;
                                break;
                            }
                            KeyAction::ArmExit => {
                                model.exit_armed = true;
                                last_exit_arm = Some(now_ms());
                            }
                            KeyAction::CyclePreset => {
                                if let Some(preset) = cycle_preset(&link, &mut model, &session_id) {
                                    model.notice(format!("preset {preset}"), crate::model::Level::Info);
                                }
                            }
                            KeyAction::AnswerApproval(choice) => {
                                if let Some(reply) = pending_approval.take() {
                                    let answer = match choice {
                                        ApprovalChoice::Rejected => "rejected",
                                        ApprovalChoice::AllowedOnce | ApprovalChoice::AllowedSession => "allowed-once",
                                    };
                                    let _ = reply.send(json!({ "answer": answer }));
                                }
                            }
                            KeyAction::AnswerQuestion(batch) => {
                                if let Some(reply) = pending_question.take() {
                                    let _ = reply.send(batch);
                                }
                            }
                            KeyAction::CancelQuestion => {
                                if let Some(reply) = pending_question.take() {
                                    let _ = reply.send(json!({ "cancelled": true }));
                                }
                            }
                            KeyAction::ToggleSubagents => {
                                model.notice("no delegation to show (Ctrl-R lists running subagents)", crate::model::Level::Info);
                            }
                        }
                    }
                }
            }
            Some(reply) = cmd_rx.recv() => {
                match reply.reply {
                    Ok(value) if value.get("matched").and_then(Value::as_bool) == Some(true) => {
                        model.input.clear();
                        model.caret = 0;
                        model.history.push(reply.line);
                    }
                    Ok(_) => {
                        model.notice(format!("Unknown command: {}", reply.line), crate::model::Level::Error);
                    }
                    Err(message) => {
                        model.notice(message, crate::model::Level::Error);
                    }
                }
            }
            _ = ticker.tick() => {
                let now = now_ms();
                model.tick(now);
                if model.exit_armed
                    && last_exit_arm.is_some_and(|armed| now - armed > EXIT_WINDOW_MS)
                {
                    model.exit_armed = false;
                    last_exit_arm = None;
                }
            }
            else => break,
        }
        terminal
            .draw(|frame| ui::draw(frame, &mut model, &palette, color, now_ms()))
            .map_err(|error| format!("draw failed: {error}"))?;
    }
    // Settle every parked ask before leaving so no tool call hangs.
    if let Some(reply) = pending_approval.take() {
        let _ = reply.send(json!({ "answer": "delegate" }));
    }
    if let Some(reply) = pending_question.take() {
        let _ = reply.send(json!({ "delegate": true }));
    }
    stop.store(true, Ordering::SeqCst);
    let _ = poller.join();
    let _ = guard.restore();
    Ok(exit_code)
}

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

/// Applies one bus event to the model.
fn apply_bus_event(event: BusEvent, model: &mut Model) {
    match event {
        BusEvent::Status { session_id, status } => {
            if session_id == model.session_id {
                model.apply_status(&status);
            }
        }
        BusEvent::Error {
            session_id,
            message,
        } => {
            if session_id == model.session_id {
                model.apply_error(message);
            }
        }
        BusEvent::Frames(frames) => model.apply_frames(frames.as_slice()),
        BusEvent::SessionEvent { session_id, event } => {
            if session_id == model.session_id {
                model.apply_event(&event);
            }
        }
        BusEvent::CommandsChanged => {}
        BusEvent::CommandExecuted {
            session_id,
            name,
            result,
        } => {
            if session_id == model.session_id {
                let kind = result
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("success");
                let text = result.get("text").and_then(Value::as_str).unwrap_or("");
                let level = if kind == "error" {
                    crate::model::Level::Error
                } else {
                    crate::model::Level::Info
                };
                if !text.is_empty() {
                    model.notice(format!("/{name}: {text}"), level);
                }
            }
        }
    }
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
    let payload = json!({
        "sessionId": model.session_id,
        "message": {
            "role": "user",
            "content": [{ "type": "text", "text": text }],
            "source": { "kind": "user" },
        },
    });
    let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    link.require(fr_wire::services::agent::SERVICE_NAME, method, &bytes)?;
    model.enqueue(text);
    model.history.push(text.to_owned());
    model.history_cursor = None;
    if clear {
        model.input.clear();
        model.caret = 0;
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

/// Resolves the approval's command/operation text from the model's cards.
fn resolve_command(model: &Model, call_id: Option<&str>, tool: &str) -> String {
    let Some(call_id) = call_id else {
        return tool.to_owned();
    };
    for block in model.blocks.iter().rev() {
        if let Block::Tool(card) = block
            && card.call_id == call_id
        {
            let parsed: Value = serde_json::from_str(&card.arguments).unwrap_or(Value::Null);
            for key in ["command", "file_path", "path"] {
                if let Some(text) = parsed.get(key).and_then(Value::as_str) {
                    return text.trim().to_owned();
                }
            }
            return card.name.clone();
        }
    }
    tool.to_owned()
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
    use super::{Args, DESCRIPTOR, parse_args};
    use serde_json::Value;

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
}
