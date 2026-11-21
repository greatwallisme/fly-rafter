// Rust guideline compliant 2026-11-10
//! The dylib plugin shell for the ACP delegation bridge: the descriptor,
//! the activation-time provider registration, the `subagent-acp` face
//! (start/stop), and the teardown that reaps every child process.

use std::collections::HashMap;
use std::io::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use serde_json::{Value, json};

use crate::child::{Child, SubprocessChild, WireLink};
use crate::config::Config;
use crate::engine::Engine;
use crate::wire::{EVENT_SETTLED, METHOD_START, METHOD_STOP, PLUGIN_NAME, SERVICE_NAME};

/// The ABI version the artifact was built against.
pub(crate) const ABI_VERSION: u32 = dougong_abi::ABI_VERSION;

/// The descriptor: the provider face, the two consumed services.
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-subagent-acp\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"subagent-acp\"],\"inject\":[\"subagents\",\"subprocess\"],\"listen\":{}}"
)
.as_bytes();

/// One live bridge run.
struct RunEntry {
    /// The engine's cancellation flag (the stop arm raises it).
    cancelled: Arc<AtomicBool>,
    /// The child transport (closed at stop).
    child: Arc<dyn Child>,
}

/// The activation-owned state.
struct ShellState {
    /// The copied vtable (require/emit).
    link: Arc<BridgeLink>,
    /// The configured spawn facts.
    config: Config,
    /// The live runs by run id.
    ///
    /// Shared with each worker rather than owned by the shell: a run
    /// removes its own row once it settles, so the table holds live runs
    /// only (the dsh reference's `run` map is keyed by an object that the
    /// settlement path drops).
    runs: Arc<Mutex<HashMap<String, RunEntry>>>,
    /// Every worker thread (joined at teardown).
    workers: Mutex<Vec<std::thread::JoinHandle<()>>>,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let runs = self.runs.lock().map_or(0, |runs| runs.len());
        f.debug_struct("ShellState")
            .field("runs", &runs)
            .finish_non_exhaustive()
    }
}

/// The copied vtable behind a Send/Sync wrapper (the v3 contract keeps
/// every entry callable from any plugin thread until teardown returns).
#[derive(Debug, Clone, Copy)]
struct CopiedVtable(HostExports);

// SAFETY: the copied vtable targets host code in the mapped host binary;
// the v3 contract keeps it callable from any plugin-owned thread until
// this activation's teardown returns.
unsafe impl Send for CopiedVtable {}
// SAFETY: same reasoning as `Send`; entries synchronize per activation.
unsafe impl Sync for CopiedVtable {}

/// The bridge's require/emit face.
#[derive(Debug, Clone, Copy)]
struct BridgeLink {
    vtable: CopiedVtable,
}

impl BridgeLink {
    fn require_raw(&self, service: &str, method: u32, body: &Value) -> Result<Value, String> {
        let bytes =
            serde_json::to_vec(body).map_err(|error| format!("payload encode failed: {error}"))?;
        let mut buffer = vec![0_u8; fr_wire::outbound::INITIAL_REPLY_CAPACITY];
        loop {
            let mut written: usize = 0;
            let vtable = self.vtable.0;
            // SAFETY: the copied vtable is live for the activation; the
            // call runs with an empty foreign stack on this thread.
            let status = unsafe {
                (vtable.require)(
                    vtable.host_handle,
                    service.as_ptr(),
                    service.len(),
                    method,
                    bytes.as_ptr(),
                    bytes.len(),
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &raw mut written,
                )
            };
            if status == STATUS_CAPACITY {
                if buffer.len() >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                    return Err(format!("{service} reply exceeded the out-buffer ceiling"));
                }
                buffer.resize(buffer.len() * 2, 0);
                continue;
            }
            let reply = buffer[..written.min(buffer.len())].to_vec();
            return match status {
                STATUS_OK => serde_json::from_slice(&reply)
                    .map_err(|error| format!("{service} reply undecodable: {error}")),
                _ => Err(message_of(&reply)),
            };
        }
    }

    fn emit(&self, event: &str, payload: &Value) {
        let bytes = serde_json::to_vec(payload).unwrap_or_default();
        // SAFETY: the copied vtable is live for the activation.
        unsafe {
            let _ = (self.vtable.0.emit)(
                self.vtable.0.host_handle,
                event.as_ptr(),
                event.len(),
                bytes.as_ptr(),
                bytes.len(),
            );
        }
    }

    fn grant(&self, target_service: &str, granted_service: &str) -> Result<(), String> {
        let vtable = self.vtable.0;
        // SAFETY: the copied vtable is live for the activation.
        let status = unsafe {
            (vtable.grant)(
                vtable.host_handle,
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
                "grant {granted_service} to {target_service} failed with host status {status}"
            ))
        }
    }
}

