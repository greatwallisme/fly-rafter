// Rust guideline compliant 2026-10-29
//! The three-band wire service (the `'subprocess'` low band, the
//! `'jobs'` 1000+ band, and the `'shell'` 2000+ band) over one export
//! table.
//!
//! The absorption judgment: the dsh bash tool's `startJob` lives here
//! because the process output-source closures cannot cross the wire.
//! `shell.start` registers the command as a job with lazy process
//! readers, the job pump drains the streams into the ring, and
//! `shell.result` serves the foreground projection the promote path's
//! settled-while-waiting arm needs. The dougong instance lock spans a
//! whole wire call, so every handler stays bounded: spawns return at
//! once, waits ride explicit timeouts, and the job wait face is the
//! slice-driven primitive the tool layer polls.

use crate::executors::ProcSlot;
use crate::executors::ShellExecSpec;
use crate::executors::ShellExecutorFace;
use crate::executors::ShellKind;
use crate::executors::ShellRunResult;
use crate::jobs_local::ControllerGuard;
use crate::jobs_local::LocalJobRegistry;
use crate::jobs_types::JobSourceRead;
use crate::jobs_types::JobToolCall;
use crate::recover;
use crate::remote::RemoteSubprocess;
use crate::subprocess::Outcome;
use crate::subprocess::SpawnSpec;
use crate::subprocess::StdinMode;
use crate::subprocess::Stdio;
use crate::subprocess::SubprocessHandle;
use crate::terminal_registry::TerminalRegistry;
use crate::terminal_registry::TerminalSessionSnapshot;
use crate::terminal_session::SendOperation;
use crate::terminal_session::SendResult;
use crate::terminal_session::SessionStatus;
use crate::terminal_session::WaitReason;
use fr_sandbox::seam::SandboxMode;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;

#[cfg(test)]
use crate::executors;
#[cfg(test)]
use crate::executors::{PolicyResolve, SandboxConfine};
#[cfg(test)]
use std::time::{Duration, Instant};

mod service_jobs;
mod service_shell;
mod service_subprocess;
mod service_terminals;
mod wait;
pub(crate) use wait::ms_checked;

/// The owner-keyed live send table row (the wire face's operation
/// handle between the start and settled slices).
type SendSlot = Arc<Mutex<Option<Arc<SendOperation>>>>;

/// Renders one finite number the way dsh `JSON.stringify` does for the
/// error texts.
///
/// Integers render without a decimal tail, everything else in Rust's
/// shortest round-trip form (the f64 Display judgment from the
/// fr-session stateVersion precedent).
#[must_use]
pub fn js_number(value: f64) -> String {
    if value.to_bits() & !(1_u64 << 63) == 0 {
        return "0".to_owned();
    }
    if value.fract() == 0.0 && value.abs() < 1e21 {
        let truncated = value.trunc();
        // Exact equality is the branch predicate itself: trunc() on an
        // integral value is the identity by construction.
        #[expect(
            clippy::float_cmp,
            reason = "trunc() on an integral value is the identity, so the equality is the branch's own definition"
        )]
        if truncated == value {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "the branch bounds the value under 1e21 and integral, so the i128 cast keeps every digit"
            )]
            let as_int = truncated as i128;
            return as_int.to_string();
        }
    }
    value.to_string()
}

/// The stdin disposition on the spawn wire (`"ignore"` or `{"data": …}`,
/// the dsh seam's two model-relevant shapes).
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireStdinPlain {
    /// Leave stdin empty.
    Ignore,
}

/// The batch stdin body.
#[derive(Debug, Serialize, Deserialize)]
pub struct WireStdinData {
    /// The bytes written before the close.
    pub data: String,
}

/// The streamed stdin body (`{"stream": true}`): the caller writes later
/// through `subprocess` `write` and closes with `closeStdin`.
#[derive(Debug, Serialize, Deserialize)]
pub struct WireStdinStream {
    /// The literal `true` marker (a `false` value is refused).
    pub stream: fr_wire::content::TrueOnly,
}

