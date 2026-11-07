// Rust guideline compliant 2026-11-07
//! The host-side execute main loop (dsh `ptc-runtime-node/src/index.ts`
//! lines 105-342, the per-call `run`/`execute` pair, 1:1).
//!
//! One run: validate the bindings, arm the wall timer, resolve the
//! Node executable (decision D2: runtime PATH lookup), confine the
//! launch argv unless the mode is `danger-full-access`, scrub the child
//! environment to the startup whitelist, spawn the private child with
//! the control pipe at fd 7, then drive the wire protocol until the
//! program settles — stdout/stderr pumps admit text into the combined
//! output ledger, the control pump feeds the frame parser, binding
//! calls dispatch to host functions under the pending double cap, and
//! the first settle condition wins. Settlement always fail-closes into
//! one of the eight dsh failure kinds, wrapped by the ledger with the
//! sandbox facts.
//!
//! Threading model: three pump threads (stdout, stderr, control) and a
//! wall-timer thread feed one `std::sync::mpsc` channel; every settle
//! decision runs on the calling thread, so the driver state needs no
//! locks. Cancellation and the deadline are channel events (the timer
//! owns a cancel receiver, so no thread outlives the run).

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvError, Sender};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::bindings::{NamespaceDecl, validate_bindings};
use crate::channel::{ByteTransport, ChannelError, Frame, FrameParser, WriteQueue, send_frame};
use crate::child::process_eval_source;
use crate::config::PtcConfig;
use crate::json_text::json_value_bytes_up_to;
use crate::ledger::{LedgerFailure, LedgerFailureKind, OutputLedger};
use crate::wire::{decode_wire, encode_wire};

/// The complete file-effect policy for one run (the dsh
/// `SandboxExecutionPolicy` wire shape; the production hook bridges it
/// over the `sandbox` service).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyRequest {
    /// The file-effect mode this execution runs under (kebab-case).
    pub mode: String,
    /// Absolute root directory `workspace-write` may write under.
    pub workspace_root: String,
    /// Opaque identity of the calling session; absent for agentless
    /// calls.
    pub session_id: Option<String>,
}

/// One structured runner-failure rule (dsh `RunnerFailureRule`, the
/// fr-sandbox vocabulary the confine reply carries).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RunnerFailureRule {
    /// Optional exit-code gate; `None` matches any nonzero exit.
    pub allowed_exit_codes: Option<Vec<i32>>,
    /// Exact informational stderr lines excluded before signature
    /// matching.
    pub informational_lines: Option<Vec<String>>,
    /// Fatal stderr substrings, matched case-insensitively.
    pub fatal_signatures: Vec<String>,
}

/// The confined launch (dsh `ConfinedArgv`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfinedArgv {
    /// The rewritten argv the child is spawned with.
    pub argv: Vec<String>,
    /// The enforcement report, carried into the run result.
    pub enforcement: Option<String>,
    /// Structured runner-failure rules for the exit classification.
    pub runner_failure_rules: Vec<RunnerFailureRule>,
    /// Denial signatures for the `denied` flag on program errors.
    pub denial_signatures: Vec<String>,
}

/// The sandbox facts attached to every outcome (dsh `PtcRunSandbox`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunSandbox {
    /// The mode the run executed under.
    pub mode: String,
    /// Whether a denial signature matched the failure message.
    pub denied: bool,
    /// The confinement enforcement report, when confinement applied.
    pub enforcement: Option<String>,
}

/// The outcome of one settled run (dsh `PtcRunResult`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOutcome {
    /// The retained program logs.
    pub logs: Vec<String>,
    /// The program completion value, on a clean success with one.
    pub value: Option<Value>,
    /// The failure, on any settle other than clean success.
    pub error: Option<LedgerFailure>,
    /// The sandbox facts.
    pub sandbox: RunSandbox,
}

/// Why the Node executable could not be resolved (decision D2: the
/// `ENOENT`/`EACCES` arms settle the run as `sandbox-unavailable`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ResolveNodeError {
    /// No executable file found on `PATH`.
    #[error("node executable \"{0}\" not found on PATH")]
    NotFound(String),
    /// A candidate was found but is not executable.
    #[error("node candidate \"{0}\" is not executable")]
    PermissionDenied(String),
    /// Any other resolution failure.
    #[error("{0}")]
    Other(String),
}

/// Why confinement failed (dsh `SandboxUnavailableError` vs any other).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfineError {
    /// The sandbox backend could not confine: the run settles
    /// `sandbox-unavailable` with this message.
    #[error("{0}")]
    Unavailable(String),
    /// Any other confine failure: settles `worker-exit`.
    #[error("{0}")]
    Other(String),
}

/// The process exit status (dsh `SubprocessOutcome.exitCode`: a number,
/// or `null` for signal termination).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExitOutcome {
    /// The exit code; `None` is the signal-death spelling.
    pub code: Option<i32>,
}

/// One host binding function (dsh `PtcBindingFunction`): one lossless
/// argument in, a lossless value or an error message out.
pub type BindingFn = Arc<dyn Fn(u64, Value) -> Result<Value, String> + Send + Sync + 'static>;

/// One namespace's declaration plus its host function table (dsh
/// `PtcBindingNamespace`).
pub struct BindingNamespace {
    /// The validated declaration crossing into the boot payload.
    pub decl: NamespaceDecl,
    /// The host functions keyed by member name.
    pub functions: BTreeMap<String, BindingFn>,
}

impl Clone for BindingNamespace {
    fn clone(&self) -> Self {
        Self {
            decl: self.decl.clone(),
            functions: self.functions.clone(),
        }
    }
}

impl std::fmt::Debug for BindingNamespace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BindingNamespace")
            .field("decl", &self.decl)
            .field("functions", &self.functions.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// The resolved inputs for one run (dsh `PtcRunSpec`); construct
/// through [`resolve`] so the directory and deadline invariants hold.
#[derive(Debug, Clone)]
pub struct RunSpec {
    /// The raw TypeScript program body (decision D1: the child strips).
    pub program: String,
    /// The validated binding namespaces with their host functions.
    pub bindings: Vec<BindingNamespace>,
    /// The absolute working directory.
    pub cwd: PathBuf,
    /// The wall-clock budget; `None` disables the timer (the dsh
    /// `timeoutMs === null` arm).
    pub timeout_ms: Option<f64>,
    /// The resolved file-effect policy.
    pub policy: PolicyRequest,
    /// The caller's cancellation handle.
    pub cancel: Cancellation,
}

/// The cancellation handle fused into one run (dsh `AbortController`):
/// whichever source fires first owns the reason, and the run loop
/// observes the abort as a channel event — no polling.
#[derive(Debug, Clone, Default)]
pub struct Cancellation {
    aborted: Arc<AtomicBool>,
    reason: Arc<Mutex<Option<String>>>,
    tx: Arc<Mutex<Option<Sender<DriverEvent>>>>,
    chained: Arc<Mutex<Vec<Self>>>,
}

impl Cancellation {
    /// A handle that has not been cancelled.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Cancels this handle with a reason (dsh `controller.abort(reason)`).
    pub fn cancel(&self, reason: impl Into<String>) {
        let reason = reason.into();
        if !self.aborted.swap(true, Ordering::AcqRel) {
            if let Ok(mut slot) = self.reason.lock() {
                *slot = Some(reason.clone());
            }
            if let Ok(tx) = self.tx.lock()
                && let Some(tx) = tx.as_ref()
            {
                let _ignored = tx.send(DriverEvent::Abort(reason.clone()));
            }
            if let Ok(mut chained) = self.chained.lock() {
                for target in chained.drain(..) {
                    target.cancel(reason.clone());
                }
            }
        }
    }

    /// Whether the run has been cancelled.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.aborted.load(Ordering::Acquire)
    }

    /// The recorded reason, when cancelled.
    #[must_use]
    pub fn cancellation_reason(&self) -> Option<String> {
        self.reason.lock().ok().and_then(|slot| slot.clone())
    }

    /// Chains one dependent handle: `target` cancels with this
    /// handle's reason whenever this handle fires (the `PtcCalls`
    /// admission fuse; an already-fired source propagates
    /// immediately, so no wake-up can be lost).
    pub fn chain_to(&self, target: &Self) {
        if let Some(reason) = self.cancellation_reason() {
            target.cancel(reason);
            return;
        }
        if let Ok(mut chained) = self.chained.lock() {
            if let Some(reason) = self.cancellation_reason() {
                drop(chained);
                target.cancel(reason);
                return;
            }
            chained.push(target.clone());
        }
    }

    /// Wires the run loop's event channel into this handle.
    fn register(&self, tx: Sender<DriverEvent>) {
        if let Ok(mut slot) = self.tx.lock() {
            *slot = Some(tx);
        }
    }

    /// Detaches the event channel at run end (the timer may still hold
    /// a sender; it exits on its own cancel receiver).
    fn deregister(&self) {
        if let Ok(mut slot) = self.tx.lock() {
            *slot = None;
        }
    }
}

/// The spawn request handed to the seam (the dsh `subprocess.spawn`
/// spec).
#[derive(Debug, Clone, PartialEq)]
pub struct SpawnRequest {
    /// The launch argv (already heap-flagged and confined when policy
    /// requires).
    pub argv: Vec<String>,
    /// The absolute working directory.
    pub cwd: PathBuf,
    /// The scrubbed child environment (whitelist plus the control
    /// marker).
    pub env: Vec<(String, String)>,
    /// The managed-termination grace.
    pub grace_ms: f64,
}

/// The child halves after a successful spawn.
pub struct SpawnedChild {
    /// The control pipe read half (the frame pump owns it).
    pub control_read: Box<dyn ByteTransport>,
    /// The control pipe write half (the run loop owns it).
    pub control_write: Box<dyn ByteTransport>,
    /// The raw stdout stream.
    pub stdout: Box<dyn Read + Send>,
    /// The raw stderr stream.
    pub stderr: Box<dyn Read + Send>,
    /// The shared kill face retained for the stop phase.
    pub terminator: Arc<dyn Terminator>,
    /// The reap face moved into the exit-waiter thread.
    pub exit_waiter: Box<dyn ExitWaiter>,
}

impl std::fmt::Debug for SpawnedChild {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpawnedChild")
            .field("control_read", &"..")
            .field("control_write", &"..")
            .field("stdout", &"..")
            .field("stderr", &"..")
            .finish_non_exhaustive()
    }
}