impl WireLink for BridgeLink {
    fn require(&self, service: &str, method: u32, body: &Value) -> Result<Value, String> {
        self.require_raw(service, method, body)
    }
}

/// Extracts the refusal text from one detail document.
fn message_of(detail: &[u8]) -> String {
    String::from_utf8_lossy(detail).into_owned()
}

/// One stderr diagnostic for an activation failure (the deployment
/// warning surface; the loader's generic decline carries no detail).
fn report_setup_failure(message: &str) {
    let mut err = std::io::stderr().lock();
    let _ = writeln!(err, "fr: subagent-acp: {message}");
}

/// Serves one `subagent-acp` face invocation.
fn serve(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: Value = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(payload)
            .map_err(|error| format!("subagent-acp payload must be JSON: {error}"))?
    };
    match method {
        METHOD_START => start(state, &request),
        METHOD_STOP => stop(state, &request),
        other => Err(format!(
            "fr-subagent-acp provides no service method {other}"
        )),
    }
}

/// Starts one external ACP run and spawns its worker.
fn start(state: &ShellState, request: &Value) -> Result<Vec<u8>, String> {
    request
        .get("parent")
        .and_then(Value::as_str)
        .ok_or_else(|| "subagent-acp start requires parent".to_owned())?;
    let cwd = request
        .get("cwd")
        .and_then(Value::as_str)
        .ok_or_else(|| "subagent-acp start requires cwd".to_owned())?;
    let prompt = request
        .get("prompt")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let link = Arc::clone(&state.link);
    let config = state.config.clone();
    let env: HashMap<String, String> = config.env.clone().into_iter().collect();
    let child: Arc<dyn Child> = Arc::new(SubprocessChild::spawn(
        link,
        &config.command,
        &config.args,
        cwd,
        &env,
        config.dispose_grace_ms,
    )?);
    let run_id = uuid::Uuid::new_v4().to_string();
    let cancelled = Arc::new(AtomicBool::new(false));
    state.runs.lock().expect("runs lock").insert(
        run_id.clone(),
        RunEntry {
            cancelled: Arc::clone(&cancelled),
            child: Arc::clone(&child),
        },
    );
    let worker_link = Arc::clone(&state.link);
    let worker_runs = Arc::clone(&state.runs);
    let worker_config = config;
    let worker_run_id = run_id.clone();
    let worker_cwd = cwd.to_owned();
    let handle = std::thread::Builder::new()
        .name("fr-subagent-acp-run".to_owned())
        .spawn(move || {
            run_worker(
                WorkerJob {
                    runs: &worker_runs,
                    child: &child,
                    config: &worker_config,
                    run_id: &worker_run_id,
                    cwd: &worker_cwd,
                    prompt: &prompt,
                    cancelled,
                },
                &|event, payload| worker_link.emit(event, payload),
            );
        })
        .map_err(|error| format!("subagent-acp worker spawn failed: {error}"))?;
    state.workers.lock().expect("workers lock").push(handle);
    serde_json::to_vec(&json!({ "runId": run_id }))
        .map_err(|error| format!("reply encode failed: {error}"))
}