/// The stdin wire shape (string or object).
#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum WireStdin {
    /// The `/dev/null` shape.
    Plain(WireStdinPlain),
    /// The write-then-close shape.
    Data(WireStdinData),
    /// The caller-writes-later shape.
    Stream(WireStdinStream),
}

/// The passthrough output disposition on the spawn wire.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireOutputPlain {
    /// Pass the parent's descriptor through.
    Inherit,
    /// Expose the raw child pipe for streamed `readStream` reads.
    Pipe,
}

/// The bounded-collect output disposition on the spawn wire.
#[derive(Debug, Serialize, Deserialize)]
pub struct WireCollect {
    /// In-memory cap in bytes; overflow keeps the tail.
    pub max_bytes: u64,
    /// Full-stream spill cap; absent disables spilling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spill: Option<crate::subprocess::SpillCap>,
}

/// The stdout/stderr wire shape (string or collect object).
#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum WireOutputMode {
    /// The passthrough shape.
    Plain(WireOutputPlain),
    /// The bounded-collect shape.
    Collect(WireCollect),
}

/// The per-stream dispositions on the spawn wire.
#[derive(Debug, Serialize, Deserialize)]
pub struct WireStdio {
    /// stdin disposition.
    pub stdin: WireStdin,
    /// stdout disposition.
    pub stdout: WireOutputMode,
    /// stderr disposition.
    pub stderr: WireOutputMode,
}

/// The tool-call binding a spawn can carry (the Q16b-3A kill carrier:
/// the abort watcher kills by call id through the jobs 1008 face, which
/// now sweeps this table too).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireToolCall {
    /// Model-issued call identity.
    pub call_id: String,
    /// Root model-requested call, when nested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_call_id: Option<String>,
}

/// The spawn request on the wire (dsh `SubprocessSpawnSpec` plus the
/// fr kill-carrier binding).
#[derive(Debug, Serialize, Deserialize)]
pub struct WireSpawnSpec {
    /// Executable and arguments.
    pub argv: Vec<String>,
    /// Working directory for the child.
    pub cwd: String,
    /// Per-stream dispositions.
    pub stdio: WireStdio,
    /// Positive finite grace period in milliseconds.
    pub grace_ms: f64,
    /// Explicit environment entries over the scrubbed base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<HashMap<String, Option<String>>>,
    /// The tool-call binding the kill carrier sweeps (the search tools'
    /// foreground spawns).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call: Option<WireToolCall>,
}

impl WireSpawnSpec {
    /// Lowers the wire shape onto the domain spawn spec.
    #[must_use]
    pub fn into_domain(self) -> SpawnSpec {
        let stdin = match self.stdio.stdin {
            WireStdin::Plain(_) => StdinMode::Ignore,
            WireStdin::Data(body) => StdinMode::Data(body.data),
            WireStdin::Stream(_) => StdinMode::Stream,
        };
        let stdout = wire_output(self.stdio.stdout);
        let stderr = wire_output(self.stdio.stderr);
        SpawnSpec {
            argv: self.argv,
            cwd: self.cwd,
            stdio: Stdio {
                stdin,
                stdout,
                stderr,
            },
            grace_ms: self.grace_ms,
            env: self.env,
        }
    }
}

/// Lowers one output disposition.
const fn wire_output(mode: WireOutputMode) -> crate::subprocess::OutputMode {
    match mode {
        WireOutputMode::Plain(WireOutputPlain::Inherit) => crate::subprocess::OutputMode::Inherit,
        WireOutputMode::Plain(WireOutputPlain::Pipe) => crate::subprocess::OutputMode::Pipe,
        WireOutputMode::Collect(collect) => {
            crate::subprocess::OutputMode::Collect(crate::subprocess::SubprocessCollect {
                max_bytes: collect.max_bytes,
                spill: collect.spill,
            })
        }
    }
}

