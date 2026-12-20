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

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use std::time::Instant;

use fr_sandbox::seam::SandboxMode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::executors::{
    self, LocalExecutor, PolicyResolve, ProcSlot, SandboxConfine, SandboxExecutor,
    ShellExecRequest, ShellExecSpec, ShellExecutorFace, ShellKind, ShellRunResult, process_sources,
};
use crate::jobs_local::{ControllerGuard, JobHooks, JobSpec, LocalJobRegistry};
use crate::jobs_types::{JobOutcome, JobSourceRead, JobToolCall};
use crate::recover;
use crate::remote::RemoteSubprocess;
use crate::shell_types::AbortSignal;
use crate::subprocess::{Outcome, SpawnSpec, StdinMode, Stdio, SubprocessHandle};
use crate::terminal_registry::{SpawnRequest, TerminalRegistry, TerminalSessionSnapshot};
use crate::terminal_session::{SendOperation, SendResult, SessionStatus, WaitReason};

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
        WireOutputMode::Plain(_) => crate::subprocess::OutputMode::Inherit,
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
    browser: crate::terminal_browser::BrowserTerminals,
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

impl ShellService {
    /// Assembles the service over the registry and the cross-plugin
    /// seams, mounting the sandbox executor variant for both kinds (the
    /// dsh bundle's standing mount; the local variants are the batch-2
    /// bundle-row override). The per-kind configurations ride the dsh
    /// bundle rows: bash carries `timeoutMs: 60000`, pwsh the package
    /// default. The PTY registry mounts with the caller's owner-liveness
    /// closure; the shell backend rides the row's `terminal-backend`
    /// flag.
    ///
    /// # Errors
    ///
    /// The default-mode read failure, or the backend configuration
    /// failure under the mounted opt-in.
    #[expect(
        clippy::too_many_arguments,
        reason = "the owning constructor carries the service's full seam roster (the existing pattern)"
    )]
    pub fn new(
        registry: Arc<LocalJobRegistry>,
        confine: Arc<dyn SandboxConfine>,
        policy: Arc<dyn PolicyResolve>,
        configs: executors::ExecutorConfigs,
        terminals: Arc<TerminalRegistry>,
        backend: &crate::terminal_bash::RawBackendConfig,
        mount_terminal: bool,
        link: Option<crate::plugin_shell::HostLink>,
    ) -> Result<Self, String> {
        Self::new_with_remote(
            registry,
            confine,
            policy,
            configs,
            terminals,
            backend,
            mount_terminal,
            link,
            None,
        )
    }

    /// Assembles the service with an optional remote subprocess provider
    /// bridge (`execution-backend: ssh`).
    ///
    /// # Errors
    ///
    /// Returns the default-mode read or backend configuration failures.
    #[expect(
        clippy::too_many_arguments,
        reason = "the owning constructor carries the service's full seam roster plus the remote bridge"
    )]
    pub fn new_with_remote(
        registry: Arc<LocalJobRegistry>,
        confine: Arc<dyn SandboxConfine>,
        policy: Arc<dyn PolicyResolve>,
        configs: executors::ExecutorConfigs,
        terminals: Arc<TerminalRegistry>,
        backend: &crate::terminal_bash::RawBackendConfig,
        mount_terminal: bool,
        link: Option<crate::plugin_shell::HostLink>,
        remote: Option<Arc<dyn RemoteSubprocess>>,
    ) -> Result<Self, String> {
        // The backend row reaches the resolver here; the row's
        // `terminal-backend` flag decides whether the terminal family
        // mounts at all (the dsh base bundle assembles no terminal rows;
        // the web bundle mounts the controller family).
        if mount_terminal {
            let resolved = crate::terminal_bash::resolve_config(backend)?;
            let backend: Arc<dyn crate::terminal_registry::TerminalBackend> =
                if let Some(remote) = &remote {
                    Arc::new(crate::remote::RemoteTerminalBackend::new(
                        resolved,
                        Arc::clone(&confine),
                        Arc::clone(&policy),
                        Arc::clone(&terminals),
                        Arc::clone(remote),
                    ))
                } else {
                    Arc::new(crate::terminal_bash::BashTerminalBackend::new(
                        resolved,
                        Arc::clone(&confine),
                        Arc::clone(&policy),
                        Arc::clone(&terminals),
                    ))
                };
            terminals
                .register_backend(backend)
                .map_err(|failure| failure.message)?;
        }
        let executor_remote = remote.clone();
        let executors = [ShellKind::Bash, ShellKind::Pwsh]
            .into_iter()
            .map(move |kind| {
                let config = if kind == ShellKind::Bash {
                    configs.bash.clone()
                } else {
                    configs.pwsh.clone()
                };
                let local = LocalExecutor::new(kind, config);
                let local = if let Some(remote) = &executor_remote {
                    local.with_remote(Arc::clone(remote))
                } else {
                    local
                };
                let sandbox =
                    SandboxExecutor::new(local, Arc::clone(&confine), Arc::clone(&policy))?;
                Ok::<_, String>((kind, Arc::new(sandbox) as Arc<dyn ShellExecutorFace>))
            })
            .collect::<Result<HashMap<_, _>, String>>()?;
        let controller = registry.attach_controller();
        Ok(Self {
            registry,
            _controller: controller,
            subprocesses: Mutex::new(HashMap::new()),
            executors,
            started: Mutex::new(HashMap::new()),
            run_threads: Arc::new(Mutex::new(Vec::new())),
            sends: Mutex::new(HashMap::new()),
            browser: crate::terminal_browser::BrowserTerminals::new(Arc::clone(&terminals)),
            terminals,
            link,
            remote,
            remote_subprocesses: Mutex::new(HashMap::new()),
        })
    }

    /// The hosted PTY registry (tests drive the terminals band
    /// directly).
    #[must_use]
    pub const fn terminals(&self) -> &Arc<TerminalRegistry> {
        &self.terminals
    }

    /// The hosted browser-terminal domain (tests drive the web band
    /// directly).
    #[must_use]
    pub const fn browser(&self) -> &crate::terminal_browser::BrowserTerminals {
        &self.browser
    }

    /// The hosted registry (tests drive the jobs face directly).
    #[must_use]
    pub const fn registry(&self) -> &Arc<LocalJobRegistry> {
        &self.registry
    }

    /// The registered executor for one kind.
    #[must_use]
    pub fn executor(&self, kind: ShellKind) -> Option<&Arc<dyn ShellExecutorFace>> {
        self.executors.get(&kind)
    }

    /// Registers the command as a job and spawns it (the absorbed
    /// `startJob`): the job's output sources bind the process's observed
    /// readers lazily, the run watcher spawns inside the starter and
    /// settles the job with the process outcome, and the cancel leg
    /// aborts the controller and terminates the range.
    ///
    /// # Errors
    ///
    /// The registry's refusal family (admission, validation), an
    /// unmounted kind, or a failing run-thread spawn.
    pub fn start(
        &self,
        kind: ShellKind,
        spec: ShellExecSpec,
        command: String,
        owner: Option<String>,
        tool_call: Option<JobToolCall>,
        escalation_modes: Vec<SandboxMode>,
    ) -> Result<String, String> {
        let executor = Arc::clone(
            self.executors
                .get(&kind)
                .ok_or_else(|| format!("shell kind {} is not mounted", kind.as_str()))?,
        );
        let slot: ProcSlot = Arc::new(Mutex::new(None));
        let table_slot = Arc::clone(&slot);
        let controller = AbortSignal::new();
        let registry = Arc::clone(&self.registry);
        let run_threads = Arc::clone(&self.run_threads);
        let cwd = spec.workdir.clone();
        let job_spec = JobSpec {
            kind: kind.job_kind().to_owned(),
            label: command,
            owner,
            tool_call,
            output_limit_bytes: None,
            output: process_sources(&slot),
            run: Box::new(move |handle| {
                let job_id = handle.id().to_owned();
                let outcome_slot = Arc::new(JobOutcomeSlot::default());
                let run_registry = Arc::clone(&registry);
                let run_executor = Arc::clone(&executor);
                let run_slot = Arc::clone(&slot);
                let run_controller = Arc::clone(&controller);
                let run_outcome = Arc::clone(&outcome_slot);
                let run_threads = Arc::clone(&run_threads);
                let mut run_spec = spec;
                run_spec.signal = Some(Arc::clone(&run_controller));
                let join = std::thread::Builder::new()
                    .name("fr-shell-job-run".to_owned())
                    .spawn(move || {
                        let outcome = match run_executor.execute(&run_spec) {
                            Ok(process) => {
                                *recover(&run_slot) = Some(Arc::clone(&process));
                                if run_controller.is_aborted() {
                                    process.kill();
                                }
                                process.done();
                                process.process_outcome(&escalation_modes)
                            }
                            Err(error) => {
                                let orphaned =
                                    run_controller.is_aborted() && recover(&run_slot).is_none();
                                crate::jobs_types::JobOutcome {
                                    status: if orphaned {
                                        crate::jobs_types::JobStatus::Killed
                                    } else {
                                        crate::jobs_types::JobStatus::Failed
                                    },
                                    detail: Some(error),
                                    result: None,
                                }
                            }
                        };
                        run_outcome.store(outcome.clone());
                        run_registry.producer_settled(&job_id, outcome, true);
                    })
                    .map_err(|error| format!("job run thread spawn failed: {error}"))?;
                {
                    let mut threads = recover(&run_threads);
                    threads.retain(|thread| !thread.is_finished());
                    threads.push(join);
                }
                Ok(JobHooks {
                    cancel: Box::new(move |reason: Option<&str>| {
                        if !controller.is_aborted() {
                            match reason {
                                Some(reason) => controller.abort(reason),
                                None => controller.abort("aborted"),
                            }
                        }
                        if let Some(process) = recover(&slot).as_ref() {
                            process.kill();
                        }
                        Ok(())
                    }),
                    done: Box::new(move || outcome_slot.load()),
                })
            }),
        };
        let job_id = self.registry.start(job_spec)?;
        self.sweep_started();
        self.started
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                job_id.clone(),
                StartedJob {
                    slot: table_slot,
                    cwd,
                },
            );
        Ok(job_id)
    }

    /// Drops the absorbed-process entries whose job records left the
    /// registry (the dsh tool-closure lifetime; the table never
    /// outlives its job).
    fn sweep_started(&self) {
        let mut started = recover(&self.started);
        started.retain(|id, _| self.registry.contains(id));
    }

    /// The foreground projection of one absorbed job's process (the dsh
    /// `process.result()`; the caller invokes it after the job settled,
    /// so the read is fail-fast rather than blocking).
    ///
    /// # Errors
    ///
    /// An unknown job, an unsettled process, or the projection's own
    /// failure (infrastructure or sandbox-unavailable).
    pub fn process_result(&self, job_id: &str) -> Result<Value, String> {
        self.sweep_started();
        let entry = {
            let started = recover(&self.started);
            started
                .get(job_id)
                .map(|entry| (Arc::clone(&entry.slot), entry.cwd.clone()))
        }
        .ok_or_else(|| format!("unknown job {job_id}"))?;
        let process = {
            let slot = recover(&entry.0);
            slot.as_ref().map(Arc::clone)
        }
        .ok_or_else(|| format!("job {job_id} process did not start"))?;
        if !process.is_done() {
            return Err(format!("job {job_id} has not settled"));
        }
        let result: ShellRunResult = process.result()?;
        serde_json::to_value(WireRunResult::from(result))
            .map_err(|error| format!("shell result reply encode failed: {error}"))
    }

    /// Tears the service down: kills live subprocess ranges, cancels and
    /// awaits every job, then joins the run threads (the dsh
    /// composition-teardown shape).
    pub fn dispose(&self) {
        let handles: Vec<Arc<SubprocessHandle>> = {
            let mut table = recover(&self.subprocesses);
            table.drain().map(|(_, entry)| entry.handle).collect()
        };
        for handle in handles {
            handle.terminate();
            let _ignored = handle.wait_for_exit(None);
        }
        if let Some(remote) = &self.remote {
            let remote_handles: Vec<String> = self
                .remote_subprocesses
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .drain()
                .map(|(handle, _)| handle)
                .collect();
            for handle in remote_handles {
                let _ignored = remote.call(
                    fr_wire::services::subprocess::METHOD_TERMINATE,
                    &json!({ "handle": handle }),
                );
                let _ignored = remote.call(
                    fr_wire::services::subprocess::METHOD_DISPOSE,
                    &json!({ "handle": handle }),
                );
            }
        }
        self.registry.dispose_all();
        let _ignored = self.terminals.dispose_all();
        let threads: Vec<std::thread::JoinHandle<()>> = {
            let mut run = recover(&self.run_threads);
            run.drain(..).collect()
        };
        for thread in threads {
            let _ = thread.join();
        }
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
}