/// One worker run's inputs (the shell hands each worker one of these and
/// then owns nothing else about it).
struct WorkerJob<'a> {
    runs: &'a Arc<Mutex<HashMap<String, RunEntry>>>,
    child: &'a Arc<dyn Child>,
    config: &'a Config,
    run_id: &'a str,
    cwd: &'a str,
    prompt: &'a [Value],
    cancelled: Arc<AtomicBool>,
}

/// Runs one bridge worker to completion: the engine call, the settlement
/// emit, the row retirement, and the dispose ladder.
///
/// The row retirement is the run's own responsibility: the entry is only
/// authoritative while the worker is live, so it leaves the table the
/// moment the run settles (the dsh reference keys its run map by the
/// object the settlement path drops). Teardown's `dispose_all` then only
/// reaps stragglers.
fn run_worker(job: WorkerJob<'_>, emit: &dyn Fn(&str, &Value)) {
    let WorkerJob {
        runs,
        child,
        config,
        run_id,
        cwd,
        prompt,
        cancelled,
    } = job;
    let engine = Engine::new(Arc::clone(child), config.permission, cancelled);
    let outcome = engine.run(cwd, prompt);
    let mut result = json!({
        "output": if outcome.output.is_empty() {
            Vec::<Value>::new()
        } else {
            vec![json!({ "type": "text", "text": outcome.output })]
        },
        "stopReason": outcome.stop_reason,
    });
    if let Some(diagnostic) = outcome.diagnostic {
        result["diagnostic"] = json!(diagnostic);
    }
    runs.lock().expect("runs lock").remove(run_id);
    emit(EVENT_SETTLED, &json!({ "runId": run_id, "result": result }));
    // The dsh dispose ladder: stdin EOF, the EOF grace window, then the
    // managed-range termination.
    child.close_stdin();
    if !child.wait_exit(config.dispose_eof_grace_ms) {
        child.terminate();
        let _ = child.wait_exit(config.dispose_grace_ms);
    }
}

/// Stops one live run: the engine sends the session cancel, and the stdin
/// EOF wakes any parked read slice.
///
/// The reply carries `settled`: `true` when the run was already removed from
/// the live table (its worker reached `engine.run`'s return and emitted
/// `subagents/external-settled`), `false` when the cancel only requested
/// settlement and the worker is still converging. The dsh `requestCancel` is
/// synchronous and returns nothing, so its callers cannot tell the two
/// apart; the additive field gives this face the information without
/// changing the async contract.
fn stop(state: &ShellState, request: &Value) -> Result<Vec<u8>, String> {
    let run_id = request
        .get("runId")
        .and_then(Value::as_str)
        .ok_or_else(|| "subagent-acp stop requires runId".to_owned())?;
    let entry = state.runs.lock().expect("runs lock").remove(run_id);
    let settled = entry.is_none();
    if let Some(entry) = entry {
        // Raise the flag first and leave stdin open: the engine answers a
        // permission request and sends `session/cancel` on the way out, and
        // those writes need the pipe. Deriving EOF from the cancel would
        // silently drop both (dsh's requestCancel notifies, and only the
        // teardown ladder closes the stream).
        entry.cancelled.store(true, Ordering::Release);
    }
    serde_json::to_vec(&json!({ "settled": settled }))
        .map_err(|error| format!("reply encode failed: {error}"))
}

/// Disposes every run (teardown): cancel, terminate, and join workers.
fn dispose_all(state: &ShellState) {
    let runs = {
        let mut runs = state.runs.lock().expect("runs lock");
        std::mem::take(&mut *runs)
    };
    for entry in runs.into_values() {
        entry.cancelled.store(true, Ordering::Release);
        entry.child.close_stdin();
        entry.child.terminate();
    }
    let workers = {
        let mut workers = state.workers.lock().expect("workers lock");
        std::mem::take(&mut *workers)
    };
    for worker in workers {
        let _ = worker.join();
    }
}

// ---- The C-ABI export implementations ----