/// The foreground projection on the wire (the dsh tool's
/// `canonicalBashResult` DTO; camelCase is the dsh tool-output
/// vocabulary and rides the protocol exemption).
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireRunResult {
    /// Exit code.
    pub exit_code: Option<i32>,
    /// Terminating signal.
    pub signal: Option<String>,
    /// First-cause timeout classification.
    pub timed_out: bool,
    /// First-cause cancellation classification.
    pub aborted: bool,
    /// The effective timeout.
    pub timeout_ms: f64,
    /// Captured stdout.
    pub stdout: WireCollected,
    /// Captured stderr.
    pub stderr: WireCollected,
    /// Sandbox execution facts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<WireSandboxInfo>,
}

/// One captured stream on the wire (dsh `CollectedOutput`).
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireCollected {
    /// Stream text (the tail when truncated).
    pub text: String,
    /// Whether bytes were dropped.
    pub truncated: bool,
    /// The complete-stream file, when one remains.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spill_path: Option<String>,
}

/// Sandbox facts on the wire (dsh `ShellSandboxInfo`).
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireSandboxInfo {
    /// The mode the command ran under.
    pub mode: SandboxMode,
    /// Whether a file operation was denied.
    pub denied: bool,
    /// Enforcement completeness.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enforcement: Option<fr_sandbox::seam::SandboxEnforcement>,
    /// Whether the runner failed before the command could run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner_failed: Option<bool>,
}

impl From<ShellRunResult> for WireRunResult {
    fn from(result: ShellRunResult) -> Self {
        Self {
            exit_code: result.exit_code,
            signal: result.signal,
            timed_out: result.timed_out,
            aborted: result.aborted,
            timeout_ms: result.timeout_ms,
            stdout: wire_collected(result.stdout),
            stderr: wire_collected(result.stderr),
            sandbox: result.sandbox.map(|sandbox| WireSandboxInfo {
                mode: sandbox.mode,
                denied: sandbox.denied,
                enforcement: sandbox.enforcement,
                runner_failed: sandbox.runner_failed,
            }),
        }
    }
}

/// Lowers one captured stream onto the wire.
fn wire_collected(stream: crate::subprocess::CollectedOutput) -> WireCollected {
    WireCollected {
        text: stream.text,
        truncated: stream.truncated,
        spill_path: stream.spill_path,
    }
}

/// The one-shot completion oracle behind the registry hooks' `done` (the
/// dsh `Promise<JobOutcome>` in slot shape: the producer's run thread
/// stores, a late reader waits).
#[derive(Debug, Default)]
struct JobOutcomeSlot {
    outcome: Mutex<Option<crate::jobs_types::JobOutcome>>,
    ready: std::sync::Condvar,
}

impl JobOutcomeSlot {
    /// Stores the terminal outcome and wakes readers.
    fn store(&self, outcome: crate::jobs_types::JobOutcome) {
        let mut slot = recover(&self.outcome);
        *slot = Some(outcome);
        drop(slot);
        self.ready.notify_all();
    }