/// The idempotent kill face (dsh `handle.terminate()`; the production
/// impl group-kills).
pub trait Terminator: Send + Sync {
    /// Terminates the process group.
    fn terminate(&self);
}

/// The reap face owned by the exit-waiter thread (dsh `handle.done`).
pub trait ExitWaiter: Send {
    /// Reaps the process, returning its exit status; idempotent across
    /// the exit-waiter thread and any later observation.
    fn wait(&mut self) -> ExitOutcome;
}

/// The sandbox-backed half of the production seams, injected into the
/// local execution seams (the plugin shell bridges these over the
/// `sandbox` service; unit tests script them instead).
pub trait SandboxHooks: Send + Sync {
    /// Confines the launch argv under the policy.
    ///
    /// # Errors
    ///
    /// Returns `Unavailable` for the `sandbox-unavailable` settlement
    /// or `Other` for the `worker-exit` settlement.
    fn confine(
        &self,
        argv: Vec<String>,
        policy: &PolicyRequest,
    ) -> Result<ConfinedArgv, ConfineError>;
    /// Applies the structured runner-failure rules to a settled exit.
    fn classify_runner_failure(
        &self,
        exit_code: Option<i32>,
        stderr_tail: &str,
        rules: &[RunnerFailureRule],
    ) -> Option<String>;
    /// Attributes a spawn rejection to the runner executable.
    fn is_spawn_failure(
        &self,
        error: &std::io::Error,
        runner: Option<&str>,
        workdir: &Path,
    ) -> bool;
}

/// The execution seams (production wiring bridges `confine` and the
/// two classifiers over the `sandbox` service; the spawn plumbing is
/// local to this crate).
pub trait ExecSeams: Send + Sync {
    /// Resolves the Node executable at run time (decision D2: PATH
    /// lookup, `ENOENT`/`EACCES` arms settle `sandbox-unavailable`).
    ///
    /// # Errors
    ///
    /// Returns the resolution refusal (`NotFound`, `PermissionDenied`,
    /// or any other detail) verbatim for the run settlement.
    fn resolve_node(&self) -> Result<PathBuf, ResolveNodeError>;
    /// Spawns the child process.
    ///
    /// # Errors
    ///
    /// Returns the spawn failure; the run classifies it through
    /// [`ExecSeams::is_spawn_failure`].
    fn spawn(&self, request: &SpawnRequest) -> Result<SpawnedChild, std::io::Error>;
    /// Confines the launch argv under the policy (skipped by the
    /// caller for `danger-full-access`).
    ///
    /// # Errors
    ///
    /// Returns `Unavailable` for the `sandbox-unavailable` settlement
    /// or `Other` for the `worker-exit` settlement.
    fn confine(
        &self,
        argv: Vec<String>,
        policy: &PolicyRequest,
    ) -> Result<ConfinedArgv, ConfineError>;
    /// Applies the structured runner-failure rules to a settled exit
    /// (dsh `classifyRunnerFailure`).
    fn classify_runner_failure(
        &self,
        exit_code: Option<i32>,
        stderr_tail: &str,
        rules: &[RunnerFailureRule],
    ) -> Option<String>;
    /// Attributes a spawn rejection to the runner executable (dsh
    /// `isRunnerSpawnFailure`).
    fn is_spawn_failure(
        &self,
        error: &std::io::Error,
        runner: Option<&str>,
        workdir: &Path,
    ) -> bool;
}

/// Resolves caller inputs into a complete run spec (dsh
/// `NodePtcRuntime.resolve`, index.ts lines 85-97).
///
/// # Errors
///
/// Returns the dsh messages: a non-absolute directory, a timeout hint
/// failing the clamp rules, or a binding declaration refusal.
pub fn resolve(
    program: String,
    bindings: Vec<BindingNamespace>,
    cwd: Option<PathBuf>,
    timeout_ms: Option<f64>,
    policy: PolicyRequest,
    cancel: Cancellation,
    config: &PtcConfig,
) -> Result<RunSpec, String> {
    let decls: Vec<NamespaceDecl> = bindings
        .iter()
        .map(|binding| binding.decl.clone())
        .collect();
    validate_bindings(&decls).map_err(|error| error.to_string())?;
    let cwd = cwd.unwrap_or_else(|| PathBuf::from(&policy.workspace_root));
    if !cwd.is_absolute() {
        return Err("ptc-runtime-node: cwd must be absolute".to_owned());
    }
    let timeout_ms = match timeout_ms {
        None => None,
        Some(hint) => Some(
            fr_timeout::clamp_timeout(
                Some(hint),
                config.timeout_ms,
                config.max_timeout_ms,
                "ptc-runtime-node: timeoutMs",
            )
            .map_err(|error| error.to_string())?,
        ),
    };
    Ok(RunSpec {
        program,
        bindings,
        cwd,
        timeout_ms,
        policy,
        cancel,
    })
}

/// Builds the boot payload (dsh `ProgramBootData`, protocol.ts lines
/// 10-21).
///
/// The raw TypeScript program (decision D1: the child strips), the
/// namespace declarations, and the combined output cap. Member names
/// cross verbatim — `__proto__` and dunder spellings are ordinary array
/// entries on the wire.
#[must_use]
pub fn boot_payload(program: &str, decls: &[NamespaceDecl], max_output_bytes: u64) -> Value {
    let namespaces: Vec<Value> = decls
        .iter()
        .map(|decl| {
            let mut namespace = serde_json::Map::new();
            namespace.insert("global".to_owned(), Value::String(decl.global.clone()));
            namespace.insert(
                "names".to_owned(),
                Value::Array(decl.names.iter().cloned().map(Value::String).collect()),
            );
            if let Some(class) = &decl.error_class {
                namespace.insert(
                    "errorClass".to_owned(),
                    json!({
                        "name": class.name,
                        "memberNameProperty": class.member_name_property,
                    }),
                );
            }
            Value::Object(namespace)
        })
        .collect();
    json!({
        "code": program,
        "namespaces": namespaces,
        "maxOutputBytes": max_output_bytes,
    })
}

/// The dsh `messageOf` helper: an error's message, else the value's
/// string form.
fn message_of(error: &str) -> String {
    error.to_owned()
}

/// One driver-channel event.
#[derive(Debug)]
enum DriverEvent {
    /// Decoded program output text (admitted into the ledger).
    OutputChunk {
        /// Whether this is stderr (stdout otherwise).
        stderr: bool,
        /// The decoded text chunk.
        text: String,
    },
    /// One output stream's end: clean EOF or a transport error message.
    OutputEnded {
        /// Whether this is stderr (stdout otherwise).
        stderr: bool,
        /// Whether the stream ended at EOF (an error message otherwise).
        end: Result<(), String>,
    },
    /// One control frame off the wire.
    ControlFrame(Frame),
    /// A control-channel parse failure (protocol class).
    ControlFailed(ChannelError),
    /// The control transport ended or failed (io class).
    ControlEnded(String),
    /// The child process exited.
    ChildExited(ExitOutcome),
    /// One binding call settled on its helper thread.
    BindingReply {
        /// The program-issued correlation id.
        id: u64,
        /// The frame byte count released from the pending budget.
        bytes: u64,
        /// The host function's result.
        result: Result<Value, String>,
    },
    /// Cancellation reached the loop.
    Abort(String),
    /// The wall-clock budget expired.
    Deadline,
}

/// The incremental UTF-8 decoder for one output stream (the dsh
/// per-stream `TextDecoder('utf-8', { ignoreBOM: true })` streaming
/// contract): partial code points at a chunk boundary carry into the
/// next chunk, invalid bytes become the replacement character and the
/// walk continues.
struct Utf8Tail {
    pending: Vec<u8>,
}

impl Utf8Tail {
    /// An empty decoder.
    #[must_use]
    const fn new() -> Self {
        Self {
            pending: Vec::new(),
        }
    }

    /// Decodes one chunk, returning the complete prefix text; any
    /// incomplete tail or skipped invalid byte stays pending.
    fn decode(&mut self, chunk: &[u8]) -> String {
        self.pending.extend_from_slice(chunk);
        let mut out = String::new();
        loop {
            match std::str::from_utf8(&self.pending) {
                Ok(valid) => {
                    out.push_str(valid);
                    self.pending.clear();
                    break;
                }
                Err(error) => {
                    let up_to = error.valid_up_to();
                    out.push_str(&String::from_utf8_lossy(&self.pending[..up_to]));
                    if let Some(bad) = error.error_len() {
                        // One replacement character per invalid
                        // sequence, then continue after it.
                        out.push('\u{fffd}');
                        self.pending.drain(..up_to + bad);
                    } else {
                        self.pending.drain(..up_to);
                        break;
                    }
                }
            }
        }
        out
    }

    /// Flushes the decoder at stream end (the dsh final `decode()`):
    /// an incomplete tail becomes one replacement character.
    fn flush(&mut self) -> String {
        if self.pending.is_empty() {
            return String::new();
        }
        let rest = std::mem::take(&mut self.pending);
        String::from_utf8_lossy(&rest).into_owned()
    }
}

/// Pumps one output stream into the driver channel.
fn pump_output(stderr: bool, mut reader: Box<dyn Read + Send>, tx: &Sender<DriverEvent>) {
    let mut tail = Utf8Tail::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => {
                let rest = tail.flush();
                if !rest.is_empty()
                    && tx
                        .send(DriverEvent::OutputChunk { stderr, text: rest })
                        .is_err()
                {
                    return;
                }
                let _ignored = tx.send(DriverEvent::OutputEnded {
                    stderr,
                    end: Ok(()),
                });
                return;
            }
            Ok(read) => {
                let text = tail.decode(&buffer[..read]);
                if !text.is_empty() && tx.send(DriverEvent::OutputChunk { stderr, text }).is_err() {
                    return;
                }
            }
            Err(error) => {
                let _ignored = tx.send(DriverEvent::OutputEnded {
                    stderr,
                    end: Err(error.to_string()),
                });
                return;
            }
        }
    }
}