/// Writes the plugin display name.
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
pub(crate) unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host buffer contract.
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// Writes the static descriptor.
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
pub(crate) unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host buffer contract.
    if unsafe { write_out(DESCRIPTOR, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// The activation entry: parses the config, registers the external
/// provider, and grants the subagents manager access to this face.
///
/// # Safety
///
/// The vtable pointer is the host's setup contract, valid for the call.
pub(crate) unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::ffi::c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: the host exports pointer is valid for the duration of setup.
    let vtable = unsafe { *host };
    let config_bytes: &[u8] = if config.is_null() {
        b"null"
    } else {
        // SAFETY: the setup contract keeps `config` readable.
        unsafe { std::slice::from_raw_parts(config, config_len) }
    };
    let Ok(value) = serde_json::from_slice::<Value>(config_bytes) else {
        return std::ptr::null_mut();
    };
    if fr_schema::validate_plugin_config(PLUGIN_NAME, &value).is_err() {
        return std::ptr::null_mut();
    }
    let Ok(config) = Config::parse(&value) else {
        return std::ptr::null_mut();
    };
    let link = Arc::new(BridgeLink {
        vtable: CopiedVtable(vtable),
    });
    let registration = json!({
        "name": config.provider_name,
        "capabilities": {
            "agentOptions": false,
            "agentPreset": false,
            "outputSchema": false,
            "depthLimit": false,
        },
        "inheritsParentContext": false,
        "service": SERVICE_NAME,
    });
    if let Err(error) = link.require(
        fr_wire::services::subagents::SERVICE_NAME,
        fr_wire::services::subagents::METHOD_REGISTER_EXTERNAL,
        &registration,
    ) {
        report_setup_failure(&error);
        return std::ptr::null_mut();
    }
    // The manager requires this face from its own activation; the D31
    // grant hands the committed subagents activation runtime access.
    if link
        .grant(fr_wire::services::subagents::SERVICE_NAME, SERVICE_NAME)
        .is_err()
    {
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(ShellState {
        link,
        config,
        runs: Arc::new(Mutex::new(HashMap::new())),
        workers: Mutex::new(Vec::new()),
    }))
    .cast::<std::ffi::c_void>()
}

/// The service call entry.
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
pub(crate) unsafe extern "C" fn call(
    handle: *mut std::ffi::c_void,
    method: u32,
    payload: *const u8,
    payload_len: usize,
    out: *mut u8,
    cap: usize,
    len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: the handle came from this plugin's setup and outlives the
    // call; the payload slice borrows the caller's bytes for the call.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let bytes = if payload.is_null() {
        &[]
    } else {
        // SAFETY: the caller contract keeps the payload readable.
        unsafe { std::slice::from_raw_parts(payload, payload_len) }
    };
    let reply = match serve(state, method, bytes) {
        Ok(reply) => reply,
        Err(text) => {
            let body = json!({ "error": text }).to_string();
            // SAFETY: the host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, len) };
            return STATUS_FAILED;
        }
    };
    // SAFETY: the host buffer contract.
    if unsafe { write_out(&reply, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// The event entry: the bridge declares no listeners.
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
pub(crate) const unsafe extern "C" fn on_event(
    _handle: *mut std::ffi::c_void,
    _event: u32,
    _mode: u32,
    _payload: *const u8,
    _payload_len: usize,
    _next_available: u32,
    _out: *mut u8,
    _cap: usize,
    _len: *mut usize,
) -> i32 {
    STATUS_OK
}

/// The deferred-continuation entry: unused.
///
/// # Safety
///
/// The buffer contract is the host's export protocol.
pub(crate) const unsafe extern "C" fn on_next(
    _handle: *mut std::ffi::c_void,
    _event: u32,
    _chain_status: i32,
    _data: *const u8,
    _len: usize,
    _out: *mut u8,
    _cap: usize,
    _len_out: *mut usize,
) -> i32 {
    STATUS_OK
}

/// The teardown entry: disposes every run and joins its worker.
///
/// # Safety
///
/// The handle is this plugin's own setup product, taken back exactly once.
pub(crate) unsafe extern "C" fn teardown(handle: *mut std::ffi::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle came from this plugin's setup and is consumed
    // exactly once here.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    dispose_all(&state);
}

/// The descriptor bytes (the export test's pinned shape).
#[must_use]
pub const fn descriptor_bytes() -> &'static [u8] {
    DESCRIPTOR
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, VecDeque};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use serde_json::{Value, json};

    use super::{RunEntry, WorkerJob, descriptor_bytes, run_worker};
    use crate::child::{Child, ChildRead};
    use crate::config::{Config, PermissionPolicy};
    use crate::wire::PLUGIN_NAME;

    #[test]
    fn descriptor_pins_the_provider_face_and_injections() {
        let parsed: Value = serde_json::from_slice(descriptor_bytes()).expect("descriptor");
        assert_eq!(parsed["name"], PLUGIN_NAME);
        assert_eq!(parsed["provide"], serde_json::json!(["subagent-acp"]));
        assert_eq!(
            parsed["inject"],
            serde_json::json!(["subagents", "subprocess"])
        );
    }

    /// One scripted child: `initialize` / `session/new` /
    /// `session/prompt` are answered inline, reads drain the queued
    /// output lines.
    struct ScriptedChild {
        inbound: Mutex<VecDeque<String>>,
        written: Mutex<Vec<String>>,
        /// Whether stdin was closed (a closed pipe refuses writes, as the
        /// real `subprocess` service does).
        stdin_closed: AtomicBool,
    }

    impl ScriptedChild {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                inbound: Mutex::new(VecDeque::new()),
                written: Mutex::new(Vec::new()),
                stdin_closed: AtomicBool::new(false),
            })
        }

        fn queue(&self, line: impl Into<String>) {
            self.inbound
                .lock()
                .expect("inbound lock")
                .push_back(format!("{}\n", line.into()));
        }
    }

    impl Child for ScriptedChild {
        fn write(&self, text: &str) -> Result<(), String> {
            if self.stdin_closed.load(Ordering::Acquire) {
                return Err("subprocess handle has no streamed stdin".to_owned());
            }
            self.written
                .lock()
                .expect("written lock")
                .push(text.trim().to_owned());
            let frame: Value = serde_json::from_str(text.trim()).expect("engine frame");
            let method = frame
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let id = frame.get("id").cloned().unwrap_or(Value::Null);
            let response =
                |result: Value| json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string();
            match method {
                "initialize" => self.queue(response(json!({}))),
                "session/new" => self.queue(response(json!({ "sessionId": "s-1" }))),
                "session/prompt" => {
                    self.queue(response(json!({ "stopReason": "end_turn" })));
                }
                _ => {}
            }
            Ok(())
        }

        fn read(&self, _from: u64, _timeout_ms: f64) -> Result<ChildRead, String> {
            Ok(ChildRead {
                text: self
                    .inbound
                    .lock()
                    .expect("inbound lock")
                    .pop_front()
                    .unwrap_or_default(),
                next_offset: 0,
                sealed: false,
            })
        }

        fn close_stdin(&self) {
            self.stdin_closed.store(true, Ordering::Release);
        }
        fn wait_exit(&self, _timeout_ms: f64) -> bool {
            true
        }
        fn terminate(&self) {}
    }

    fn config() -> Config {
        Config {
            provider_name: "acp".to_owned(),
            command: "agent".to_owned(),
            args: Vec::new(),
            permission: PermissionPolicy::Reject,
            env: std::collections::BTreeMap::default(),
            dispose_eof_grace_ms: 1.0,
            dispose_grace_ms: 1.0,
        }
    }

    /// A settled run retires its own row and emits the settlement: the
    /// table holds live runs only, so a long ACP session cannot
    /// accumulate one entry per delegation (the dsh run map dies with
    /// the settlement path).
    /// `stop` raises the flag and leaves the pipe open: the engine's
    /// cancellation still has to write the `session/cancel` notification
    /// and answer a queued permission request. Closing stdin from `stop`
    /// (as the first version did) makes both writes fail silently, and a
    /// fake whose `close_stdin` is a no-op cannot see it.
    #[test]
    fn stop_leaves_stdin_open_for_the_engines_cancel_writes() {
        let child = ScriptedChild::new();
        let state = super::ShellState {
            link: Arc::new(super::BridgeLink {
                vtable: super::CopiedVtable(fr_wire::vtable::inert_host_exports()),
            }),
            config: config(),
            runs: Arc::new(Mutex::new(HashMap::new())),
            workers: Mutex::new(Vec::new()),
        };
        state.runs.lock().expect("runs lock").insert(
            "run-1".to_owned(),
            RunEntry {
                cancelled: Arc::new(AtomicBool::new(false)),
                child: Arc::clone(&child) as Arc<dyn Child>,
            },
        );
        super::stop(&state, &json!({ "runId": "run-1" })).expect("stop answers");
        assert!(
            !child.stdin_closed.load(Ordering::Acquire),
            "stop must not close stdin; the cancel notification needs it"
        );
        assert!(
            child
                .write("{\"jsonrpc\":\"2.0\",\"id\":\"x\",\"result\":{}}")
                .is_ok(),
            "the pipe still accepts the engine's cancel writes"
        );
    }

    /// The stop reply carries `settled`: `true` when the run was already
    /// out of the live table (its worker settled and emitted), `false` when
    /// the cancel only requested settlement. The dsh `requestCancel`
    /// returns nothing, so a caller could not tell the two apart; the
    /// additive field gives this face that information.
    #[test]
    fn the_stop_reply_reports_whether_the_run_already_settled() {
        let child = ScriptedChild::new();
        let state = super::ShellState {
            link: Arc::new(super::BridgeLink {
                vtable: super::CopiedVtable(fr_wire::vtable::inert_host_exports()),
            }),
            config: config(),
            runs: Arc::new(Mutex::new(HashMap::new())),
            workers: Mutex::new(Vec::new()),
        };
        state.runs.lock().expect("runs lock").insert(
            "run-1".to_owned(),
            RunEntry {
                cancelled: Arc::new(AtomicBool::new(false)),
                child: Arc::clone(&child) as Arc<dyn Child>,
            },
        );
        let reply = super::stop(&state, &json!({ "runId": "run-1" })).expect("stop answers");
        let reply: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(
            reply["settled"],
            json!(false),
            "a live run is cancelled, not yet settled"
        );
        // The second stop finds no row (the run was already withdrawn): the
        // reply now says settled.
        let reply = super::stop(&state, &json!({ "runId": "run-1" })).expect("second stop");
        let reply: Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(
            reply["settled"],
            json!(true),
            "an absent row means the run already settled"
        );
    }

    #[test]
    fn a_settled_run_retires_its_own_row() {
        let child = ScriptedChild::new();
        let runs: Arc<Mutex<HashMap<String, RunEntry>>> = Arc::new(Mutex::new(HashMap::new()));
        runs.lock().expect("runs lock").insert(
            "run-1".to_owned(),
            RunEntry {
                cancelled: Arc::new(AtomicBool::new(false)),
                child: Arc::clone(&child) as Arc<dyn Child>,
            },
        );
        let emitted: Mutex<Vec<(String, Value)>> = Mutex::new(Vec::new());

        let scripted = Arc::clone(&child) as Arc<dyn Child>;
        run_worker(
            WorkerJob {
                runs: &runs,
                child: &scripted,
                config: &config(),
                run_id: "run-1",
                cwd: "/repo",
                prompt: &[json!({ "type": "text", "text": "do it" })],
                cancelled: Arc::new(AtomicBool::new(false)),
            },
            &|event, payload| {
                emitted
                    .lock()
                    .expect("emitted lock")
                    .push((event.to_owned(), payload.clone()));
            },
        );

        assert!(
            runs.lock().expect("runs lock").is_empty(),
            "the settled run leaves no row behind"
        );
        let emitted = emitted.lock().expect("emitted lock");
        assert_eq!(emitted.len(), 1, "one settlement emit");
        assert_eq!(emitted[0].0, crate::wire::EVENT_SETTLED);
        assert_eq!(emitted[0].1["runId"], json!("run-1"));
        assert!(!child.written.lock().expect("written lock").is_empty());
    }
}