    /// Waits for and returns the terminal outcome (the never-rejecting
    /// done projection).
    fn load(&self) -> crate::jobs_types::JobOutcome {
        let mut slot = recover(&self.outcome);
        while slot.is_none() {
            slot = self
                .ready
                .wait(slot)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        slot.clone()
            .expect("the loop only exits when an outcome is stored")
    }
}

/// The absorbed process facts one started job keeps for the foreground
/// projection leg.
struct StartedJob {
    /// The slot the run watcher publishes the process into.
    slot: ProcSlot,
    /// The resolved workdir (the canonical result's `cwd`).
    cwd: String,
}

/// One live subprocess table row: the handle plus its kill-carrier
/// binding (the Q16b-3A carrier sweeps rows by call id).
#[derive(Debug, Clone)]
struct SubprocessEntry {
    handle: Arc<SubprocessHandle>,
    tool_call: Option<WireToolCall>,
    /// The lazily-taken raw-pipe readers for the streams spawned with the
    /// `pipe` disposition (`stdout`/`stderr`), keyed by stream name.
    pipes: Arc<Mutex<HashMap<String, Arc<crate::subprocess::PipeChannel>>>>,
}

/// The four-band shell service: the registry, the subprocess handle
/// table, the per-kind executors, the absorbed-process table, and the
/// PTY terminal registry.
pub struct ShellService {
    registry: Arc<LocalJobRegistry>,
    /// The controller attachment keeping `start` open (the dsh
    /// controller handshake; the M1 composition binds the registry and
    /// its controller in one artifact, so the dsh no-controller refusal
    /// text stays pinned but unreachable).
    _controller: ControllerGuard,
    subprocesses: Mutex<HashMap<String, SubprocessEntry>>,
    executors: HashMap<ShellKind, Arc<dyn ShellExecutorFace>>,
    started: Mutex<HashMap<String, StartedJob>>,
    run_threads: Arc<Mutex<Vec<std::thread::JoinHandle<()>>>>,
    /// The PTY session registry (the `'terminals'` 3000+ band).
    terminals: Arc<TerminalRegistry>,
    /// The browser-terminal domain (the `'terminals'` 4000+ web band).
    browser: Arc<crate::terminal_browser::BrowserTerminals>,
    /// The sandbox policy seam (the sidebar Agent terminal backend's
    /// per-Session policy and policy-change checks).
    policy: Arc<dyn crate::executors::PolicyResolve>,
    /// The confinement seam (the sidebar Agent terminal backend's argv
    /// wrap).
    confine: Arc<dyn crate::executors::SandboxConfine>,
    /// Registered sidebar backends keyed by registration token.
    panel_backends: Mutex<HashMap<String, Arc<dyn crate::terminal_registry::TerminalBackend>>>,
    /// The live send operations keyed by `(owner, session id)`.
    sends: Mutex<HashMap<(String, String), Arc<SendOperation>>>,
    /// The copied host vtable (external producer job cancellation rides
    /// its outbound require).
    link: Option<crate::plugin_shell::HostLink>,
    /// The remote subprocess provider bridge when the row selects
    /// `execution-backend: ssh`.
    remote: Option<Arc<dyn RemoteSubprocess>>,
    /// Remote subprocess handle tool-call bindings (the kill sweep face).
    remote_subprocesses: Mutex<HashMap<String, Option<WireToolCall>>>,
}

impl std::fmt::Debug for ShellService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellService")
            .field("executors", &self.executors.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

/// The registered-command arguments on the start wire (dsh passes the
/// command as both the job label and the executed source).
#[derive(Debug, Deserialize)]
pub struct WireStartArgs {
    /// The command source.
    pub command: String,
}

/// One external job's cancel endpoint descriptor.
#[derive(Debug, Clone)]
struct JobCancelEndpoint {
    service: String,
    method: u32,
    payload: Value,
}

/// Parses the `cancel` descriptor of an external job registration.
fn parse_job_cancel(value: &Value) -> Result<JobCancelEndpoint, String> {
    let service = value
        .get("service")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| "jobs register cancel requires service".to_owned())?
        .to_owned();
    let method = value
        .get("method")
        .and_then(Value::as_u64)
        .and_then(|method| u32::try_from(method).ok())
        .ok_or_else(|| "jobs register cancel requires method".to_owned())?;
    let payload = value.get("payload").cloned().unwrap_or_else(|| json!({}));
    Ok(JobCancelEndpoint {
        service,
        method,
        payload,
    })
}

/// The start request on the wire.
#[derive(Debug, Deserialize)]
pub struct WireStart {
    /// Which executor family runs the command.
    pub shell: ShellKind,
    /// The resolved spec (the resolve face's reply, round-tripped).
    pub spec: ShellExecSpec,
    /// The command arguments.
    pub args: WireStartArgs,
    /// The owning session id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// The creating tool invocation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call: Option<JobToolCall>,
    /// The escalation targets this composition advertises (gates the
    /// denial hint in the terminal notes).
    #[serde(default)]
    pub escalation_modes: Vec<SandboxMode>,
    /// The caller commits to await this job (a foreground tool call): reserve
    /// the awaited evidence before the producer can settle.
    #[serde(default)]
    pub awaited: bool,
}

/// The owner/session pair on the send wire.
fn terminal_send_request(request: &Value) -> Result<(String, String), String> {
    let owner = require_str(request, "owner", "terminals send")?;
    let session_id = require_str(request, "sessionId", "terminals send")?;
    Ok((owner, session_id))
}

/// Reads one optional non-negative index argument.
fn optional_index(request: &Value, key: &str) -> Result<Option<usize>, String> {
    match request.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => {
            let raw = value
                .as_u64()
                .ok_or_else(|| format!("terminals {key} must be a non-negative integer"))?;
            #[expect(
                clippy::cast_possible_truncation,
                reason = "the u64 index rides the usize scrollback domain; truncation above usize::MAX is unreachable for retained pages"
            )]
            Ok(Some(raw as usize))
        }
    }
}