/// Pumps the control pipe into the frame parser and the driver
/// channel.
fn pump_control(
    mut transport: Box<dyn ByteTransport>,
    max_frame_bytes: u64,
    tx: &Sender<DriverEvent>,
) {
    let mut parser = FrameParser::new(max_frame_bytes);
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        match transport.read(&mut buffer) {
            Ok(0) => {
                let _ignored = tx.send(DriverEvent::ControlEnded(
                    "control channel ended before the program settled".to_owned(),
                ));
                return;
            }
            Ok(read) => {
                let mut frames = Vec::new();
                match parser.feed(&buffer[..read], &mut frames) {
                    Ok(()) => {
                        for frame in frames {
                            if tx.send(DriverEvent::ControlFrame(frame)).is_err() {
                                return;
                            }
                        }
                    }
                    Err(error) => {
                        let _ignored = tx.send(DriverEvent::ControlFailed(error));
                        return;
                    }
                }
            }
            Err(error) => {
                let _ignored = tx.send(DriverEvent::ControlEnded(error.to_string()));
                return;
            }
        }
    }
}

/// The settle decision taken by the run loop.
struct Settlement {
    /// The failure, when the run did not succeed.
    failure: Option<LedgerFailure>,
    /// The completion value, on a clean success with one.
    value: Option<Value>,
}

/// The run-loop state owned by the calling thread (every settle
/// decision is single-threaded; the pumps only send events).
struct RunDriver {
    config: PtcConfig,
    ledger: OutputLedger,
    logs: Vec<String>,
    stderr_tail: String,
    sandbox: RunSandbox,
    output_overflow: bool,
    overflow_outcome: Option<crate::ledger::LedgerOutcome>,
    settled: Option<Settlement>,
    ready: bool,
    deadline_ms: Option<f64>,
    next_call_id: u64,
    pending_calls: u64,
    pending_bytes: u64,
    control_write: Option<Box<dyn ByteTransport>>,
    write_queue: WriteQueue,
    bindings: BTreeMap<String, BindingNamespace>,
    confined: Option<ConfinedArgv>,
    boot_payload: Value,
    stdout_end: StreamEnd,
    stderr_end: StreamEnd,
}

/// The drain-observation state of one output stream (the dsh
/// per-stream `end`/`error` outcome pair).
#[derive(Debug, Default)]
struct StreamEnd {
    /// Whether the stream's end event arrived.
    ended: bool,
    /// Whether the ending was a clean EOF.
    clean: bool,
}

/// Converts one validated positive-safe-integer config field (the
/// `PtcConfig::validate` gate ran before any run) into its working
/// integer type.
///
/// # Panics
///
/// Never: the validation gate guarantees a finite, non-negative,
/// integral value below 2^53, which `f64 as u64` converts exactly; the
/// lint expects are the compiler-checked statement of that gate.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "PtcConfig::validate gates the value to a non-negative safe integer"
)]
fn config_u64(value: f64) -> u64 {
    debug_assert!(
        crate::config::is_safe_integer(value) && value >= 0.0,
        "config fields are validated safe integers before execute"
    );
    value as u64
}

impl RunDriver {
    /// Opens the driver state for one run (the control write half
    /// arrives with the spawned child).
    fn new(spec: &RunSpec, config: &PtcConfig) -> Self {
        let ledger = OutputLedger::new(config_u64(config.max_output_bytes), None);
        let bindings = spec
            .bindings
            .iter()
            .map(|binding| (binding.decl.global.clone(), binding.clone()))
            .collect();
        let decls: Vec<NamespaceDecl> = spec
            .bindings
            .iter()
            .map(|binding| binding.decl.clone())
            .collect();
        let boot_payload = boot_payload(&spec.program, &decls, config_u64(config.max_output_bytes));
        Self {
            config: config.clone(),
            ledger,
            logs: Vec::new(),
            stderr_tail: String::new(),
            sandbox: RunSandbox {
                mode: spec.policy.mode.clone(),
                denied: false,
                enforcement: None,
            },
            output_overflow: false,
            overflow_outcome: None,
            settled: None,
            ready: false,
            deadline_ms: spec.timeout_ms,
            next_call_id: 1,
            pending_calls: 0,
            pending_bytes: 0,
            control_write: None,
            write_queue: WriteQueue::new(config_u64(config.max_message_bytes)),
            bindings,
            confined: None,
            boot_payload,
            stdout_end: StreamEnd::default(),
            stderr_end: StreamEnd::default(),
        }
    }

    /// Records one settle decision; the first arm wins (dsh `finish`).
    fn finish(&mut self, failure: Option<LedgerFailure>, value: Option<Value>) {
        if self.settled.is_some() {
            return;
        }
        self.settled = Some(Settlement { failure, value });
    }

    /// Settles with a protocol failure (the dsh `protocolFailure`
    /// helper).
    fn protocol_failure(&mut self, message: String) {
        self.finish(
            Some(LedgerFailure {
                kind: LedgerFailureKind::Protocol,
                message,
            }),
            None,
        );
    }

    /// Admits one program output chunk (dsh `admit`): overflow flips
    /// the shared output-limit flag, stashes the fixed
    /// already-includes-the-text outcome, and settles.
    fn admit(&mut self, text: String) {
        if self.output_overflow {
            return;
        }
        if !self.ledger.admit(&text, &mut self.logs) {
            self.output_overflow = true;
            let mut with_text = self.logs.clone();
            with_text.push(text);
            self.overflow_outcome = Some(self.ledger.limit(&with_text));
            self.finish(
                Some(LedgerFailure {
                    kind: LedgerFailureKind::OutputLimit,
                    message: format!(
                        "outer output exceeded {} bytes",
                        self.config.max_output_bytes
                    ),
                }),
                None,
            );
        }
    }

    /// Appends to the bounded stderr tail (the dsh running
    /// `slice(-maxOutputBytes)` diagnostic capture, kept on a char
    /// boundary).
    fn push_stderr(&mut self, text: &str) {
        self.stderr_tail.push_str(text);
        let max = usize::try_from(config_u64(self.config.max_output_bytes)).unwrap_or(usize::MAX);
        if self.stderr_tail.len() > max {
            let mut start = self.stderr_tail.len() - max;
            while !self.stderr_tail.is_char_boundary(start) {
                start += 1;
            }
            self.stderr_tail.drain(..start);
        }
    }

    /// Sends one frame on the control pipe; a send failure settles as
    /// protocol (the dsh boot/reply `catch` arms).
    fn send_control(&mut self, frame: &Value) {
        let Some(transport) = self.control_write.as_mut() else {
            return;
        };
        if let Err(error) = send_frame(transport.as_mut(), frame, &self.write_queue) {
            self.protocol_failure(error.to_string());
        }
    }

    /// Handles one driver event.
    fn handle(&mut self, event: DriverEvent, tx: &Sender<DriverEvent>, seams: &dyn ExecSeams) {
        match event {
            DriverEvent::OutputChunk { stderr, text } => {
                if stderr {
                    self.push_stderr(&text);
                }
                self.admit(text);
            }
            DriverEvent::OutputEnded { stderr, end } => {
                let stream_end = if stderr {
                    &mut self.stderr_end
                } else {
                    &mut self.stdout_end
                };
                stream_end.ended = true;
                match end {
                    Ok(()) => stream_end.clean = true,
                    Err(message) => {
                        // The dsh stream-error arm: the run settles
                        // worker-exit with the transport message.
                        self.finish(
                            Some(LedgerFailure {
                                kind: LedgerFailureKind::WorkerExit,
                                message: message_of(&message),
                            }),
                            None,
                        );
                    }
                }
            }
            DriverEvent::ControlFrame(frame) => self.handle_frame(&frame, tx),
            DriverEvent::ControlFailed(error) => self.protocol_failure(error.to_string()),
            DriverEvent::ControlEnded(message) => {
                // The dsh transport io failure: after readiness the run
                // settles worker-exit; before readiness the exit-waiter
                // event owns the classification.
                if self.ready {
                    self.finish(
                        Some(LedgerFailure {
                            kind: LedgerFailureKind::WorkerExit,
                            message,
                        }),
                        None,
                    );
                }
            }
            DriverEvent::ChildExited(outcome) => {
                // The mpsc queue is the dsh macrotask queue: every
                // frame sent before the exit lands before the exit
                // event, which is exactly the dsh `setImmediate`
                // deferral the exit classification documents.
                self.classify_exit(outcome, seams);
            }
            DriverEvent::BindingReply { id, bytes, result } => self.handle_reply(id, bytes, result),
            DriverEvent::Abort(reason) => {
                self.finish(
                    Some(LedgerFailure {
                        kind: LedgerFailureKind::Abort,
                        message: reason,
                    }),
                    None,
                );
            }
            DriverEvent::Deadline => {
                let ms = self.deadline_ms.unwrap_or_default();
                self.finish(
                    Some(LedgerFailure {
                        kind: LedgerFailureKind::Timeout,
                        message: format!("execution deadline reached ({ms}ms)"),
                    }),
                    None,
                );
            }
        }
    }

    /// Handles one control frame (dsh transport receive callback,
    /// index.ts lines 276-332).
    fn handle_frame(&mut self, frame: &Frame, tx: &Sender<DriverEvent>) {
        if !frame.value.is_object() {
            self.protocol_failure("invalid control frame".to_owned());
            return;
        }
        let frame_type = frame
            .value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !self.ready {
            if frame_type != "ready" {
                self.protocol_failure(
                    "program frame arrived before bootstrap readiness".to_owned(),
                );
                return;
            }
            self.ready = true;
            // The dsh readiness handshake: answer with the boot
            // payload (the raw TypeScript program, the namespace
            // declarations, and the combined output cap).
            let boot = json!({ "type": "boot", "data": self.boot_payload });
            self.send_control(&boot);
            return;
        }
        match frame_type {
            "ready" => {
                // A second ready frame is unknown traffic once the
                // handshake completed (the dsh switch falls through to
                // the default arm).
                self.protocol_failure("unknown control message".to_owned());
            }
            "log" => match frame.value.get("text").and_then(Value::as_str) {
                Some(text) => self.admit(text.to_owned()),
                None => self.protocol_failure("invalid log frame".to_owned()),
            },
            "output-limit" => {
                self.output_overflow = true;
                self.finish(None, None);
            }
            "done" => self.handle_done(&frame.value),
            "call" => self.handle_call(&frame.value, frame.bytes, tx),
            _ => self.protocol_failure("unknown control message".to_owned()),
        }
    }