impl ShellService {
    /// Serves one method against the three-band face: the low band
    /// routes to `'subprocess'`, the 1000+ band to `'jobs'`, and the
    /// 2000+ band to `'shell'` (one export table, the band judgment).
    ///
    /// # Errors
    ///
    /// The payload decode refusal, an unknown method, or the handler's
    /// own failure.
    pub fn serve(&self, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let request: Value = if payload.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(payload)
                .map_err(|error| format!("shell service payload must be JSON: {error}"))?
        };
        let reply = if method < fr_wire::services::jobs::METHOD_DESCRIBE {
            self.serve_subprocess(method, &request)?
        } else if method < fr_wire::services::shell::METHOD_DESCRIBE {
            self.serve_jobs(method, &request)?
        } else if method < fr_wire::services::terminals::METHOD_DESCRIBE {
            self.serve_shell(method, &request)?
        } else if method < fr_wire::services::terminals_browser::METHOD_ENVIRONMENT {
            self.serve_terminals(method, &request)?
        } else {
            self.serve_terminal_browser(method, &request)?
        };
        serde_json::to_vec(&reply)
            .map_err(|error| format!("shell service reply encode failed: {error}"))
    }

    /// Serves the `'subprocess'` low band.
    fn serve_subprocess(&self, method: u32, request: &Value) -> Result<Value, String> {
        if method != 0
            && let Some(remote) = &self.remote
        {
            return self.serve_remote_subprocess(remote, method, request);
        }
        match method {
            0 => Ok(json!({
                "plugin": crate::plugin_shell::PLUGIN_NAME,
                "service": "subprocess",
                "methods": ["describe", "spawn", "read", "wait", "terminate", "resolveExecutable", "write", "closeStdin", "waitOutput", "dispose"],
            })),
            1 => {
                let mut spec: WireSpawnSpec = serde_json::from_value(request.clone())
                    .map_err(|error| format!("subprocess spawn payload decode failed: {error}"))?;
                let tool_call = spec.tool_call.take();
                let handle = crate::subprocess::spawn(&spec.into_domain(), None)?;
                let id = uuid::Uuid::new_v4().simple().to_string();
                let entry = SubprocessEntry {
                    handle: Arc::new(handle),
                    tool_call,
                };
                self.subprocesses
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(id.clone(), entry);
                Ok(json!({ "handle": id }))
            }
            2 => {
                let (handle, stream, from) = stream_request(request)?;
                let entry = self.subprocess_handle(&handle)?;
                let read = match stream.as_str() {
                    "stdout" => entry
                        .stdout_collector()
                        .ok_or_else(|| format!("handle {handle} has no collected stdout stream"))?
                        .read_from(from),
                    "stderr" => entry
                        .stderr_collector()
                        .ok_or_else(|| format!("handle {handle} has no collected stderr stream"))?
                        .read_from(from),
                    other => return Err(format!("unknown subprocess stream {other}")),
                };
                serde_json::to_value(read)
                    .map_err(|error| format!("subprocess read reply encode failed: {error}"))
            }
            3 => {
                let handle = require_str(request, "handle", "subprocess wait")?;
                let timeout_ms = request
                    .get("timeout_ms")
                    .and_then(Value::as_f64)
                    .ok_or_else(|| "subprocess wait payload requires timeout_ms".to_owned())?;
                let timeout_ms = ms_checked(timeout_ms, "invalid wait timeout")?;
                let entry = self.subprocess_handle(&handle)?;
                let settled =
                    entry.wait_for_exit(Some(Instant::now() + Duration::from_millis(timeout_ms)));
                if !settled {
                    return Ok(json!({ "settled": false }));
                }
                Ok(outcome_message(
                    entry.settled_outcome(),
                    entry.kill_reason(),
                ))
            }
            4 => {
                let handle = require_str(request, "handle", "subprocess terminate")?;
                let entry = self.subprocess_handle(&handle)?;
                entry.terminate();
                Ok(json!({}))
            }
            5 => {
                let command = require_str(request, "command", "subprocess resolveExecutable")?;
                let path = crate::subprocess::resolve_executable(&command)?;
                Ok(json!({ "path": path }))
            }
            6 => {
                let handle = require_str(request, "handle", "subprocess write")?;
                let data = require_str(request, "data", "subprocess write")?;
                let entry = self.subprocess_handle(&handle)?;
                entry.write_stdin(data.as_bytes())?;
                Ok(json!({}))
            }
            7 => {
                let handle = require_str(request, "handle", "subprocess closeStdin")?;
                let entry = self.subprocess_handle(&handle)?;
                entry.close_stdin();
                Ok(json!({}))
            }
            8 => self.wait_output(request),
            9 => {
                let handle = require_str(request, "handle", "subprocess dispose")?;
                self.retire_subprocess(&handle);
                Ok(json!({}))
            }
            other => Err(format!("unknown subprocess method {other}")),
        }
    }

    /// Forwards one `'subprocess'` operation to the granted
    /// `'subprocess-ssh'` provider face (the fr structural carrier for dsh
    /// subprocess-ssh's remote ctx.subprocess).
    fn serve_remote_subprocess(
        &self,
        remote: &Arc<dyn RemoteSubprocess>,
        method: u32,
        request: &Value,
    ) -> Result<Value, String> {
        match method {
            1 => {
                let tool_call = match request.get("tool_call") {
                    None | Some(Value::Null) => None,
                    Some(value) => {
                        Some(serde_json::from_value(value.clone()).map_err(|error| {
                            format!("subprocess spawn tool_call decode: {error}")
                        })?)
                    }
                };
                let reply = remote.call(1, request)?;
                let handle = reply
                    .get("handle")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "subprocess-ssh spawn reply requires handle".to_owned())?
                    .to_owned();
                self.remote_subprocesses
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(handle, tool_call);
                Ok(reply)
            }
            2..=8 | 10 => remote.call(method, request),
            9 => {
                let handle = require_str(request, "handle", "subprocess dispose")?;
                self.remote_subprocesses
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(&handle);
                remote.call(method, request)
            }
            other => Err(format!("unknown subprocess method {other}")),
        }
    }

    /// One bounded slice wait over a collected stream (the M3 ACP
    /// client's line pump): parks until data arrives or the stream seals.
    fn wait_output(&self, request: &Value) -> Result<Value, String> {
        let handle = require_str(request, "handle", "subprocess waitOutput")?;
        let stream = require_str(request, "stream", "subprocess waitOutput")?;
        let from = request.get("from").and_then(Value::as_u64).unwrap_or(0);
        let timeout_ms = request
            .get("timeout_ms")
            .and_then(Value::as_f64)
            .ok_or_else(|| "subprocess waitOutput payload requires timeout_ms".to_owned())?;
        let timeout_ms = ms_checked(timeout_ms, "invalid waitOutput timeout")?;
        let entry = self.subprocess_handle(&handle)?;
        let collector = match stream.as_str() {
            "stdout" => entry.stdout_collector().cloned(),
            "stderr" => entry.stderr_collector().cloned(),
            other => return Err(format!("unknown subprocess stream {other}")),
        }
        .ok_or_else(|| format!("handle {handle} has no collected {stream} stream"))?;
        let _data = collector.wait_for_growth(from, Duration::from_millis(timeout_ms));
        let read = collector.read_from(from);
        Ok(json!({ "read": read, "sealed": collector.is_sealed() }))
    }

    /// Retires one subprocess row whose owner is done with it (the dsh
    /// `live.delete` after `waitForExit`): the collected streams stay
    /// readable until this call, because the consumer owns the handle
    /// for as long as it may still read them.
    fn retire_subprocess(&self, handle: &str) {
        self.subprocesses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(handle);
    }

    /// Looks up one live subprocess handle by id (the low-band arms'
    /// shared unknown-handle refusal).
    fn subprocess_handle(
        &self,
        handle: &str,
    ) -> Result<Arc<crate::subprocess::SubprocessHandle>, String> {
        let table = self
            .subprocesses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        table
            .get(handle)
            .map(|entry| Arc::clone(&entry.handle))
            .ok_or_else(|| format!("unknown subprocess handle {handle}"))
    }

    /// Registers an externally driven job (the fr carrier for the dsh
    /// `jobs.start` closure face). The producer lives in another plugin
    /// and drives append/progress/settle over the jobs wire; the job's
    /// cancel hook forwards to the endpoint the caller supplied.
    fn start_external_job(&self, request: &Value) -> Result<Value, String> {
        let kind = require_str(request, "kind", "jobs register")?;
        let label = require_str(request, "label", "jobs register")?;
        let owner = opt_str(request, "owner");
        let tool_call: Option<JobToolCall> = match request.get("toolCall") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                serde_json::from_value(value.clone())
                    .map_err(|error| format!("jobs register toolCall decode failed: {error}"))?,
            ),
        };
        let output_limit_bytes = match request.get("outputLimitBytes") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_f64()
                    .ok_or_else(|| "jobs register outputLimitBytes must be a number".to_owned())?,
            ),
        };
        let cancel = match request.get("cancel") {
            None | Some(Value::Null) => None,
            Some(value) => Some(parse_job_cancel(value)?),
        };
        let link = self.link;
        let job_spec = JobSpec {
            kind,
            label,
            owner,
            tool_call,
            output_limit_bytes,
            output: Vec::new(),
            run: Box::new(move |_handle| {
                let outcome_slot: Arc<Mutex<Option<JobOutcome>>> = Arc::new(Mutex::new(None));
                let cancel_link = link;
                let cancel_hook = Box::new(move |reason: Option<&str>| {
                    let Some(link) = cancel_link else {
                        return Ok(());
                    };
                    let Some(endpoint) = cancel.as_ref() else {
                        return Ok(());
                    };
                    let mut payload = endpoint.payload.clone();
                    if let Some(reason) = reason
                        && let Some(object) = payload.as_object_mut()
                    {
                        object.insert("reason".to_owned(), json!(reason));
                    }
                    let bytes = serde_json::to_vec(&payload)
                        .map_err(|error| format!("job cancel encode failed: {error}"))?;
                    link.require(&endpoint.service, endpoint.method, &bytes)
                        .map(|_| ())
                        .map_err(|error| format!("job cancel failed: {error}"))
                });
                let outcome_for_done = Arc::clone(&outcome_slot);
                Ok(JobHooks {
                    cancel: cancel_hook,
                    done: Box::new(move || {
                        outcome_for_done
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .take()
                            .unwrap_or_else(|| JobOutcome {
                                status: crate::jobs_types::JobStatus::Failed,
                                detail: Some("external job settled without an outcome".to_owned()),
                                result: None,
                            })
                    }),
                })
            }),
        };
        let job_id = self.registry.start(job_spec)?;
        Ok(json!({ "jobId": job_id }))
    }

    /// Serves the `'jobs'` 1000+ band (the registry's fence and
    /// validation texts ride through verbatim; the 1009-1013 web band
    /// projects the dsh job-controller faces).
    #[expect(
        clippy::too_many_lines,
        reason = "the band table mirrors the wire face one arm per method; splitting it would hide the correspondence"
    )]
    fn serve_jobs(&self, method: u32, request: &Value) -> Result<Value, String> {
        match method {
            1000 => Ok(json!({
                "plugin": crate::plugin_shell::PLUGIN_NAME,
                "service": "jobs",
                "methods": [
                    "describe", "list", "get", "read", "readAt", "kill", "wait", "remove",
                    "killByToolCall",
                ],
            })),
            1001 => {
                let caller = opt_str(request, "caller");
                let jobs = self.registry.list(caller.as_deref());
                serde_json::to_value(jobs)
                    .map(|jobs| json!({ "jobs": jobs }))
                    .map_err(|error| format!("jobs reply encode failed: {error}"))
            }
            1002 => {
                let (id, caller) = job_request(request)?;
                let view = self.registry.get(&id, caller.as_deref())?;
                serde_json::to_value(view)
                    .map_err(|error| format!("jobs reply encode failed: {error}"))
            }
            1003 => {
                let (id, caller) = job_request(request)?;
                let read = self.registry.read(&id, caller.as_deref())?;
                serde_json::to_value(read)
                    .map_err(|error| format!("jobs reply encode failed: {error}"))
            }
            1004 => {
                let id = require_str(request, "id", "jobs readAt")?;
                let caller = opt_str(request, "caller");
                let from = request
                    .get("from")
                    .and_then(Value::as_f64)
                    .ok_or_else(|| "jobs readAt payload requires from".to_owned())?;
                let read = self.registry.read_at(&id, from, caller.as_deref())?;
                serde_json::to_value(read)
                    .map_err(|error| format!("jobs reply encode failed: {error}"))
            }
            1005 => {
                let id = require_str(request, "id", "jobs kill")?;
                let caller = opt_str(request, "caller");
                let reason = opt_str(request, "reason");
                let result = self
                    .registry
                    .kill(&id, caller.as_deref(), reason.as_deref())?;
                Ok(json!({ "result": result }))
            }
            1006 => {
                let id = require_str(request, "id", "jobs wait")?;
                let caller = opt_str(request, "caller");
                let timeout_ms = request
                    .get("timeout_ms")
                    .and_then(Value::as_f64)
                    .ok_or_else(|| "jobs wait payload requires timeout_ms".to_owned())?;
                let view = self.registry.wait(&id, timeout_ms, caller.as_deref())?;
                serde_json::to_value(view)
                    .map_err(|error| format!("jobs reply encode failed: {error}"))
            }
            1007 => {
                let (id, caller) = job_request(request)?;
                self.registry.remove(&id, caller.as_deref())?;
                Ok(json!({}))
            }
            1008 => {
                let call_id = require_str(request, "call_id", "jobs killByToolCall")?;
                let reason = opt_str(request, "reason");
                let killed = self.registry.kill_by_tool_call(&call_id, reason.as_deref());
                // The Q16b-3A carrier leg: the same call id kills the
                // bound subprocess handles (the search tools' foreground
                // spawns); "requested" wins over the jobs word so one
                // live target reports the kill. The sweep runs even when
                // one job producer reports a cancel failure.
                let swept = self.sweep_subprocesses_by_tool_call(&call_id, reason.as_deref());
                let result = killed?;
                let word = if swept > 0 && result == "absent" {
                    "requested"
                } else {
                    result
                };
                Ok(json!({ "result": word }))
            }
            // ---- the W4-c web observation band (1010-1013; the dsh
            // job-controller faces; the lifecycle subscribe/open mints
            // their generations at 1009/1011) ----
            1009 => {
                let session = opt_str(request, "sessionId");
                let (token, cursor) = self.registry.lifecycle_subscribe(session.as_deref());
                Ok(json!({ "token": token, "cursor": cursor }))
            }
            1010 => {
                let token = request
                    .get("token")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| "jobs rows payload requires token".to_owned())?;
                self.registry.lifecycle_rows(token).ok_or_else(|| {
                    format!("jobs rows: feed {token} is not open")
                }).map(|(changed, cursor, rows)| {
                    json!({ "changed": changed, "cursor": cursor, "rows": rows.unwrap_or_default() })
                })
            }
            1011 => {
                let session = opt_str(request, "sessionId");
                let job_id = require_str(request, "jobId", "jobs follow")?;
                let from = request.get("from").and_then(Value::as_f64);
                let (token, opened, cursor) = self
                    .registry
                    .follow_open(session.as_deref(), &job_id, from)
                    .map_err(|error| {
                        json!({ "error": {
                            "code": "job/not-found",
                            "message": error,
                            "details": { "jobId": job_id },
                        }})
                    })
                    .map_err(|envelope| {
                        serde_json::to_string(&envelope)
                            .unwrap_or_else(|_| "jobs follow refused".to_owned())
                    })?;
                Ok(json!({ "token": token, "opened": opened, "cursor": cursor }))
            }
            1012 => {
                let token = request
                    .get("token")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| "jobs follow poll payload requires token".to_owned())?;
                self.registry.follow_poll(token).ok_or_else(|| {
                    format!("jobs follow poll: feed {token} is not open")
                }).map(|(frames, cursor, closed)| {
                    json!({ "frames": frames, "cursor": cursor, "closed": closed })
                })
            }
            1014 => self.start_external_job(request),
            1015 => {
                let id = request
                    .get("jobId")
                    .or_else(|| request.get("id"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| "jobs append payload requires jobId".to_owned())?;
                let text = require_str(request, "text", "jobs append")?;
                let channel = match opt_str(request, "channel").as_deref() {
                    None | Some("stdout") => None,
                    Some("stderr") => Some(crate::jobs_types::JobChannel::Stderr),
                    Some("log") => Some(crate::jobs_types::JobChannel::Log),
                    Some(other) => return Err(format!("jobs append: unknown channel {other}")),
                };
                self.registry.external_append(id, &text, channel);
                Ok(json!({}))
            }
            1016 => {
                let id = request
                    .get("jobId")
                    .or_else(|| request.get("id"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| "jobs progress payload requires jobId".to_owned())?;
                let line = require_str(request, "line", "jobs progress")?;
                self.registry.external_progress(id, &line);
                Ok(json!({}))
            }
            1017 => {
                let id = request
                    .get("jobId")
                    .or_else(|| request.get("id"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| "jobs settle payload requires jobId".to_owned())?;
                let outcome = request
                    .get("outcome")
                    .ok_or_else(|| "jobs settle payload requires outcome".to_owned())?;
                let status = match outcome.get("status").and_then(Value::as_str) {
                    Some("completed") => crate::jobs_types::JobStatus::Completed,
                    Some("killed") => crate::jobs_types::JobStatus::Killed,
                    Some("failed") => crate::jobs_types::JobStatus::Failed,
                    Some(other) => {
                        return Err(format!("jobs settle: invalid terminal status {other}"));
                    }
                    None => return Err("jobs settle: outcome requires status".to_owned()),
                };
                let detail = outcome
                    .get("detail")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let result = outcome
                    .get("result")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                self.registry.external_settle(
                    id,
                    JobOutcome {
                        status,
                        detail,
                        result,
                    },
                );
                Ok(json!({}))
            }
            1013 => {
                let session_id = require_str(request, "sessionId", "jobs web kill")?;
                let job_id = require_str(request, "jobId", "jobs web kill")?;
                // The fenced read first: unknown and foreign jobs answer
                // the same job/not-found value (the dsh one-story arm).
                if self.registry.get(&job_id, Some(&session_id)).is_err() {
                    return Ok(json!({ "error": {
                        "code": "job/not-found",
                        "message": "the session's job list no longer carries a killable row under that id",
                        "details": { "sessionId": session_id, "jobId": job_id },
                    }}));
                }
                let outcome = self
                    .registry
                    .kill(&job_id, Some(&session_id), Some("cancelled by the user"))
                    .map_err(|error| format!("jobs web kill: {error}"))?;
                Ok(json!({ "outcome": outcome }))
            }
            other => Err(format!("unknown jobs method {other}")),
        }
    }

    /// Terminates every subprocess bound to one tool call, recording the
    /// kill cause first so the waiting body reads the cause from the
    /// wait reply (the Q16b-3A carrier leg; the count of killed handles
    /// rides back).
    fn sweep_subprocesses_by_tool_call(&self, call_id: &str, reason: Option<&str>) -> usize {
        let prefix = format!("{call_id}:ptc:");
        if let Some(remote) = &self.remote {
            let matched: Vec<String> = self
                .remote_subprocesses
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .filter(|(_, tool_call)| {
                    tool_call.as_ref().is_some_and(|call| {
                        call.call_id == call_id || call.call_id.starts_with(&prefix)
                    })
                })
                .map(|(handle, _)| handle.clone())
                .collect();
            for handle in &matched {
                let _ignored = remote.call(
                    fr_wire::services::subprocess::METHOD_TERMINATE,
                    &json!({ "handle": handle, "reason": reason }),
                );
            }
            return matched.len();
        }
        let handles: Vec<Arc<SubprocessHandle>> = {
            let table = self
                .subprocesses
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            table
                .values()
                .filter(|entry| {
                    entry.tool_call.as_ref().is_some_and(|call| {
                        call.call_id == call_id || call.call_id.starts_with(&prefix)
                    })
                })
                .map(|entry| Arc::clone(&entry.handle))
                .collect()
        };
        for handle in &handles {
            if let Some(reason) = reason {
                handle.record_kill_reason(reason);
            }
            handle.terminate();
        }
        handles.len()
    }

    /// Serves the `'shell'` 2000+ band.
    fn serve_shell(&self, method: u32, request: &Value) -> Result<Value, String> {
        match method {
            2000 => Ok(json!({
                "plugin": crate::plugin_shell::PLUGIN_NAME,
                "service": "shell",
                "methods": ["describe", "sandboxMode", "resolve", "start", "result"],
            })),
            2001 => {
                let kind = shell_kind(request)?;
                let mode = self
                    .executors
                    .get(&kind)
                    .ok_or_else(|| format!("shell kind {} is not mounted", kind.as_str()))?
                    .sandbox_mode();
                Ok(json!({ "mode": mode }))
            }
            2002 => {
                let kind = shell_kind(request)?;
                let executor = self
                    .executors
                    .get(&kind)
                    .ok_or_else(|| format!("shell kind {} is not mounted", kind.as_str()))?;
                let request_value = request
                    .get("request")
                    .cloned()
                    .ok_or_else(|| "shell resolve payload requires request".to_owned())?;
                let parsed: ShellExecRequest = serde_json::from_value(request_value)
                    .map_err(|error| format!("shell resolve request decode failed: {error}"))?;
                let spec = executor.resolve(parsed)?;
                serde_json::to_value(spec)
                    .map(|spec| json!({ "spec": spec }))
                    .map_err(|error| format!("shell reply encode failed: {error}"))
            }
            2003 => {
                let start: WireStart = serde_json::from_value(request.clone())
                    .map_err(|error| format!("shell start payload decode failed: {error}"))?;
                let job_id = self.start(
                    start.shell,
                    start.spec,
                    start.args.command,
                    start.owner,
                    start.tool_call,
                    start.escalation_modes,
                )?;
                let workdir = self
                    .started
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .get(&job_id)
                    .map(|entry| entry.cwd.clone())
                    .unwrap_or_default();
                Ok(json!({ "job_id": job_id, "workdir": workdir }))
            }
            2004 => {
                let job_id = require_str(request, "job_id", "shell result")?;
                self.process_result(&job_id)
            }
            other => Err(format!("unknown shell method {other}")),
        }
    }

    /// Serves the `'terminals'` 3000+ band (the PTY registry; the
    /// registry's coded failure texts ride through verbatim). Sends
    /// split into start/wait/cancel/read slices; the spawn and the
    /// close stay bounded blocking calls (the band discipline).
    fn serve_terminals(&self, method: u32, request: &Value) -> Result<Value, String> {
        if (3002..=3005).contains(&method) {
            return self.serve_terminal_send(method, request);
        }
        if method == 3010 {
            return self.serve_terminal_background(request);
        }
        match method {
            3000 => Ok(json!({
                "plugin": crate::plugin_shell::PLUGIN_NAME,
                "service": "terminals",
                "methods": [
                    "describe", "spawn", "startSend", "sendWait", "sendCancel", "sendRead",
                    "read", "signal", "kill", "list", "sendBackground",
                ],
            })),
            3001 => {
                let owner = require_str(request, "owner", "terminals spawn")?;
                let spawn_request = SpawnRequest {
                    backend_type: require_str(request, "type", "terminals spawn")?,
                    name: opt_str(request, "name"),
                    cwd: opt_str(request, "cwd"),
                    interactive: false,
                };
                let result = self
                    .terminals
                    .spawn(&owner, &spawn_request)
                    .map_err(|failure| failure.message)?;
                Ok(terminal_spawn_json(&result))
            }
            3006 => {
                let owner = require_str(request, "owner", "terminals read")?;
                let session_id = require_str(request, "sessionId", "terminals read")?;
                let offset = optional_index(request, "offset")?;
                let count = optional_index(request, "count")?;
                let page = self
                    .terminals
                    .read(&owner, &session_id, offset, count)
                    .map_err(|failure| failure.message)?;
                Ok(json!({
                    "text": page.text,
                    "totalLines": page.total_lines,
                    "lineBegin": page.line_begin,
                    "lineEnd": page.line_end,
                    "truncated": page.truncated,
                }))
            }
            3007 => {
                let owner = require_str(request, "owner", "terminals signal")?;
                let session_id = require_str(request, "sessionId", "terminals signal")?;
                let signal = require_str(request, "signal", "terminals signal")?;
                let target_pgid = self
                    .terminals
                    .signal(&owner, &session_id, &signal)
                    .map_err(|failure| failure.message)?;
                Ok(json!({ "delivered": true, "targetPgid": target_pgid }))
            }
            3008 => {
                let owner = require_str(request, "owner", "terminals kill")?;
                let session_id = require_str(request, "sessionId", "terminals kill")?;
                let reason =
                    opt_str(request, "reason").unwrap_or_else(|| "model request".to_owned());
                let closed = self
                    .terminals
                    .kill(&owner, &session_id, &reason)
                    .map_err(|failure| failure.message)?;
                recover(&self.sends).remove(&(owner, session_id));
                Ok(json!({ "closed": closed }))
            }
            3009 => {
                let owner = require_str(request, "owner", "terminals list")?;
                let sessions: Vec<Value> = self
                    .terminals
                    .list(&owner)
                    .iter()
                    .map(terminal_snapshot_json)
                    .collect();
                Ok(json!({ "sessions": sessions }))
            }
            other => Err(format!("unknown terminals method {other}")),
        }
    }

    /// Serves the send-slice quartet: start/wait/cancel/read (the
    /// exclusive send's wire face; the wait is the bounded poll slice).
    fn serve_terminal_send(&self, method: u32, request: &Value) -> Result<Value, String> {
        match method {
            3002 => {
                let (owner, session_id) = terminal_send_request(request)?;
                let text = require_str(request, "text", "terminals startSend")?;
                let submit = request
                    .get("submit")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let operation = self
                    .terminals
                    .start_send(&owner, &session_id, &text, submit)
                    .map_err(|failure| failure.message)?;
                recover(&self.sends).insert((owner, session_id), Arc::clone(&operation));
                Ok(json!({}))
            }
            3003 => {
                let (owner, session_id) = terminal_send_request(request)?;
                let timeout_ms = request
                    .get("timeout_ms")
                    .and_then(Value::as_f64)
                    .ok_or_else(|| "terminals sendWait payload requires timeout_ms".to_owned())?;
                let timeout_ms = ms_checked(timeout_ms, "invalid wait timeout")?;
                let operation = self.active_send(&owner, &session_id)?;
                let deadline = Instant::now() + Duration::from_millis(timeout_ms);
                while !operation.is_settled() {
                    if Instant::now() >= deadline {
                        return Ok(json!({ "settled": false }));
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                let result = operation
                    .done()
                    .map_err(|error| format!("PTY send failed: {error}"))?;
                Ok(send_result_json(&result))
            }
            3004 => {
                let (owner, session_id) = terminal_send_request(request)?;
                let operation = self.active_send(&owner, &session_id)?;
                let cancelled = operation.cancel();
                Ok(json!({ "cancelled": cancelled }))
            }
            _ => {
                let (owner, session_id) = terminal_send_request(request)?;
                let operation = self.active_send(&owner, &session_id)?;
                let (delta, truncated) = operation.read_output();
                Ok(json!({ "delta": delta, "truncated": truncated }))
            }
        }
    }

    /// Serves the `'terminals'` browser band (the W4-c web
    /// user-terminal face over [`Self::browser`]). The cwd rides the
    /// payload (the web adapter reads it through its own
    /// working-directory edge — the shell artifact gains no inject
    /// beyond the tool band). Value-shaped refusals ride the OK channel
    /// as `{error: BrowserFailure}` documents; transport faults stay
    /// the `Err` face.
    #[expect(
        clippy::too_many_lines,
        reason = "the band mirrors the dsh browser face one arm per method (10 wire selectors); splitting the match would scatter the one-face-per-method correspondence"
    )]
    fn serve_terminal_browser(&self, method: u32, request: &Value) -> Result<Value, String> {
        use fr_wire::services::terminals_browser as wire;
        // One refusal projection: the domain's typed failure onto the
        // value channel (the dsh RemoteError face).
        let refused = |failure: crate::terminal_browser::BrowserFailure| -> Value {
            json!({ "error": failure.to_value() })
        };
        match method {
            wire::METHOD_ENVIRONMENT => {
                let cwd = opt_str(request, "cwd").unwrap_or_else(|| "/".to_owned());
                Ok(crate::terminal_browser::BrowserTerminals::environment(&cwd).to_value())
            }
            wire::METHOD_SHELLS => {
                let shells = crate::terminal_browser::discover_shells(&[
                    "zsh",
                    "bash",
                    "fish",
                    "pwsh",
                    "powershell",
                    "cmd",
                ]);
                Ok(json!({ "shells": shells
                    .iter()
                    .map(crate::terminal_browser::TerminalShell::to_value)
                    .collect::<Vec<_>>() }))
            }
            wire::METHOD_LIST => {
                let session_id = require_str(request, "sessionId", "terminals list")?;
                Ok(json!({ "terminals": self.browser().list(&session_id) }))
            }
            wire::METHOD_CREATE => {
                let session_id = require_str(request, "sessionId", "terminals create")?;
                let cwd = opt_str(request, "cwd").unwrap_or_else(|| "/".to_owned());
                let Some(request_value) = request.get("request") else {
                    return Ok(refused(crate::terminal_browser::BrowserFailure {
                        code: "terminal/unavailable",
                        message: "the create request carries no terminal request document",
                        details: json!({}),
                    }));
                };
                self.browser()
                    .create(&session_id, request_value, &cwd)
                    .map_or_else(
                        |failure| Ok(refused(failure)),
                        |terminal| Ok(json!({ "terminal": terminal })),
                    )
            }
            wire::METHOD_RETAIN_OPEN => {
                let session_id = require_str(request, "sessionId", "terminals retain")?;
                let id = require_str(request, "id", "terminals retain")?;
                self.browser().retain_open(&session_id, &id).map_or_else(
                    |failure| Ok(refused(failure)),
                    |open| Ok(json!({ "stream": open })),
                )
            }
            wire::METHOD_RETAIN_POLL => {
                let stream_id = require_str(request, "streamId", "terminals retain poll")?;
                let cursor = request.get("cursor").and_then(Value::as_u64).unwrap_or(0);
                let (frames, next, closed) = self
                    .browser()
                    .retain_poll(&stream_id, cursor)
                    .map_err(|error| format!("terminals retain poll: {error}"))?;
                Ok(json!({ "frames": frames, "cursor": next, "closed": closed }))
            }
            wire::METHOD_ATTACH_OPEN => {
                let session_id = require_str(request, "sessionId", "terminals attach")?;
                let id = require_str(request, "id", "terminals attach")?;
                let raw_projection =
                    request.get("projection").and_then(Value::as_str) == Some("ansi");
                self.browser()
                    .attach_open(&session_id, &id, raw_projection)
                    .map_or_else(
                        |failure| Ok(refused(failure)),
                        |open| Ok(json!({ "stream": open })),
                    )
            }
            wire::METHOD_ATTACH_POLL => {
                let stream_id = require_str(request, "streamId", "terminals attach poll")?;
                // The gateway's uplink deposit rides the poll face: the
                // deposit command lands on the generation's input queue.
                // A deposit-only call (no cursor — the uplink reply is
                // fire-and-forget) stops there: draining now would burn
                // the ack/echo frames on a reply nobody reads and advance
                // the observed watermark past output the next real poll
                // can never re-read. The carrier's next poll delivers the
                // queued input's effects (the dsh poll rhythm).
                if let Some(item) = request.get("deposit").filter(|item| !item.is_null())
                    && request.get("cursor").is_none()
                {
                    self.browser()
                        .deposit_input(&stream_id, item)
                        .map_err(|error| format!("terminals attach deposit: {error}"))?;
                    return Ok(json!({ "frames": [], "cursor": 0, "closed": false }));
                }
                let cursor = request.get("cursor").and_then(Value::as_u64).unwrap_or(0);
                // A poll-borne deposit lands on the generation's input
                // queue before the drain runs (one wire call, one
                // delivery); the drain's ack answers it.
                if let Some(item) = request.get("deposit").filter(|item| !item.is_null()) {
                    self.browser()
                        .deposit_input(&stream_id, item)
                        .map_err(|error| format!("terminals attach deposit: {error}"))?;
                }
                let (frames, next, closed) = self
                    .browser()
                    .attach_poll(&stream_id, cursor)
                    .map_err(|error| format!("terminals attach poll: {error}"))?;
                Ok(json!({ "frames": frames, "cursor": next, "closed": closed }))
            }
            wire::METHOD_RENAME => {
                let session_id = require_str(request, "sessionId", "terminals rename")?;
                let id = require_str(request, "id", "terminals rename")?;
                let title = require_str(request, "title", "terminals rename")?;
                self.browser()
                    .rename(&session_id, &id, &title)
                    .map_or_else(|failure| Ok(refused(failure)), |()| Ok(json!({})))
            }
            wire::METHOD_CLOSE => {
                let session_id = require_str(request, "sessionId", "terminals close")?;
                let id = require_str(request, "id", "terminals close")?;
                let closed = self.browser().close(&session_id, &id);
                Ok(json!({ "closed": closed }))
            }
            other => Err(format!("unknown terminals browser method {other}")),
        }
    }

    /// Serves the absorbed background send: the dsh tool's `jobs.start`
    /// lowers onto the jobs band with the send pull source.
    fn serve_terminal_background(&self, request: &Value) -> Result<Value, String> {
        let owner = require_str(request, "owner", "terminals sendBackground")?;
        let session_id = require_str(request, "sessionId", "terminals sendBackground")?;
        let text = require_str(request, "text", "terminals sendBackground")?;
        let submit = request
            .get("submit")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let label = require_str(request, "label", "terminals sendBackground")?;
        let call_id = require_str(request, "callId", "terminals sendBackground")?;
        let tool_call = Some(JobToolCall {
            call_id,
            root_call_id: opt_str(request, "rootCallId").unwrap_or_default(),
        });
        let output_limit_bytes = request.get("outputLimitBytes").and_then(Value::as_f64);
        let job_id = self.start_send_background(
            &owner,
            &session_id,
            &text,
            submit,
            label,
            tool_call,
            output_limit_bytes,
        )?;
        Ok(json!({ "jobId": job_id }))
    }

    fn active_send(&self, owner: &str, session_id: &str) -> Result<Arc<SendOperation>, String> {
        self.terminals
            .send_operation(owner, session_id)
            .map_err(|failure| failure.message)
    }

    /// The absorbed background send (the dsh tool's `jobs.start` with
    /// the send pull source; the closure cannot cross the wire, so the
    /// job registration lives here — the `shell.start` judgment).
    ///
    /// # Errors
    ///
    /// The jobs admission refusal, or a failed send registration inside
    /// the starter (the dsh run-starter throw).
    #[expect(
        clippy::too_many_arguments,
        reason = "the wire payload lowers field-for-field; grouping would hide the dsh argument order"
    )]
    pub fn start_send_background(
        &self,
        owner: &str,
        session_id: &str,
        text: &str,
        submit: bool,
        label: String,
        tool_call: Option<JobToolCall>,
        output_limit_bytes: Option<f64>,
    ) -> Result<String, String> {
        let slot: SendSlot = Arc::new(Mutex::new(None));
        let jobs_registry = Arc::clone(&self.registry);
        let terminals = Arc::clone(&self.terminals);
        let run_threads = Arc::clone(&self.run_threads);
        let run_owner = owner.to_owned();
        let run_session = session_id.to_owned();
        let run_text = text.to_owned();
        let job_spec = JobSpec {
            kind: "pty-send".to_owned(),
            label,
            owner: Some(owner.to_owned()),
            tool_call,
            output_limit_bytes,
            output: vec![(None, send_source(Arc::clone(&slot)))],
            run: Box::new(move |handle| {
                let job_id = handle.id().to_owned();
                let started = terminals
                    .start_send(&run_owner, &run_session, &run_text, submit)
                    .map_err(|failure| failure.message)?;
                *recover(&slot) = Some(Arc::clone(&started));
                let outcome_slot = Arc::new(JobOutcomeSlot::default());
                let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let watcher_cancelled = Arc::clone(&cancelled);
                let watcher_outcome = Arc::clone(&outcome_slot);
                let watcher_started = Arc::clone(&started);
                let watcher_registry = Arc::clone(&jobs_registry);
                let join = std::thread::Builder::new()
                    .name("fr-shell-pty-send".to_owned())
                    .spawn(move || {
                        let outcome = match watcher_started.done() {
                            Ok(result) => JobOutcome {
                                status: if watcher_cancelled
                                    .load(std::sync::atomic::Ordering::SeqCst)
                                {
                                    crate::jobs_types::JobStatus::Killed
                                } else {
                                    crate::jobs_types::JobStatus::Completed
                                },
                                detail: Some(send_detail(&result)),
                                result: None,
                            },
                            Err(error) => JobOutcome {
                                status: crate::jobs_types::JobStatus::Failed,
                                detail: Some(error),
                                result: None,
                            },
                        };
                        watcher_outcome.store(outcome.clone());
                        watcher_registry.producer_settled(&job_id, outcome, true);
                    })
                    .map_err(|error| format!("pty-send watcher spawn failed: {error}"))?;
                {
                    let mut threads = recover(&run_threads);
                    threads.retain(|thread| !thread.is_finished());
                    threads.push(join);
                }
                let cancel_started = Arc::clone(&started);
                let cancel_flag = Arc::clone(&cancelled);
                Ok(JobHooks {
                    cancel: Box::new(move |_reason: Option<&str>| {
                        cancel_flag.store(true, std::sync::atomic::Ordering::SeqCst);
                        // The dsh cancel leg ignores the already-delivered
                        // word (the fence keeps its one-interrupt rule).
                        let _ignored = cancel_started.cancel();
                        Ok(())
                    }),
                    done: Box::new(move || outcome_slot.load()),
                })
            }),
        };
        self.registry.start(job_spec)
    }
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