/// Lowers one session status onto the wire (the dsh sessionStatus
/// schema; camelCase is the dsh tool-output vocabulary).
fn terminal_status_json(status: &SessionStatus) -> Value {
    match status {
        SessionStatus::Running => json!({ "kind": "running" }),
        SessionStatus::Exited { exit_code, signal } => json!({
            "kind": "exited",
            "exitCode": exit_code,
            "signal": signal,
        }),
    }
}

/// Lowers one snapshot onto the wire (absent optional keys stay
/// absent — the dsh JSON vocabulary).
fn terminal_snapshot_json(snapshot: &TerminalSessionSnapshot) -> Value {
    let mut object = serde_json::Map::new();
    object.insert("sessionId".to_owned(), json!(snapshot.session_id));
    if let Some(name) = &snapshot.name {
        object.insert("name".to_owned(), json!(name));
    }
    object.insert("type".to_owned(), json!(snapshot.backend_type));
    if let Some(pid) = snapshot.pid {
        object.insert("pid".to_owned(), json!(pid));
    }
    object.insert("status".to_owned(), terminal_status_json(&snapshot.status));
    if let Some(control) = &snapshot.control {
        object.insert("control".to_owned(), json!(control));
    }
    Value::Object(object)
}

/// Lowers one spawn result onto the wire.
fn terminal_spawn_json(result: &crate::terminal_registry::TerminalSpawnResult) -> Value {
    let mut object = serde_json::Map::new();
    object.insert("sessionId".to_owned(), json!(result.session_id));
    if let Some(name) = &result.name {
        object.insert("name".to_owned(), json!(name));
    }
    object.insert("type".to_owned(), json!(result.backend_type));
    if let Some(pid) = result.pid {
        object.insert("pid".to_owned(), json!(pid));
    }
    object.insert("status".to_owned(), terminal_status_json(&result.status));
    if let Some(control) = &result.control {
        object.insert("control".to_owned(), json!(control));
    }
    object.insert("motd".to_owned(), json!(result.motd));
    Value::Object(object)
}

/// Lowers one settled send onto the wire.
fn send_result_json(result: &SendResult) -> Value {
    json!({
        "settled": true,
        "viewport": result.viewport,
        "waitReason": wait_reason_word(result.wait_reason),
        "sessionStatus": terminal_status_json(&result.session_status),
        "truncated": result.truncated,
    })
}

/// The dsh wait-reason vocabulary word.
const fn wait_reason_word(reason: WaitReason) -> &'static str {
    match reason {
        WaitReason::StdinRead => "stdin_read",
        WaitReason::InferredIdle => "inferred_idle",
        WaitReason::Timeout => "timeout",
        WaitReason::SessionExit => "session_exit",
    }
}