    /// Handles the terminal done frame (dsh index.ts lines 290-306).
    fn handle_done(&mut self, frame: &Value) {
        if let Some(error) = frame.get("error") {
            let Some(object) = error.as_object() else {
                self.protocol_failure("invalid terminal error".to_owned());
                return;
            };
            let Some(message) = object.get("message").and_then(Value::as_str) else {
                self.protocol_failure("invalid terminal error".to_owned());
                return;
            };
            let Some(kind) = object.get("kind").and_then(Value::as_str) else {
                self.protocol_failure("invalid terminal error".to_owned());
                return;
            };
            let kind = match kind {
                "exception" => LedgerFailureKind::Exception,
                "invalid-output" => LedgerFailureKind::InvalidOutput,
                "output-limit" => LedgerFailureKind::OutputLimit,
                _ => {
                    self.protocol_failure("invalid terminal error".to_owned());
                    return;
                }
            };
            let failure = LedgerFailure {
                kind,
                message: message.to_owned(),
            };
            if let Some(confined) = &self.confined {
                let lowered = failure.message.to_lowercase();
                self.sandbox.denied = confined
                    .denial_signatures
                    .iter()
                    .any(|signature| lowered.contains(&signature.to_lowercase()));
            }
            if kind == LedgerFailureKind::OutputLimit {
                self.output_overflow = true;
            }
            self.finish(Some(failure), None);
            return;
        }
        match frame.get("value") {
            None => self.finish(None, None),
            Some(raw) => match decode_wire(raw) {
                Some(value) => self.finish(None, Some(value)),
                None => self.finish(
                    Some(LedgerFailure {
                        kind: LedgerFailureKind::InvalidOutput,
                        message: "program completion must be lossless JSON".to_owned(),
                    }),
                    None,
                ),
            },
        }
    }

    /// Handles one binding call frame (dsh index.ts lines 307-325).
    fn handle_call(&mut self, frame: &Value, bytes: u64, tx: &Sender<DriverEvent>) {
        let valid_identity = frame.get("id").and_then(Value::as_u64) == Some(self.next_call_id)
            && frame.get("global").is_some_and(Value::is_string)
            && frame.get("name").is_some_and(Value::is_string);
        if !valid_identity {
            self.protocol_failure("invalid binding call identity".to_owned());
            return;
        }
        self.next_call_id += 1;
        let global = frame
            .get("global")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let name = frame
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let Some(function) = self
            .bindings
            .get(&global)
            .and_then(|namespace| namespace.functions.get(&name))
            .map(Arc::clone)
        else {
            self.protocol_failure("program requested an undeclared binding".to_owned());
            return;
        };
        let Some(args) = frame.get("args").and_then(decode_wire) else {
            self.protocol_failure("binding arguments must be lossless JSON".to_owned());
            return;
        };
        self.pending_calls += 1;
        self.pending_bytes += bytes;
        if self.pending_calls > config_u64(self.config.max_pending_calls)
            || self.pending_bytes > config_u64(self.config.max_message_bytes)
        {
            self.protocol_failure("pending binding calls exceed configured limits".to_owned());
            return;
        }
        let id = self.next_call_id - 1;
        let sender = tx.clone();
        let spawned = std::thread::Builder::new()
            .name("fr-ptc-binding-call".to_owned())
            .spawn(move || {
                let result = function(id, args);
                let _ignored = sender.send(DriverEvent::BindingReply { id, bytes, result });
            });
        if spawned.is_err() {
            // A thread-spawn failure is a transport-class settlement
            // (the run cannot answer the program anymore).
            self.pending_calls -= 1;
            self.pending_bytes -= bytes;
            self.protocol_failure("binding call could not be dispatched".to_owned());
        }
    }

    /// Handles one settled binding call (dsh index.ts lines 317-324).
    fn handle_reply(&mut self, id: u64, bytes: u64, result: Result<Value, String>) {
        self.pending_calls -= 1;
        self.pending_bytes -= bytes;
        if self.settled.is_some() {
            return;
        }
        let reply = match result {
            Ok(value) => encode_wire(&value).map_or_else(
                || {
                    json!({
                        "type": "reply",
                        "id": id,
                        "ok": false,
                        "message": "binding resolution must be lossless JSON",
                    })
                },
                |tokens| {
                    json!({ "type": "reply", "id": id, "ok": true, "value": Value::Array(tokens) })
                },
            ),
            Err(message) => json!({ "type": "reply", "id": id, "ok": false, "message": message }),
        };
        self.send_control(&reply);
    }

    /// Classifies a child exit observed before settlement (dsh
    /// `processFinished`, index.ts lines 270-275).
    fn classify_exit(&mut self, outcome: ExitOutcome, seams: &dyn ExecSeams) {
        if self.settled.is_some() {
            return;
        }
        let classified = self.confined.as_ref().and_then(|confined| {
            seams.classify_runner_failure(
                outcome.code,
                &self.stderr_tail,
                &confined.runner_failure_rules,
            )
        });
        let failure = if classified.is_some() {
            LedgerFailure {
                kind: LedgerFailureKind::SandboxUnavailable,
                message: self.stderr_tail.clone(),
            }
        } else {
            let code = outcome
                .code
                .map_or_else(|| "null".to_owned(), |code| code.to_string());
            let mut message = format!("Node process exited before completing ({code})");
            if !self.stderr_tail.is_empty() {
                message.push_str(": ");
                message.push_str(&self.stderr_tail);
            }
            LedgerFailure {
                kind: LedgerFailureKind::WorkerExit,
                message,
            }
        };
        self.finish(Some(failure), None);
    }
}

/// The child environment (dsh index.ts lines 224-226): only the
/// startup whitelist crosses, plus the private control marker the
/// child's opener consumes before program code runs.
pub(crate) fn child_environment() -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = ["PATH", "PATHEXT", "SYSTEMROOT", "WINDIR", "TEMP", "TMP"]
        .iter()
        .filter_map(|name| {
            std::env::var(name)
                .ok()
                .map(|value| ((*name).to_owned(), value))
        })
        .collect();
    env.push(("DSH_SUBPROCESS_CONTROL".to_owned(), "pipe".to_owned()));
    env
}

/// One pre-spawn settlement arm (resolution, confinement, and spawn
/// failures all settle the run before any pump starts).
enum PrespawnOutcome {
    /// The child is ready for the pumps.
    Spawned(SpawnedChild),
    /// The run settled before spawn.
    Settled(LedgerFailure),
}

/// Runs the pre-spawn sequence (dsh `execute` lines 196-231):
/// resolve the executable, honour an early cancellation, confine
/// unless the mode is `danger-full-access`, honour cancellation again,
/// then spawn with the scrubbed environment.
fn pre_spawn(
    spec: &RunSpec,
    config: &PtcConfig,
    seams: &dyn ExecSeams,
    driver: &mut RunDriver,
) -> PrespawnOutcome {
    if let Some(reason) = early_cancel_reason(spec) {
        return PrespawnOutcome::Settled(LedgerFailure {
            kind: LedgerFailureKind::Abort,
            message: reason,
        });
    }
    let executable = match seams.resolve_node() {
        Ok(executable) => executable,
        Err(error) => {
            let kind = match error {
                ResolveNodeError::NotFound(_) | ResolveNodeError::PermissionDenied(_) => {
                    LedgerFailureKind::SandboxUnavailable
                }
                ResolveNodeError::Other(_) => LedgerFailureKind::WorkerExit,
            };
            return PrespawnOutcome::Settled(LedgerFailure {
                kind,
                message: error.to_string(),
            });
        }
    };
    let frame_limit = u32::try_from(config_u64(config.max_message_bytes)).unwrap_or(u32::MAX);
    let source = process_eval_source(frame_limit);
    let heap_mb = config.max_old_generation_size_mb.trunc();
    let argv = vec![
        executable.to_string_lossy().into_owned(),
        format!("--max-old-space-size={heap_mb}"),
        "--input-type=module".to_owned(),
        "--eval".to_owned(),
        source,
    ];
    if let Some(reason) = early_cancel_reason(spec) {
        return PrespawnOutcome::Settled(LedgerFailure {
            kind: LedgerFailureKind::Abort,
            message: reason,
        });
    }
    let confined = if spec.policy.mode == "danger-full-access" {
        None
    } else {
        match seams.confine(argv.clone(), &spec.policy) {
            Ok(confined) => Some(confined),
            Err(ConfineError::Unavailable(message)) => {
                return PrespawnOutcome::Settled(LedgerFailure {
                    kind: LedgerFailureKind::SandboxUnavailable,
                    message,
                });
            }
            Err(ConfineError::Other(message)) => {
                return PrespawnOutcome::Settled(LedgerFailure {
                    kind: LedgerFailureKind::WorkerExit,
                    message,
                });
            }
        }
    };
    if let Some(confined) = &confined {
        driver.sandbox.enforcement.clone_from(&confined.enforcement);
    }
    driver.confined.clone_from(&confined);
    if let Some(reason) = early_cancel_reason(spec) {
        return PrespawnOutcome::Settled(LedgerFailure {
            kind: LedgerFailureKind::Abort,
            message: reason,
        });
    }
    let launch_argv = confined.map_or(argv, |confined| confined.argv);
    let request = SpawnRequest {
        argv: launch_argv,
        cwd: spec.cwd.clone(),
        env: child_environment(),
        grace_ms: config.grace_ms,
    };
    match seams.spawn(&request) {
        Ok(child) => PrespawnOutcome::Spawned(child),
        Err(error) => {
            let spawn_failure = driver.confined.as_ref().is_some_and(|confined| {
                seams.is_spawn_failure(&error, confined.argv.first().map(String::as_str), &spec.cwd)
            });
            let kind = if spawn_failure {
                LedgerFailureKind::SandboxUnavailable
            } else {
                LedgerFailureKind::WorkerExit
            };
            PrespawnOutcome::Settled(LedgerFailure {
                kind,
                message: error.to_string(),
            })
        }
    }
}

/// The cancellation reason when the run was cancelled before launch.
fn early_cancel_reason(spec: &RunSpec) -> Option<String> {
    spec.cancel.is_cancelled().then(|| {
        spec.cancel
            .cancellation_reason()
            .unwrap_or_else(|| "aborted".to_owned())
    })
}

/// Builds the worker-exit failure shorthand.
fn worker_exit(message: impl Into<String>) -> LedgerFailure {
    LedgerFailure {
        kind: LedgerFailureKind::WorkerExit,
        message: message.into(),
    }
}