/// The largest wire wait a caller may name (the dsh `MAX_TIMER_DELAY_MS`).
///
/// Every wire wait arm below sits inside the dougong instance lock, which
/// spans the whole call, so the bound is the platform timer ceiling rather
/// than a policy choice: dsh reaches it through `deadline()`'s
/// `assertTimerDelay` (`packages/util/timeout/src/index.ts:27-29`), which
/// `jobs-local`'s `waitJob` calls, so a dsh wait above it refuses too.
const MAX_WIRE_WAIT_MS: f64 = fr_timeout::MAX_TIMER_DELAY_MS;

/// The one validated-millisecond gate (the P2-6 single site): turns one
/// wire timeout into the whole-millisecond value the `Duration` domain
/// takes, rejecting every value the domain cannot represent with the
/// caller's verbatim failure prefix.
///
/// The four wire handlers (subprocess wait/waitOutput, terminals sendWait,
/// jobs wait) used to repeat the positive-finite predicate and its error
/// text at their own call sites, which is how the NaN-to-0 ms default could
/// slip through a new arm (the 8o lesson: a permissive default hides the
/// contract break). Keeping the gate here makes "a validated millisecond
/// count" the only way into `Duration::from_millis`.
///
/// Two bounds beyond the plain positive-finite predicate, both dsh-faithful:
/// - `> MAX_WIRE_WAIT_MS` is refused: the dsh `deadline` arm refuses it
///   through `assertTimerDelay`, and a truncated `u64::MAX` would otherwise
///   saturate the `Instant` deadline into a wait that runs to completion.
/// - A positive sub-millisecond value schedules one millisecond, never a
///   zero-length wait: Node's timer floor (`setTimeout(0.5)` fires at 1 ms),
///   which a bare `as u64` truncation would lose.
///
/// # Errors
///
/// Returns `<failure prefix>: expected a positive number of milliseconds,
/// got <rendered value>` for a non-finite or non-positive value, or
/// `<failure prefix>: expected no more than <ceiling> milliseconds, got
/// <rendered value>` above [`MAX_WIRE_WAIT_MS`].
pub(crate) fn ms_checked(timeout_ms: f64, failure: &str) -> Result<u64, String> {
    if !timeout_ms.is_finite() || timeout_ms <= 0.0 {
        return Err(format!(
            "{failure}: expected a positive number of milliseconds, got {}",
            js_number(timeout_ms)
        ));
    }
    if timeout_ms > MAX_WIRE_WAIT_MS {
        return Err(format!(
            "{failure}: expected no more than {} milliseconds, got {}",
            js_number(MAX_WIRE_WAIT_MS),
            js_number(timeout_ms)
        ));
    }
    #[expect(
        clippy::cast_sign_loss,
        clippy::cast_possible_truncation,
        reason = "the gate above proves the value is finite, positive, and within the timer ceiling, so the truncation is exact"
    )]
    let whole = timeout_ms as u64;
    // Node's timer floor: a sub-millisecond delay schedules 1 ms.
    Ok(whole.max(1))
}

#[cfg(test)]
mod tests;