/// The dsh `sendDetail`: the running arm renders the wait reason, the
/// exited arm renders the exit code, signal, or the unknown fallback.
fn send_detail(result: &SendResult) -> String {
    match &result.session_status {
        SessionStatus::Running => format!("wait: {}", wait_reason_word(result.wait_reason)),
        SessionStatus::Exited { exit_code, signal } => format!(
            "session exited: {}",
            exit_code
                .map(|code| code.to_string())
                .or_else(|| signal.clone())
                .unwrap_or_else(|| "unknown".to_owned())
        ),
    }
}

/// The dsh `renderSendRead`: the delta plus its upstream truncation
/// marker, newline-separated only when the delta lacks the trailing
/// newline.
fn render_send_read(delta: &str, truncated: bool) -> String {
    let separator = if delta.ends_with('\n') || delta.is_empty() {
        ""
    } else {
        "\n"
    };
    if truncated {
        format!("{delta}{separator}[output truncated]")
    } else {
        delta.to_owned()
    }
}

/// Adapts the backend's consuming send reader to a registry pull source
/// (the dsh `sendSource`): each call hands over what arrived since the
/// previous one, so the source counts the bytes it delivered to keep
/// the registry's cursor monotonic; a read before the starter binds the
/// operation delivers nothing.
fn send_source(slot: SendSlot) -> Box<dyn Fn(u64) -> JobSourceRead + Send + Sync> {
    Box::new(move |from| {
        let live = recover(&slot).as_ref().map(Arc::clone);
        let Some(operation) = live else {
            return JobSourceRead {
                text: String::new(),
                next_offset: from,
                lossy: false,
                spill_path: None,
            };
        };
        let (delta, truncated) = operation.read_output();
        let text = render_send_read(&delta, truncated);
        JobSourceRead {
            next_offset: from + text.len() as u64,
            text,
            lossy: false,
            spill_path: None,
        }
    })
}

/// Reads the shell-kind selector (the dsh single `ctx.shell` slot's
/// per-kind resolution; absent selects bash).
fn shell_kind(request: &Value) -> Result<ShellKind, String> {
    match request.get("shell") {
        None | Some(Value::Null) => Ok(ShellKind::Bash),
        Some(word) => ShellKind::parse(word.as_str().unwrap_or_default())
            .ok_or_else(|| format!("unknown shell kind {word}")),
    }
}

/// Reads the common `{id, caller?}` job request.
fn job_request(request: &Value) -> Result<(String, Option<String>), String> {
    let id = require_str(request, "id", "jobs")?;
    let caller = opt_str(request, "caller");
    Ok((id, caller))
}

/// Reads one required string field.
fn require_str(request: &Value, key: &str, face: &str) -> Result<String, String> {
    request
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("{face} payload requires {key}"))
}

/// Reads one optional string field.
fn opt_str(request: &Value, key: &str) -> Option<String> {
    request.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// Reads the `{handle, stream, from}` read request.
fn stream_request(request: &Value) -> Result<(String, String, u64), String> {
    let handle = require_str(request, "handle", "subprocess read")?;
    let stream = require_str(request, "stream", "subprocess read")?;
    let from = request
        .get("from")
        .and_then(Value::as_u64)
        .ok_or_else(|| "subprocess read payload requires from".to_owned())?;
    Ok((handle, stream, from))
}

/// The wait reply: settled carries the exit facts, unsettled does not.
fn outcome_message(outcome: Option<Outcome>, kill_reason: Option<String>) -> Value {
    match outcome {
        Some(outcome) => {
            let mut message = json!({ "settled": true });
            let object = message.as_object_mut().expect("a freshly built object");
            if let Some(exit_code) = outcome.exit_code {
                object.insert("exit_code".to_owned(), json!(exit_code));
            }
            if let Some(signal) = outcome.signal {
                object.insert("signal".to_owned(), json!(signal));
            }
            if let Some(reason) = kill_reason {
                object.insert("kill_reason".to_owned(), json!(reason));
            }
            message
        }
        None => json!({ "settled": false }),
    }
}

#[cfg(test)]
mod pipe_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod watch_tests;