/// Terminates the child and drains both output streams under the grace
/// budget (dsh `terminateProcess`, output-stream.ts lines 38-51).
/// Returns whether both streams ended cleanly.
fn stop(
    terminator: Option<&dyn Terminator>,
    rx: &Receiver<DriverEvent>,
    driver: &mut RunDriver,
) -> bool {
    if let Some(terminator) = terminator {
        terminator.terminate();
    }
    // The exit-waiter thread owns the reap (the dsh `await handle.done`
    // sequencing); here we only bound the pipe drain.
    let grace = Duration::from_secs_f64(driver.config.grace_ms.max(0.0) / 1000.0);
    let deadline = Instant::now() + grace;
    while !(driver.stdout_end.ended && driver.stderr_end.ended) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        match rx.recv_timeout(remaining) {
            Ok(DriverEvent::OutputEnded { stderr, end }) => {
                let stream_end = if stderr {
                    &mut driver.stderr_end
                } else {
                    &mut driver.stdout_end
                };
                stream_end.ended = true;
                stream_end.clean = end.is_ok();
            }
            // Channel-closed semantics: settle already happened; the
            // stop phase only observes the stream endings.
            Ok(_) => {}
            Err(_) => break,
        }
    }
    driver.stdout_end.ended
        && driver.stdout_end.clean
        && driver.stderr_end.ended
        && driver.stderr_end.clean
}

/// Executes one resolved run to its settle (dsh `execute`, index.ts
/// lines 132-342). This is the per-call entry; the persistent REPL and
/// the sub-dispatch driver lane land in the bridge slice.
#[must_use]
pub fn execute(spec: &RunSpec, config: &PtcConfig, seams: &dyn ExecSeams) -> RunOutcome {
    let mut driver = RunDriver::new(spec, config);
    match pre_spawn(spec, config, seams, &mut driver) {
        PrespawnOutcome::Settled(failure) => {
            driver.finish(Some(failure), None);
            finish_outcome(driver)
        }
        PrespawnOutcome::Spawned(child) => run_loop(spec, config, seams, driver, child),
    }
}

/// Arms the wall timer and the cancellation wiring, runs the event
/// loop, and assembles the settled outcome.
fn run_loop(
    spec: &RunSpec,
    config: &PtcConfig,
    seams: &dyn ExecSeams,
    mut driver: RunDriver,
    child: SpawnedChild,
) -> RunOutcome {
    let (tx, rx) = std::sync::mpsc::channel();
    spec.cancel.register(tx.clone());
    let timer_cancel = arm_wall_timer(spec, &tx);
    let SpawnedChild {
        control_read,
        control_write,
        stdout,
        stderr,
        terminator,
        mut exit_waiter,
    } = child;
    driver.control_write = Some(control_write);
    let max_frame_bytes = config_u64(config.max_message_bytes);
    let stdout_tx = tx.clone();
    let stderr_tx = tx.clone();
    let control_tx = tx.clone();
    let exit_tx = tx.clone();
    let spawn_results = [
        std::thread::Builder::new()
            .name("fr-ptc-stdout-pump".to_owned())
            .spawn(move || pump_output(false, stdout, &stdout_tx))
            .map(|_| ()),
        std::thread::Builder::new()
            .name("fr-ptc-stderr-pump".to_owned())
            .spawn(move || pump_output(true, stderr, &stderr_tx))
            .map(|_| ()),
        std::thread::Builder::new()
            .name("fr-ptc-control-pump".to_owned())
            .spawn(move || pump_control(control_read, max_frame_bytes, &control_tx))
            .map(|_| ()),
        std::thread::Builder::new()
            .name("fr-ptc-exit-waiter".to_owned())
            .spawn(move || {
                let outcome = exit_waiter.wait();
                send_exit(&exit_tx, outcome);
            })
            .map(|_| ()),
    ];
    if spawn_results.iter().any(Result::is_err) {
        driver.finish(Some(worker_exit("fr-ptc: pump thread spawn failed")), None);
    }
    // The event loop: every settle decision happens here.
    while driver.settled.is_none() {
        match rx.recv() {
            Ok(event) => driver.handle(event, &tx, seams),
            Err(RecvError) => {
                driver.finish(
                    Some(worker_exit(
                        "control channel ended before the program settled",
                    )),
                    None,
                );
            }
        }
    }
    drop(timer_cancel);
    spec.cancel.deregister();
    let drained = stop(Some(terminator.as_ref()), &rx, &mut driver);
    let mut settlement = driver.settled.take().unwrap_or(Settlement {
        failure: Some(worker_exit("run loop ended without a settlement")),
        value: None,
    });
    if !drained && settlement.failure.is_none() {
        settlement.failure = Some(worker_exit("Node process output did not close cleanly"));
    }
    driver.settled = Some(settlement);
    finish_outcome(driver)
}

/// Sends one exit status into the channel.
fn send_exit(tx: &Sender<DriverEvent>, outcome: ExitOutcome) {
    let _ignored = tx.send(DriverEvent::ChildExited(outcome));
}

/// The wall-timer arm (dsh `setTimeout` at index.ts lines 153-154): one
/// thread sleeps until the deadline, then sends the Deadline event;
/// dropping the returned sender cancels the wake so no thread outlives
/// the run.
fn arm_wall_timer(spec: &RunSpec, tx: &Sender<DriverEvent>) -> Option<Sender<()>> {
    let deadline_ms = spec.timeout_ms?;
    let (cancel_tx, cancel_rx) = std::sync::mpsc::channel::<()>();
    let tx = tx.clone();
    let spawned = std::thread::Builder::new()
        .name("fr-ptc-wall-timer".to_owned())
        .spawn(move || {
            let remaining = Duration::from_secs_f64(deadline_ms.max(0.0) / 1000.0);
            if matches!(
                cancel_rx.recv_timeout(remaining),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ) {
                let _ignored = tx.send(DriverEvent::Deadline);
            }
        });
    spawned.ok().map(|_| cancel_tx)
}

/// Builds the final outcome from the settled driver (dsh `finish`'s
/// outcome assembly, index.ts lines 171-184).
fn finish_outcome(mut driver: RunDriver) -> RunOutcome {
    let settlement = driver.settled.take().unwrap_or(Settlement {
        failure: Some(worker_exit("run ended without a settlement")),
        value: None,
    });
    let logs = std::mem::take(&mut driver.logs);
    let outcome = if driver.output_overflow {
        driver
            .overflow_outcome
            .take()
            .unwrap_or_else(|| driver.ledger.limit(&logs))
    } else if let Some(failure) = settlement.failure {
        driver.ledger.failure(logs, failure)
    } else {
        let measure = settlement
            .value
            .as_ref()
            .and_then(|value| json_value_bytes_up_to(value, u64::MAX));
        driver.ledger.success(logs, measure)
    };
    let value = if outcome.error.is_none() {
        settlement.value
    } else {
        None
    };
    RunOutcome {
        logs: outcome.logs,
        value,
        error: outcome.error,
        sandbox: driver.sandbox.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::ErrorClassDecl;
    use std::collections::VecDeque;
    use std::sync::Condvar;

    /// One boolean wake latch: the flag a held reader, the exit
    /// state, or a release gate waits on, paired with its condvar.
    type BoolLatch = Arc<(Mutex<bool>, Condvar)>;

    /// One counting latch: the invocation counter the pending-cap
    /// helper threads report into, paired with its condvar.
    type CountLatch = Arc<(Mutex<u32>, Condvar)>;

    /// One single-direction in-memory pipe end; the writer appends to
    /// the shared queue, the reader blocks on it (a scripted control
    /// pipe or output stream).
    #[derive(Debug, Clone)]
    struct PipeEnd {
        shared: Arc<(Mutex<VecDeque<u8>>, Condvar, AtomicBool)>,
    }

    impl PipeEnd {
        /// A connected pair: bytes written to either end are read from
        /// the other.
        fn pair() -> (Self, Self) {
            let shared = Arc::new((
                Mutex::new(VecDeque::new()),
                Condvar::new(),
                AtomicBool::new(false),
            ));
            (
                Self {
                    shared: Arc::clone(&shared),
                },
                Self { shared },
            )
        }

        /// Closes the pipe: pending and future reads return EOF once
        /// the queue drains.
        fn close(&self) {
            self.shared.2.store(true, Ordering::Release);
            self.shared.1.notify_all();
        }

        /// Appends bytes through a shared reference (the test-double
        /// write path; the `ByteTransport` face stays `&mut` for the
        /// host pumps).
        fn push_bytes(&self, bytes: &[u8]) {
            {
                let mut queue = self
                    .shared
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                queue.extend(bytes.iter().copied());
            }
            self.shared.1.notify_all();
        }

        /// Reads exactly `count` bytes, blocking as needed.
        fn read_full(&self, count: usize) -> Vec<u8> {
            let mut out = Vec::with_capacity(count);
            while out.len() < count {
                let mut queue = self
                    .shared
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                while queue.is_empty() {
                    if self.shared.2.load(Ordering::Acquire) {
                        return out;
                    }
                    queue = self
                        .shared
                        .1
                        .wait(queue)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
                let take = (count - out.len()).min(queue.len());
                out.extend(queue.drain(..take));
                if out.len() == count {
                    drop(queue);
                    return out;
                }
            }
            out
        }
    }

    impl ByteTransport for PipeEnd {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            // The EOF probe runs before the guard's live range; the
            // locked re-check orders the close flag against queued
            // bytes.
            if self.shared.2.load(Ordering::Acquire) {
                let mut queue = self
                    .shared
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if queue.is_empty() {
                    return Ok(0);
                }
                let take = buf.len().min(queue.len());
                for (slot, byte) in buf.iter_mut().zip(queue.drain(..take)) {
                    *slot = byte;
                }
                drop(queue);
                return Ok(take);
            }
            let mut queue = self
                .shared
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            while queue.is_empty() {
                queue = self
                    .shared
                    .1
                    .wait(queue)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if self.shared.2.load(Ordering::Acquire) && queue.is_empty() {
                    return Ok(0);
                }
            }
            let take = buf.len().min(queue.len());
            for (slot, byte) in buf.iter_mut().zip(queue.drain(..take)) {
                *slot = byte;
            }
            drop(queue);
            Ok(take)
        }

        fn write_all(&mut self, buf: &[u8]) -> std::io::Result<()> {
            {
                let mut queue = self
                    .shared
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                queue.extend(buf.iter().copied());
            }
            self.shared.1.notify_all();
            Ok(())
        }
    }

    /// A scripted stdout/stderr stream: queued read results plus an
    /// optional hold-until-terminated latch (the OS EOF the production
    /// pipes deliver after the kill).
    #[derive(Debug)]
    struct ScriptedReader {
        chunks: VecDeque<std::io::Result<Vec<u8>>>,
        hold: bool,
        terminated: BoolLatch,
    }

    impl ScriptedReader {
        /// A stream that EOFs immediately.
        fn eof() -> Self {
            Self {
                chunks: VecDeque::new(),
                hold: false,
                terminated: Arc::new((Mutex::new(false), Condvar::new())),
            }
        }

        /// A stream that yields one transport error immediately.
        fn failing(message: &str) -> Self {
            let mut chunks = VecDeque::new();
            chunks.push_back(Err(std::io::Error::other(message)));
            Self {
                chunks,
                ..Self::eof()
            }
        }

        /// A stream that blocks until termination, then EOFs cleanly.
        fn held() -> Self {
            Self {
                hold: true,
                ..Self::eof()
            }
        }

        /// A stream that blocks until termination, then fails (the
        /// cleanup-failure arm).
        fn failing_after_terminate(message: &str) -> Self {
            Self {
                hold: true,
                chunks: {
                    let mut chunks = VecDeque::new();
                    chunks.push_back(Err(std::io::Error::other(message)));
                    chunks
                },
                ..Self::eof()
            }
        }
    }

    impl Read for ScriptedReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.hold {
                // A held stream blocks until the child's termination
                // wakes it, then delivers its queued result (a clean
                // EOF or the scripted cleanup failure).
                let (lock, condvar) = &*self.terminated;
                let mut terminated = lock
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                while !*terminated {
                    terminated = condvar
                        .wait(terminated)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
                drop(terminated);
            }
            if let Some(next) = self.chunks.pop_front() {
                let chunk = next?;
                let take = buf.len().min(chunk.len());
                buf[..take].copy_from_slice(&chunk[..take]);
                if take < chunk.len() {
                    let rest = chunk[take..].to_vec();
                    self.chunks.push_front(Ok(rest));
                }
                return Ok(take);
            }
            Ok(0)
        }
    }

    /// The shared exit state of a scripted child.
    #[derive(Debug)]
    struct ScriptedExit {
        outcome: ExitOutcome,
        state: BoolLatch,
        wake: Mutex<Vec<BoolLatch>>,
    }

    impl ScriptedExit {
        /// Exits the moment it is observed.
        fn immediate(code: Option<i32>) -> Arc<Self> {
            Arc::new(Self {
                outcome: ExitOutcome { code },
                state: Arc::new((Mutex::new(true), Condvar::new())),
                wake: Mutex::new(Vec::new()),
            })
        }

        /// Exits once terminated.
        fn on_terminate(code: Option<i32>) -> Arc<Self> {
            Arc::new(Self {
                outcome: ExitOutcome { code },
                state: Arc::new((Mutex::new(false), Condvar::new())),
                wake: Mutex::new(Vec::new()),
            })
        }

        /// Registers held-stream latches to wake at termination (the
        /// OS EOF the production pipes deliver after the kill).
        fn register_wake(&self, latches: Vec<Arc<(Mutex<bool>, Condvar)>>) {
            if let Ok(mut wake) = self.wake.lock() {
                wake.extend(latches);
            }
        }

        fn observe_terminated(&self) {
            {
                let (lock, condvar) = &*self.state;
                let mut terminated = lock
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                *terminated = true;
                drop(terminated);
                condvar.notify_all();
            }
            if let Ok(wake) = self.wake.lock() {
                for latch in wake.iter() {
                    let (lock, condvar) = &**latch;
                    let mut terminated = lock
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    *terminated = true;
                    drop(terminated);
                    condvar.notify_all();
                }
            }
        }

        fn wait_terminated(&self) {
            let (lock, condvar) = &*self.state;
            let mut terminated = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            while !*terminated {
                terminated = condvar
                    .wait(terminated)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
            drop(terminated);
        }
    }

    impl Terminator for ScriptedExit {
        fn terminate(&self) {
            self.observe_terminated();
        }
    }

    /// The moved reap face handed to the exit-waiter thread.
    struct ExitHandle(Arc<ScriptedExit>);

    impl ExitWaiter for ExitHandle {
        fn wait(&mut self) -> ExitOutcome {
            self.0.wait_terminated();
            self.0.outcome
        }
    }

    /// The host-side halves of one scripted child.
    #[derive(Debug)]
    struct HostHalves {
        control_read: PipeEnd,
        control_write: PipeEnd,
        stdout: ScriptedReader,
        stderr: ScriptedReader,
        exit: Arc<ScriptedExit>,
        held_terminated: Vec<Arc<(Mutex<bool>, Condvar)>>,
    }

    /// The test-side double: writes child frames, reads host frames,
    /// and scripts the output streams and the exit.
    #[derive(Debug)]
    struct ChildDouble {
        to_host: PipeEnd,
        from_host: PipeEnd,
    }

    impl ChildDouble {
        /// One connected child with the given stream and exit scripts.
        fn new(
            stdout: ScriptedReader,
            stderr: ScriptedReader,
            exit: Arc<ScriptedExit>,
        ) -> (Self, HostHalves) {
            let (to_host, control_read) = PipeEnd::pair();
            let (control_write, from_host) = PipeEnd::pair();
            let held: Vec<BoolLatch> = [
                stdout.hold.then(|| Arc::clone(&stdout.terminated)),
                stderr.hold.then(|| Arc::clone(&stderr.terminated)),
            ]
            .into_iter()
            .flatten()
            .collect();
            (
                Self { to_host, from_host },
                HostHalves {
                    control_read,
                    control_write,
                    stdout,
                    stderr,
                    exit,
                    held_terminated: held,
                },
            )
        }

        /// Closes both pipes so the host pumps observe EOF and wind
        /// down.
        fn close(&self) {
            self.to_host.close();
            self.from_host.close();
        }

        /// Queues one control frame the host parses.
        fn send(&self, value: &Value) {
            let frame = crate::channel::encode_frame(value);
            self.to_host.push_bytes(&frame);
        }

        /// Reads one host frame (the boot handshake or a binding
        /// reply).
        fn recv(&self) -> Value {
            let header = self.from_host.read_full(4);
            assert_eq!(header.len(), 4, "host wrote a frame header");
            let length = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
            let body = self.from_host.read_full(length);
            assert_eq!(body.len(), length, "host wrote a complete frame");
            serde_json::from_slice(&body).expect("host frame is JSON")
        }
    }

    impl Drop for ChildDouble {
        fn drop(&mut self) {
            self.close();
        }
    }

    /// The scripted execution seams: fixed resolutions plus request
    /// recordings.
    #[derive(Debug, Default)]
    struct ScriptedSeams {
        node: Option<Result<PathBuf, ResolveNodeError>>,
        confined: Option<Result<ConfinedArgv, ConfineError>>,
        spawn_error: Option<std::io::Error>,
        spawn_failure: bool,
        classify: Option<String>,
        halves: Mutex<Option<HostHalves>>,
        confine_calls: Mutex<Vec<(Vec<String>, PolicyRequest)>>,
        spawn_calls: Mutex<Vec<SpawnRequest>>,
    }

    impl ScriptedSeams {
        /// The default happy-path seams holding the given child.
        fn with_child(halves: HostHalves) -> Arc<Self> {
            Arc::new(Self {
                node: Some(Ok(PathBuf::from("/usr/bin/node"))),
                confined: Some(Ok(ConfinedArgv {
                    argv: Vec::new(),
                    enforcement: None,
                    runner_failure_rules: Vec::new(),
                    denial_signatures: Vec::new(),
                })),
                halves: Mutex::new(Some(halves)),
                ..Self::default()
            })
        }

        fn confine_calls(&self) -> Vec<(Vec<String>, PolicyRequest)> {
            self.confine_calls
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        }

        fn spawn_calls(&self) -> Vec<SpawnRequest> {
            self.spawn_calls
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        }
    }

    impl ExecSeams for ScriptedSeams {
        fn resolve_node(&self) -> Result<PathBuf, ResolveNodeError> {
            self.node.clone().expect("scripted node resolution")
        }

        fn spawn(&self, request: &SpawnRequest) -> Result<SpawnedChild, std::io::Error> {
            self.spawn_calls
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(request.clone());
            if let Some(error) = &self.spawn_error {
                return Err(std::io::Error::new(error.kind(), error.to_string()));
            }
            let mut halves = self
                .halves
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
                .expect("one scripted child per run");
            halves
                .exit
                .register_wake(std::mem::take(&mut halves.held_terminated));
            let terminator = Arc::clone(&halves.exit);
            Ok(SpawnedChild {
                control_read: Box::new(halves.control_read),
                control_write: Box::new(halves.control_write),
                stdout: Box::new(halves.stdout),
                stderr: Box::new(halves.stderr),
                terminator,
                exit_waiter: Box::new(ExitHandle(halves.exit)),
            })
        }

        fn confine(
            &self,
            argv: Vec<String>,
            policy: &PolicyRequest,
        ) -> Result<ConfinedArgv, ConfineError> {
            self.confine_calls
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((argv.clone(), policy.clone()));
            let confined = self
                .confined
                .clone()
                .expect("scripted confine")
                .map_err(|error| match error {
                    ConfineError::Unavailable(message) => ConfineError::Unavailable(message),
                    ConfineError::Other(message) => ConfineError::Other(message),
                })?;
            Ok(ConfinedArgv { argv, ..confined })
        }

        fn classify_runner_failure(
            &self,
            _exit_code: Option<i32>,
            _stderr_tail: &str,
            _rules: &[RunnerFailureRule],
        ) -> Option<String> {
            self.classify.clone()
        }

        fn is_spawn_failure(
            &self,
            _error: &std::io::Error,
            _runner: Option<&str>,
            _workdir: &Path,
        ) -> bool {
            self.spawn_failure
        }
    }

    /// One probe binding echoing its argument back.
    fn echo_binding() -> BindingNamespace {
        BindingNamespace {
            decl: NamespaceDecl {
                global: "tools".to_owned(),
                names: vec!["probe".to_owned()],
                error_class: None,
            },
            functions: BTreeMap::from([(
                "probe".to_owned(),
                Arc::new(|_id, args| Ok::<Value, String>(args)) as BindingFn,
            )]),
        }
    }

    /// A run spec over the workspace root with the given deadline.
    fn spec(bindings: Vec<BindingNamespace>, timeout_ms: Option<f64>) -> RunSpec {
        RunSpec {
            program: "return 1".to_owned(),
            bindings,
            cwd: PathBuf::from("/ws"),
            timeout_ms,
            policy: PolicyRequest {
                mode: "workspace-write".to_owned(),
                workspace_root: "/ws".to_owned(),
                session_id: Some("s1".to_owned()),
            },
            cancel: Cancellation::new(),
        }
    }

    #[test]
    fn deadline_expires_as_timeout() {
        let config = PtcConfig {
            timeout_ms: 50.0,
            grace_ms: 200.0,
            ..PtcConfig::default()
        };
        let (child, halves) = ChildDouble::new(
            ScriptedReader::held(),
            ScriptedReader::eof(),
            ScriptedExit::on_terminate(Some(0)),
        );
        let seams = ScriptedSeams::with_child(halves);
        let outcome = execute(&spec(vec![], Some(50.0)), &config, seams.as_ref());
        let error = outcome.error.expect("timeout outcome");
        assert_eq!(error.kind, LedgerFailureKind::Timeout);
        assert_eq!(error.message, "execution deadline reached (50ms)");
        let _ = child;
    }

    #[test]
    fn premature_exit_is_worker_exit() {
        // Arm one: the child exits before any frame, exit code 1.
        let config = PtcConfig::default();
        let (_child, halves) = ChildDouble::new(
            ScriptedReader::eof(),
            ScriptedReader::eof(),
            ScriptedExit::immediate(Some(1)),
        );
        let seams = ScriptedSeams::with_child(halves);
        let outcome = execute(&spec(vec![], None), &config, seams.as_ref());
        let error = outcome.error.expect("worker-exit outcome");
        assert_eq!(error.kind, LedgerFailureKind::WorkerExit);
        assert_eq!(error.message, "Node process exited before completing (1)");

        // Arm two: the stdout transport fails mid-run.
        let (_child, halves) = ChildDouble::new(
            ScriptedReader::failing("stdout boom"),
            ScriptedReader::eof(),
            ScriptedExit::on_terminate(Some(0)),
        );
        let seams = ScriptedSeams::with_child(halves);
        let outcome = execute(&spec(vec![], None), &config, seams.as_ref());
        let error = outcome.error.expect("worker-exit outcome");
        assert_eq!(error.kind, LedgerFailureKind::WorkerExit);
        assert_eq!(error.message, "stdout boom");

        // Arm three: cleanup fails to drain the held stream.
        let (child, halves) = ChildDouble::new(
            ScriptedReader::failing_after_terminate("cleanup failed"),
            ScriptedReader::eof(),
            ScriptedExit::on_terminate(Some(0)),
        );
        child.send(&json!({ "type": "ready" }));
        child.send(&json!({ "type": "done" }));
        let seams = ScriptedSeams::with_child(halves);
        let outcome = execute(&spec(vec![], None), &config, seams.as_ref());
        let error = outcome.error.expect("cleanup outcome");
        assert_eq!(error.kind, LedgerFailureKind::WorkerExit);
        assert_eq!(error.message, "Node process output did not close cleanly");
    }

    #[test]
    fn program_throw_is_exception() {
        let config = PtcConfig::default();
        let (child, halves) = ChildDouble::new(
            ScriptedReader::eof(),
            ScriptedReader::eof(),
            ScriptedExit::on_terminate(Some(0)),
        );
        child.send(&json!({ "type": "ready" }));
        child.send(&json!({ "type": "log", "text": "line1" }));
        child.send(&json!({ "type": "done", "error": { "kind": "exception", "message": "boom" } }));
        let seams = ScriptedSeams::with_child(halves);
        let run = spec(vec![echo_binding()], None);
        let outcome = execute(&run, &config, seams.as_ref());
        assert_eq!(outcome.logs, vec!["line1".to_owned()]);
        let error = outcome.error.expect("exception outcome");
        assert_eq!(error.kind, LedgerFailureKind::Exception);
        assert_eq!(error.message, "boom");
        assert_eq!(outcome.value, None);
        assert_eq!(outcome.sandbox.mode, "workspace-write");
        assert!(!outcome.sandbox.denied);
        // The boot frame carries the raw TypeScript program (D1).
        let boot = child.recv();
        assert_eq!(boot["type"], "boot");
        assert_eq!(boot["data"]["code"], "return 1");
    }

    #[test]
    fn output_limit_frame_is_output_limit() {
        // The program-side capture overflow arrives as its own frame;
        // the host flips the shared overflow flag and settles through
        // the ledger's fixed diagnostic (dsh index.ts line 289).
        let config = PtcConfig::default();
        let (child, halves) = ChildDouble::new(
            ScriptedReader::eof(),
            ScriptedReader::eof(),
            ScriptedExit::on_terminate(Some(0)),
        );
        child.send(&json!({ "type": "ready" }));
        child.send(&json!({ "type": "log", "text": "prefix" }));
        child.send(&json!({ "type": "output-limit" }));
        let seams = ScriptedSeams::with_child(halves);
        let outcome = execute(&spec(vec![], None), &config, seams.as_ref());
        let error = outcome.error.expect("output-limit outcome");
        assert_eq!(error.kind, LedgerFailureKind::OutputLimit);
        assert_eq!(
            error.message,
            format!("outer output exceeded {} bytes", config.max_output_bytes)
        );
        assert_eq!(outcome.logs, vec!["prefix".to_owned()]);
    }

    #[test]
    fn cancel_is_abort() {
        let config = PtcConfig::default();
        let (_child, halves) = ChildDouble::new(
            ScriptedReader::held(),
            ScriptedReader::eof(),
            ScriptedExit::on_terminate(Some(0)),
        );
        let seams = ScriptedSeams::with_child(halves);
        let run = spec(vec![], None);
        let cancel = run.cancel.clone();
        let worker = std::thread::Builder::new()
            .name("fr-ptc-cancel-test".to_owned())
            .spawn(move || execute(&run, &config, seams.as_ref()))
            .expect("execute worker spawns");
        cancel.cancel("user stopped");
        let outcome = worker.join().expect("execute worker joins");
        let error = outcome.error.expect("abort outcome");
        assert_eq!(error.kind, LedgerFailureKind::Abort);
        assert_eq!(error.message, "user stopped");
    }

    #[test]
    fn lossy_completion_is_invalid_output() {
        let config = PtcConfig::default();
        let done_value: Value = serde_json::from_str("[1,-0]").expect("lossy wire value");
        let (child, halves) = ChildDouble::new(
            ScriptedReader::eof(),
            ScriptedReader::eof(),
            ScriptedExit::on_terminate(Some(0)),
        );
        child.send(&json!({ "type": "ready" }));
        child.send(&json!({ "type": "done", "value": done_value }));
        let seams = ScriptedSeams::with_child(halves);
        let outcome = execute(&spec(vec![], None), &config, seams.as_ref());
        let error = outcome.error.expect("invalid-output outcome");
        assert_eq!(error.kind, LedgerFailureKind::InvalidOutput);
        assert_eq!(error.message, "program completion must be lossless JSON");
    }

    #[test]
    fn bad_control_traffic_is_protocol() {
        let config = PtcConfig::default();
        let cases: Vec<(Vec<Value>, &str)> = vec![
            (
                vec![json!({ "type": "mystery" })],
                "program frame arrived before bootstrap readiness",
            ),
            (
                vec![json!({ "type": "ready" }), json!({ "type": "mystery" })],
                "unknown control message",
            ),
            (
                vec![
                    json!({ "type": "ready" }),
                    json!({ "type": "log", "text": 7 }),
                ],
                "invalid log frame",
            ),
            (
                vec![
                    json!({ "type": "ready" }),
                    json!({ "type": "done", "error": { "kind": "weird", "message": "x" } }),
                ],
                "invalid terminal error",
            ),
            (
                vec![
                    json!({ "type": "ready" }),
                    json!({ "type": "call", "id": 2, "global": "tools", "name": "probe", "args": [1] }),
                ],
                "invalid binding call identity",
            ),
            (
                vec![
                    json!({ "type": "ready" }),
                    json!({ "type": "call", "id": 1, "global": "ghost", "name": "probe", "args": [1] }),
                ],
                "program requested an undeclared binding",
            ),
            (
                vec![
                    json!({ "type": "ready" }),
                    json!({ "type": "call", "id": 1, "global": "tools", "name": "probe", "args": "not-wire" }),
                ],
                "binding arguments must be lossless JSON",
            ),
        ];
        for (frames, message) in cases {
            let (child, halves) = ChildDouble::new(
                ScriptedReader::eof(),
                ScriptedReader::eof(),
                ScriptedExit::on_terminate(Some(0)),
            );
            for frame in &frames {
                child.send(frame);
            }
            let seams = ScriptedSeams::with_child(halves);
            let outcome = execute(&spec(vec![echo_binding()], None), &config, seams.as_ref());
            let error = outcome.error.expect("protocol outcome");
            assert_eq!(error.kind, LedgerFailureKind::Protocol, "{message}");
            assert_eq!(error.message, message, "{message}");
        }

        // The over-limit frame arm needs a small frame cap.
        let small = PtcConfig {
            max_message_bytes: 32.0,
            ..PtcConfig::default()
        };
        let (child, halves) = ChildDouble::new(
            ScriptedReader::eof(),
            ScriptedReader::eof(),
            ScriptedExit::on_terminate(Some(0)),
        );
        let mut frame = 33_u32.to_be_bytes().to_vec();
        frame.extend(std::iter::repeat_n(b'x', 33));
        child.to_host.push_bytes(&frame);
        let seams = ScriptedSeams::with_child(halves);
        let outcome = execute(&spec(vec![], None), &small, seams.as_ref());
        let error = outcome.error.expect("protocol outcome");
        assert_eq!(error.kind, LedgerFailureKind::Protocol);
        assert_eq!(error.message, "control frame exceeds 32 bytes or is empty");
    }

    /// One probe binding that records each invocation and blocks until
    /// the release latch flips — the deterministic pile-up behind the
    /// pending double cap.
    fn blocking_probe_binding(invoked: &CountLatch, release: &BoolLatch) -> BindingNamespace {
        let invoked_fn = Arc::clone(invoked);
        let release_fn = Arc::clone(release);
        BindingNamespace {
            decl: NamespaceDecl {
                global: "tools".to_owned(),
                names: vec!["probe".to_owned()],
                error_class: None,
            },
            functions: BTreeMap::from([(
                "probe".to_owned(),
                Arc::new(move |_id, args| {
                    {
                        let (lock, condvar) = &*invoked_fn;
                        let mut count = lock
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        *count += 1;
                        drop(count);
                        condvar.notify_all();
                    }
                    let (lock, condvar) = &*release_fn;
                    let mut released = lock
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    while !*released {
                        released = condvar
                            .wait(released)
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                    }
                    drop(released);
                    Ok(args)
                }) as BindingFn,
            )]),
        }
    }

    #[test]
    fn pending_caps_are_protocol() {
        // The count arm: two calls hold their helper threads, the
        // third crosses the cap.
        let config = PtcConfig {
            max_pending_calls: 2.0,
            ..PtcConfig::default()
        };
        let invoked: CountLatch = Arc::new((Mutex::new(0_u32), Condvar::new()));
        let release: BoolLatch = Arc::new((Mutex::new(false), Condvar::new()));
        let binding = blocking_probe_binding(&invoked, &release);
        let (child, halves) = ChildDouble::new(
            ScriptedReader::eof(),
            ScriptedReader::eof(),
            ScriptedExit::on_terminate(Some(0)),
        );
        child.send(&json!({ "type": "ready" }));
        child.send(
            &json!({ "type": "call", "id": 1, "global": "tools", "name": "probe", "args": [1] }),
        );
        child.send(
            &json!({ "type": "call", "id": 2, "global": "tools", "name": "probe", "args": [2] }),
        );
        let seams = ScriptedSeams::with_child(halves);
        let run = spec(vec![binding], None);
        let worker = std::thread::Builder::new()
            .name("fr-ptc-pending-test".to_owned())
            .spawn(move || execute(&run, &config, seams.as_ref()))
            .expect("execute worker spawns");
        {
            let (lock, condvar) = &*invoked;
            let mut count = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            while *count < 2 {
                count = condvar
                    .wait(count)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
            drop(count);
        }
        child.send(
            &json!({ "type": "call", "id": 3, "global": "tools", "name": "probe", "args": [3] }),
        );
        let outcome = worker.join().expect("execute worker joins");
        {
            let (lock, condvar) = &*release;
            let mut released = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *released = true;
            drop(released);
            condvar.notify_all();
        }
        let error = outcome.error.expect("protocol outcome");
        assert_eq!(error.kind, LedgerFailureKind::Protocol);
        assert_eq!(
            error.message,
            "pending binding calls exceed configured limits"
        );

        // The identity arm: a non-consecutive id refuses before any
        // dispatch.
        let config = PtcConfig::default();
        let (child, halves) = ChildDouble::new(
            ScriptedReader::eof(),
            ScriptedReader::eof(),
            ScriptedExit::on_terminate(Some(0)),
        );
        child.send(&json!({ "type": "ready" }));
        child.send(
            &json!({ "type": "call", "id": 1, "global": "tools", "name": "probe", "args": [1] }),
        );
        child.send(
            &json!({ "type": "call", "id": 3, "global": "tools", "name": "probe", "args": [3] }),
        );
        let seams = ScriptedSeams::with_child(halves);
        let outcome = execute(&spec(vec![echo_binding()], None), &config, seams.as_ref());
        let error = outcome.error.expect("protocol outcome");
        assert_eq!(error.kind, LedgerFailureKind::Protocol);
        assert_eq!(error.message, "invalid binding call identity");
    }

    #[test]
    fn confine_failure_is_sandbox_unavailable() {
        let config = PtcConfig::default();
        let (_child, halves) = ChildDouble::new(
            ScriptedReader::eof(),
            ScriptedReader::eof(),
            ScriptedExit::immediate(Some(0)),
        );
        let seams = Arc::new(ScriptedSeams {
            node: Some(Ok(PathBuf::from("/usr/bin/node"))),
            confined: Some(Err(ConfineError::Unavailable("backend gone".to_owned()))),
            halves: Mutex::new(Some(halves)),
            ..ScriptedSeams::default()
        });
        let outcome = execute(&spec(vec![], None), &config, seams.as_ref());
        let error = outcome.error.expect("sandbox-unavailable outcome");
        assert_eq!(error.kind, LedgerFailureKind::SandboxUnavailable);
        assert_eq!(error.message, "backend gone");
        assert!(
            seams.spawn_calls().is_empty(),
            "no spawn after confine failure"
        );

        // The spawn ENOENT arm classifies through the runner rule.
        let (_child, halves) = ChildDouble::new(
            ScriptedReader::eof(),
            ScriptedReader::eof(),
            ScriptedExit::immediate(Some(0)),
        );
        let seams = Arc::new(ScriptedSeams {
            node: Some(Ok(PathBuf::from("/usr/bin/node"))),
            confined: Some(Ok(ConfinedArgv {
                argv: Vec::new(),
                enforcement: None,
                runner_failure_rules: Vec::new(),
                denial_signatures: Vec::new(),
            })),
            spawn_error: Some(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "spawn node ENOENT",
            )),
            spawn_failure: true,
            halves: Mutex::new(Some(halves)),
            ..ScriptedSeams::default()
        });
        let outcome = execute(&spec(vec![], None), &config, seams.as_ref());
        let error = outcome.error.expect("sandbox-unavailable outcome");
        assert_eq!(error.kind, LedgerFailureKind::SandboxUnavailable);
        assert_eq!(error.message, "spawn node ENOENT");
    }

    #[test]
    fn policy_reaches_confinement() {
        let config = PtcConfig::default();
        let (child, halves) = ChildDouble::new(
            ScriptedReader::eof(),
            ScriptedReader::eof(),
            ScriptedExit::on_terminate(Some(0)),
        );
        child.send(&json!({ "type": "ready" }));
        child.send(&json!({ "type": "done" }));
        let seams = ScriptedSeams::with_child(halves);
        let run = spec(vec![], None);
        let policy = run.policy.clone();
        let outcome = execute(&run, &config, seams.as_ref());
        assert!(outcome.error.is_none(), "clean run: {outcome:?}");
        let calls = seams.confine_calls();
        assert_eq!(calls.len(), 1);
        let (argv, seen_policy) = &calls[0];
        assert_eq!(
            seen_policy, &policy,
            "the resolved policy reaches confine verbatim"
        );
        assert_eq!(argv[0], "/usr/bin/node");
        assert_eq!(argv[1], "--max-old-space-size=512");
        assert_eq!(argv[2], "--input-type=module");
        assert_eq!(argv[3], "--eval");
        assert!(argv[4].contains("Ptc.runNodeMain"));
        let spawn_calls = seams.spawn_calls();
        assert_eq!(spawn_calls.len(), 1);
        assert_eq!(
            spawn_calls[0].argv, *argv,
            "confined argv is the launch argv"
        );
        assert_eq!(spawn_calls[0].cwd, PathBuf::from("/ws"));

        // danger-full-access skips confinement and launches the raw argv.
        let (child, halves) = ChildDouble::new(
            ScriptedReader::eof(),
            ScriptedReader::eof(),
            ScriptedExit::on_terminate(Some(0)),
        );
        child.send(&json!({ "type": "ready" }));
        child.send(&json!({ "type": "done" }));
        let seams = ScriptedSeams::with_child(halves);
        let mut run = spec(vec![], None);
        run.policy.mode = "danger-full-access".to_owned();
        let outcome = execute(&run, &config, seams.as_ref());
        assert!(outcome.error.is_none(), "clean run: {outcome:?}");
        assert!(
            seams.confine_calls().is_empty(),
            "danger-full-access is not confined"
        );
        let spawn_calls = seams.spawn_calls();
        assert_eq!(spawn_calls[0].argv[0], "/usr/bin/node");
        assert!(spawn_calls[0].argv[4].contains("Ptc.runNodeMain"));
    }

    #[test]
    fn missing_node_fails_call() {
        let config = PtcConfig::default();
        let (_child, halves) = ChildDouble::new(
            ScriptedReader::eof(),
            ScriptedReader::eof(),
            ScriptedExit::immediate(Some(0)),
        );
        let seams = Arc::new(ScriptedSeams {
            node: Some(Err(ResolveNodeError::NotFound("node".to_owned()))),
            halves: Mutex::new(Some(halves)),
            ..ScriptedSeams::default()
        });
        let outcome = execute(&spec(vec![], None), &config, seams.as_ref());
        let error = outcome.error.expect("missing-node outcome");
        assert_eq!(error.kind, LedgerFailureKind::SandboxUnavailable);
        assert_eq!(error.message, "node executable \"node\" not found on PATH");
        assert!(seams.spawn_calls().is_empty(), "fail-closed before spawn");
    }

    #[test]
    fn proto_member_is_own_key() {
        let decl = NamespaceDecl {
            global: "tools".to_owned(),
            names: vec!["__proto__".to_owned(), "constructor".to_owned()],
            error_class: Some(ErrorClassDecl {
                name: "ToolCallError".to_owned(),
                member_name_property: "toolName".to_owned(),
            }),
        };
        let payload = boot_payload("return 1", std::slice::from_ref(&decl), 67_108_864);
        assert_eq!(
            payload["namespaces"][0]["names"],
            json!(["__proto__", "constructor"]),
            "member names cross the boot payload verbatim"
        );
        assert_eq!(
            payload["namespaces"][0]["errorClass"],
            json!({ "name": "ToolCallError", "memberNameProperty": "toolName" })
        );

        // The live handshake carries the same payload shape; the done
        // value crosses as the flat wire token array (the child's
        // encodePtcJsonWire spelling).
        let config = PtcConfig::default();
        let binding = BindingNamespace {
            decl,
            functions: BTreeMap::new(),
        };
        let (child, halves) = ChildDouble::new(
            ScriptedReader::eof(),
            ScriptedReader::eof(),
            ScriptedExit::on_terminate(Some(0)),
        );
        child.send(&json!({ "type": "ready" }));
        child.send(&json!({ "type": "done", "value": ["ok"] }));
        let seams = ScriptedSeams::with_child(halves);
        let outcome = execute(&spec(vec![binding], None), &config, seams.as_ref());
        assert!(outcome.error.is_none(), "clean run: {outcome:?}");
        assert_eq!(outcome.value, Some(Value::String("ok".to_owned())));
        let boot = child.recv();
        assert_eq!(
            boot["data"]["namespaces"][0]["names"],
            json!(["__proto__", "constructor"])
        );
    }
}
