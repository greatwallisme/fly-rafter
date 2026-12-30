// Rust guideline compliant 2026-11-08
//! The persistent in-memory execution table (dsh
//! `ptc-runtime-node/src/persistent.ts` 1:1).
//!
//! One retained Node REPL process per state owner: the process survives
//! between evaluations, variables persist across calls for the same
//! owner, and every settle condition that interrupts the process clears
//! the retained state with the dsh "retained variables were cleared"
//! message family.
//!
//! The threading model mirrors the per-call runtime: pump threads move
//! bytes into one event channel, and the thread that submitted the
//! evaluation runs the settle loop. The single-concurrency invariant
//! (`assertIdle`) is a synchronous flag check at admission, so no
//! evaluation object is ever shared between threads. External disposal
//! (teardown, policy invalidation) flips `dispose_requested`, cancels
//! the in-flight evaluation's fused cancellation, and waits on the
//! kernel quiescence condvar; the evaluation observes the abort as a
//! channel event, settles with the verbatim dispose text, and stops
//! the process.
//!
//! State owners are agent id strings (the M1 judgment: the agent is the
//! session, so there is no object identity to key on); an ownerless run
//! uses a one-shot process that stops at settlement. Agent liveness has
//! no disposal event in M1, so admission checks it lazily and releases
//! dead owners' kernels first.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::bindings::{NamespaceDecl, validate_bindings};
use crate::channel::{ByteTransport, Frame, WriteQueue, send_frame};
use crate::child::bootstrap_args;
use crate::config::{LaunchKind, PtcConfig};
use crate::json_text::json_value_bytes_up_to;
use crate::ledger::{LedgerFailure, LedgerFailureKind, LedgerOutcome, OutputEntry, OutputLedger};
use crate::runtime::{
    BindingNamespace, Cancellation, ConfineError, DriverEvent, ExecSeams, ExitOutcome,
    PolicyRequest, RunOutcome, RunSandbox, RunSpec, SpawnRequest, SpawnedChild, Terminator,
    boot_payload, child_environment, config_u64, pump_control, pump_output, signal_name,
};

/// Why a persistent admission was refused (the dsh thrown messages,
/// verbatim — they reach the model through the same tool-failure
/// surface as in dsh).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PersistentRunError {
    /// The table disposed before the run.
    #[error("persistent PTC: run after disposal")]
    RunAfterDisposal,
    /// The directory was not absolute.
    #[error("persistent PTC: cwd must be absolute")]
    CwdNotAbsolute,
    /// The spec lacked a resolved policy, directory, or deadline.
    #[error("persistent PTC: run requires resolved inputs with a sandbox policy")]
    UnresolvedInputs,
    /// A live retained process belongs to the owner under a different
    /// sandbox policy; release it first.
    #[error("persistent PTC: release the retained environment before changing its sandbox policy")]
    ReleaseBeforeSwitch,
    /// One evaluation is already running for this owner.
    #[error("persistent PTC does not accept concurrent runs for one state owner")]
    ConcurrentRuns,
    /// The previous evaluation's process cleanup has not finished.
    #[error(
        "persistent PTC environment cleanup is incomplete; release the owner before running another program"
    )]
    CleanupIncomplete,
}

/// Resolves caller inputs into a complete persistent run spec.
///
/// This is dsh `InMemoryExecution.resolve` (persistent.ts lines
/// 317-323): the directory defaults to the policy workspace root, the
/// deadline clamps under the deployment maximum with the persistent
/// label.
///
/// # Errors
///
/// Returns the persistent message family: a non-absolute directory or a
/// timeout hint failing the clamp rules.
pub fn resolve_persistent(
    program: String,
    bindings: Vec<BindingNamespace>,
    cwd: Option<std::path::PathBuf>,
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
    let cwd = cwd.unwrap_or_else(|| std::path::PathBuf::from(&policy.workspace_root));
    if !cwd.is_absolute() {
        return Err(PersistentRunError::CwdNotAbsolute.to_string());
    }
    let timeout_ms = match timeout_ms {
        None => None,
        Some(hint) => Some(
            fr_timeout::clamp_timeout(
                Some(hint),
                config.timeout_ms,
                config.max_timeout_ms,
                "persistent PTC timeoutMs",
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
        program_format: crate::runtime::ProgramFormat::ScopedRepl,
        retains_state: true,
        discard_completion: false,
        disable_node_api: config.disable_node_api,
    })
}

/// The kernel lifecycle phase (dsh `Kernel`'s running/cleanupPending/
/// closed trio, one active state at a time).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Phase {
    /// No evaluation runs; the process (when live) retains state.
    #[default]
    Idle,
    /// One evaluation is on the loop.
    Running,
    /// Process cleanup is in flight (`assertIdle`'s second sentence).
    Stopping,
    /// The kernel stopped or disposal was requested; no new
    /// evaluations and the table replaces it.
    Stopped,
}

/// The process faces and wire state behind the kernel mutex.
#[derive(Debug)]
struct KernelInner {
    /// The kernel lifecycle phase.
    phase: Phase,
    /// External disposal requested: the active evaluation settles with
    /// the dispose text and the process stops.
    dispose_requested: bool,
    /// The file-effect policy the live process was confined under.
    policy: PolicyRequest,
    /// The in-flight evaluation's cancellation (the disposal fuse).
    active_cancel: Option<Cancellation>,
    /// The policy-watch registration, removed at the first stop.
    registration: Option<WatchRegistration>,
    /// The process faces between evaluations (`None` before the first
    /// start and after every stop).
    process: Option<ProcessFaces>,
    /// The ready handshake completed.
    ready: bool,
    /// The evaluation id sequence (the first evaluation is 1).
    sequence: u64,
    /// The binding-call id watermark (kernel-lifetime, starts at 1; the
    /// child mirror increments its own counter across evaluations).
    next_call_id: u64,
    /// The confinement report of the live process.
    confined: Option<crate::runtime::ConfinedArgv>,
    /// The settled exit observed between or during evaluations.
    exit_outcome: Option<ExitOutcome>,
    /// The bounded stderr tail for exit diagnostics.
    stderr_tail: String,
}

/// The lock pair behind one kernel: the state mutex and its
/// quiescence condvar (std condvars pair with a mutex from outside).
#[derive(Debug)]
struct KernelShared {
    /// The mutable wire state.
    state: Mutex<KernelInner>,
    /// The quiescence broadcast (disposal waits on it).
    condvar: Condvar,
}

/// The live process faces moved out of the kernel for the evaluation
/// loop and returned on retention (dropped after a stop).
struct ProcessFaces {
    /// The pump event sink (replies and the timer ride `tx`).
    tx: std::sync::mpsc::Sender<DriverEvent>,
    /// The receiving half.
    rx: std::sync::mpsc::Receiver<DriverEvent>,
    /// The control pipe write half (run frames and binding replies).
    control_write: Box<dyn ByteTransport>,
    /// The idempotent kill face.
    terminator: Arc<dyn Terminator>,
    /// The bounded queued-output accounting.
    write_queue: WriteQueue,
    /// The managed-termination grace (the drain budget).
    grace_ms: f64,
}

impl std::fmt::Debug for ProcessFaces {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessFaces").finish_non_exhaustive()
    }
}

/// One settled evaluation (dsh `Evaluation.finish`'s decision record).
#[derive(Debug)]
struct Settlement {
    /// The failure, when the evaluation did not succeed.
    failure: Option<LedgerFailure>,
    /// The completion value, on a clean success with one.
    value: Option<Value>,
    /// Whether the settle discards the retained environment.
    discard: bool,
}

/// One evaluation's loop state (the per-evaluation `Evaluation`
/// record).
#[derive(Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the evaluation mirrors the protocol output and ownership flags"
)]
struct Evaluation {
    /// The evaluation id (the envelope key).
    id: u64,
    /// Whether this evaluation runs in a temporary ownerless process.
    ownerless: bool,
    /// The pending cooperative interrupt failure (timeout/abort).
    interrupt: Option<LedgerFailure>,
    /// The wall-clock budget, for the deadline message.
    deadline_ms: Option<f64>,
    /// The combined output ledger.
    ledger: OutputLedger,
    /// The admitted ordered output entries.
    outputs: Vec<OutputEntry>,
    /// Whether output or the terminal diagnostic was truncated.
    output_truncated: bool,
    /// Whether the child was asked to discard further output.
    discard_sent: bool,
    /// Whether the discard notification frame was sent.
    discard_notified: bool,
    /// The image attachments referenced by this evaluation's image tokens.
    image_refs: HashMap<String, Value>,
    /// The settle decision, first wins.
    settled: Option<Settlement>,
    /// The validated bindings with their host functions.
    bindings: std::collections::BTreeMap<String, BindingNamespace>,
    /// The run payload reused for every dispatch of this evaluation.
    /// The evaluation's absolute working directory (the persistent
    /// process's `process.chdir` on every run frame; the dsh `cwd`
    /// dispatch payload).
    cwd: std::path::PathBuf,
    boot: Value,
    /// The outstanding binding calls (the pending double cap).
    pending_calls: u64,
    /// The outstanding binding argument bytes (the pending double cap).
    pending_bytes: u64,
    /// The stdout/stderr end observations of this evaluation.
    ends: StreamEnds,
}

/// The drain-observation state of both output streams: `None` while
/// the stream is open, `Some(clean)` once it ended.
#[derive(Debug, Default)]
struct StreamEnds {
    /// The stdout end: open, clean EOF, or transport error.
    stdout: Option<bool>,
    /// The stderr end: open, clean EOF, or transport error.
    stderr: Option<bool>,
}

impl StreamEnds {
    /// Records one stream end.
    const fn record(&mut self, stderr: bool, clean: bool) {
        if stderr {
            self.stderr = Some(clean);
        } else {
            self.stdout = Some(clean);
        }
    }

    /// Whether both streams ended (cleanly or not).
    const fn both_ended(&self) -> bool {
        self.stdout.is_some() && self.stderr.is_some()
    }

    /// Whether both streams ended at a clean EOF.
    fn drained_clean(&self) -> bool {
        self.both_ended() && self.stdout == Some(true) && self.stderr == Some(true)
    }
}

impl Evaluation {
    /// Opens one evaluation: the retained ledger override, the fresh
    /// log sink, and the run payload (dsh `evaluate`'s per-evaluation
    /// prologue).
    fn new(id: u64, spec: &RunSpec, config: &PtcConfig, ownerless: bool) -> Self {
        let decls: Vec<NamespaceDecl> = spec
            .bindings
            .iter()
            .map(|binding| binding.decl.clone())
            .collect();
        let boot = boot_payload(
            &spec.program,
            &decls,
            config_u64(config.max_output_bytes),
            spec.program_format,
            spec.retains_state,
            spec.discard_completion,
            spec.disable_node_api,
        );
        let cwd = spec.cwd.clone();
        Self {
            id,
            ownerless,
            interrupt: None,
            deadline_ms: spec.timeout_ms,
            ledger: OutputLedger::new(config_u64(config.max_output_bytes)),
            outputs: Vec::new(),
            output_truncated: false,
            discard_sent: false,
            discard_notified: false,
            image_refs: HashMap::new(),
            settled: None,
            bindings: spec
                .bindings
                .iter()
                .map(|binding| (binding.decl.global.clone(), binding.clone()))
                .collect(),
            boot,
            pending_calls: 0,
            pending_bytes: 0,
            cwd,
            ends: StreamEnds::default(),
        }
    }

    /// Records one settle decision; the first arm wins (dsh `finish`).
    fn finish(&mut self, failure: Option<LedgerFailure>, value: Option<Value>, discard: bool) {
        if self.settled.is_some() {
            return;
        }
        self.settled = Some(Settlement {
            failure,
            value,
            discard,
        });
    }

    /// Settles through the dsh `fail` helper: the retained-cleared
    /// suffix is appended and the environment is discarded.
    fn fail(&mut self, kind: LedgerFailureKind, message: impl Into<String>) {
        self.finish(
            Some(LedgerFailure {
                kind,
                message: format!("{}; retained variables were cleared", message.into()),
            }),
            None,
            true,
        );
    }

    /// Admits one program output chunk (dsh `admit`): overflow truncates the
    /// fitting prefix and asks the child to discard further output while the
    /// evaluation continues.
    fn admit(&mut self, text: &str) {
        if self.output_truncated {
            return;
        }
        if !self.ledger.admit_text(text, &mut self.outputs) {
            self.output_truncated = true;
            self.ledger.mark_truncated();
            self.discard_sent = true;
        }
    }

    /// Admits one inspected image attachment.
    fn admit_image(&mut self, attachment: Value) {
        if self.output_truncated {
            return;
        }
        if !self
            .ledger
            .admit(&OutputEntry::Image(attachment), &mut self.outputs)
        {
            self.output_truncated = true;
            self.ledger.mark_truncated();
            self.discard_sent = true;
        }
    }
}

/// The running-evaluation guard: clears `running` and broadcasts
/// quiescence on drop (the disposal wait's wake source).
struct RunningGuard {
    shared: Arc<KernelShared>,
}

impl RunningGuard {
    /// Marks one evaluation running (the dsh `running = true` arm).
    fn enter(shared: Arc<KernelShared>) -> Self {
        {
            let mut state = shared
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.phase = Phase::Running;
        }
        Self { shared }
    }
}

impl Drop for RunningGuard {
    fn drop(&mut self) {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.phase == Phase::Running {
            state.phase = Phase::Idle;
        }
        state.active_cancel = None;
        drop(state);
        self.shared.condvar.notify_all();
    }
}

/// The per-owner managed REPL process (dsh `Kernel`, persistent.ts
/// lines 41-280).
///
/// All mutable wire state lives behind one mutex: the evaluation loop
/// takes short locks per event, the admission and disposal paths lock
/// synchronously, and no lock is ever held across a blocking wait on
/// the event channel or the seams.
pub struct Kernel {
    config: PtcConfig,
    seams: Arc<dyn ExecSeams>,
    shared: Arc<KernelShared>,
}

impl std::fmt::Debug for Kernel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Kernel")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

/// The locked kernel state (the poison-tolerant guard).
type KernelGuard<'a> = std::sync::MutexGuard<'a, KernelInner>;

impl Kernel {
    /// Opens one kernel for the given policy; the process starts lazily
    /// on the first evaluation (dsh `Kernel` construction).
    #[must_use]
    pub fn new(config: PtcConfig, policy: PolicyRequest, seams: Arc<dyn ExecSeams>) -> Self {
        let inner = KernelInner {
            phase: Phase::Idle,
            dispose_requested: false,
            policy,
            active_cancel: None,
            registration: None,
            process: None,
            ready: false,
            sequence: 0,
            next_call_id: 1,
            confined: None,
            exit_outcome: None,
            stderr_tail: String::new(),
        };
        Self {
            config,
            seams,
            shared: Arc::new(KernelShared {
                state: Mutex::new(inner),
                condvar: Condvar::new(),
            }),
        }
    }

    /// The locked state (poison-tolerant, the crate discipline).
    fn lock(&self) -> KernelGuard<'_> {
        self.shared
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Attaches the policy-watch registration (the table registers the
    /// disposal at creation; dsh `processes.register`).
    fn attach_registration(&self, registration: WatchRegistration) {
        self.lock().registration = Some(registration);
    }

    /// The policy the live process was confined under.
    #[must_use]
    pub fn policy(&self) -> PolicyRequest {
        self.lock().policy.clone()
    }

    /// Whether the kernel stopped (the table replaces closed kernels).
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.lock().phase == Phase::Stopped
    }

    /// Whether the retained process ever reached the ready handshake.
    #[must_use]
    pub fn was_ready(&self) -> bool {
        self.lock().ready
    }

    /// Whether the file-effect policy matches the requested one (mode,
    /// workspace root, and session identity, the dsh three-way
    /// compare).
    #[must_use]
    pub fn policy_matches(&self, other: &PolicyRequest) -> bool {
        let inner = self.lock();
        inner.policy.mode == other.mode
            && inner.policy.workspace_root == other.workspace_root
            && inner.policy.session_id == other.session_id
    }

    /// The single-concurrency gate (dsh `assertIdle`, the two verbatim
    /// sentences).
    ///
    /// # Errors
    ///
    /// The concurrent-runs refusal while an evaluation runs, or the
    /// cleanup-incomplete refusal while a previous cleanup is in
    /// flight.
    pub fn assert_idle(&self) -> Result<(), PersistentRunError> {
        let (running, cleaning) = {
            let inner = self.lock();
            (
                inner.phase == Phase::Running,
                inner.phase == Phase::Stopping,
            )
        };
        if running {
            return Err(PersistentRunError::ConcurrentRuns);
        }
        if cleaning {
            return Err(PersistentRunError::CleanupIncomplete);
        }
        Ok(())
    }

    /// Runs one resolved evaluation to its settle (dsh `Kernel.run`).
    /// `ownerless` marks the one-shot arm: the process stops at
    /// settlement regardless of the outcome.
    #[must_use]
    pub fn run(&self, spec: &RunSpec, ownerless: bool) -> RunOutcome {
        let _guard = RunningGuard::enter(Arc::clone(&self.shared));
        let mut session = self.evaluate(spec, ownerless);
        self.assemble_outcome(spec, &mut session)
    }

    /// Idempotent disposal (dsh `Kernel.dispose`): the active
    /// evaluation settles with the dispose text, the process stops, and
    /// the call returns after the cleanup completed.
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the condvar wait guard must live across the wait loop"
    )]
    pub fn dispose(&self) {
        let cancel = {
            let mut inner = self.lock();
            inner.dispose_requested = true;
            inner.phase = Phase::Stopped;
            inner.active_cancel.clone()
        };
        if let Some(cancel) = cancel {
            cancel.cancel("persistent PTC disposal");
            let mut inner = self.lock();
            while matches!(inner.phase, Phase::Running | Phase::Stopping) {
                inner = self
                    .shared
                    .condvar
                    .wait(inner)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
            return;
        }
        // No active evaluation: stop the retained process here.
        let faces = {
            let mut inner = self.lock();
            inner.phase = Phase::Stopping;
            inner.process.take()
        };
        let mut ends = StreamEnds::default();
        if let Some(ref faces) = faces {
            let _ = stop_faces(faces, &mut ends);
        }
        self.finish_stop();
        let _ = &mut ends;
    }

    /// The stop epilogue: clears the cleanup flag, closes the kernel,
    /// unregisters from the policy watch, and broadcasts quiescence.
    fn finish_stop(&self) {
        {
            let mut inner = self.lock();
            inner.phase = Phase::Stopped;
            if let Some(registration) = inner.registration.take() {
                registration.unregister();
            }
        }
        self.shared.condvar.notify_all();
    }

    /// The evaluation driver: the retained-cleared pre-arm, the lazy
    /// start, the envelope wire protocol loop, and the discard-armed
    /// settle (dsh `evaluate` plus the channel receive loop).
    fn evaluate(&self, spec: &RunSpec, ownerless: bool) -> Evaluation {
        let mut session = match self.prologue(spec, ownerless) {
            Ok(session) => session,
            Err(early) => return *early,
        };
        let mut faces = self.take_faces(&mut session);
        let tx = faces.tx.clone();
        spec.cancel.register(tx.clone());
        let timer_cancel = arm_wall_timer(spec, &tx);
        self.dispatch_or_cancel(spec, &mut session, &mut faces);
        while session.settled.is_none() {
            match faces.rx.recv() {
                Ok(event) => self.handle(event, &mut session, &mut faces),
                Err(std::sync::mpsc::RecvError) => {
                    session.fail(
                        LedgerFailureKind::WorkerExit,
                        "control channel ended before the program settled",
                    );
                }
            }
        }
        drop(timer_cancel);
        spec.cancel.deregister();
        self.cleanup(spec, ownerless, &mut session, faces);
        session
    }

    /// The pre-arm (dsh `evaluate`'s exit-outcome arm and the lazy
    /// start): returns `Err` with the already-settled session when the
    /// environment cannot evaluate (boxed: the settled arm carries the
    /// full evaluation state).
    fn prologue(&self, spec: &RunSpec, ownerless: bool) -> Result<Evaluation, Box<Evaluation>> {
        let poison = self.drain_stale_events();
        let mut inner = self.lock();
        if let Some(message) = poison {
            // A stray control frame arrived between evaluations (dsh
            // `receive` without an active evaluation): the kernel
            // stops and the run fails closed with the protocol text.
            let mut session = Evaluation::new(0, spec, &self.config, ownerless);
            drop(inner);
            session.fail(LedgerFailureKind::Protocol, message);
            self.finish_stop();
            return Err(Box::new(session));
        }
        if inner.phase == Phase::Stopped && inner.exit_outcome.is_none() {
            // Disposed or stopped kernels never evaluate (the table
            // replaces them); this arm guards direct callers.
            let mut session = Evaluation::new(0, spec, &self.config, ownerless);
            session.finish(
                Some(LedgerFailure {
                    kind: LedgerFailureKind::WorkerExit,
                    message: "PTC environment disposed; retained variables were cleared".to_owned(),
                }),
                None,
                true,
            );
            return Err(Box::new(session));
        }
        if let Some(outcome) = inner.exit_outcome {
            // The retained-cleared family: the process died between
            // evaluations.
            let mut session = Evaluation::new(0, spec, &self.config, ownerless);
            let failure = if spec.cancel.is_cancelled() {
                LedgerFailure {
                    kind: LedgerFailureKind::Abort,
                    message: "execution canceled; retained variables were cleared".to_owned(),
                }
            } else {
                LedgerFailure {
                    kind: LedgerFailureKind::WorkerExit,
                    message: format!(
                        "{}; retained variables were cleared",
                        exit_message(outcome, &inner.stderr_tail)
                    ),
                }
            };
            let faces_slot = inner.process.take();
            drop(inner);
            let drained = faces_slot
                .as_ref()
                .is_none_or(|faces| stop_faces(faces, &mut StreamEnds::default()));
            drop(faces_slot);
            self.finish_stop();
            if drained {
                session.finish(Some(failure), None, true);
            } else {
                session.finish(
                    Some(LedgerFailure {
                        kind: LedgerFailureKind::WorkerExit,
                        message: "managed process exited but its output did not drain cleanly"
                            .to_owned(),
                    }),
                    None,
                    true,
                );
            }
            return Err(Box::new(session));
        }
        inner.sequence += 1;
        let session = Evaluation::new(inner.sequence, spec, &self.config, ownerless);
        inner.active_cancel = Some(spec.cancel.clone());
        inner.stderr_tail.clear();
        drop(inner);
        if !self.has_process() {
            match self.start_process(spec) {
                Ok(faces) => self.lock().process = Some(faces),
                Err(failure) => {
                    let mut settled = Evaluation::new(0, spec, &self.config, ownerless);
                    settled.finish(Some(failure), None, true);
                    self.finish_stop();
                    return Err(Box::new(settled));
                }
            }
        }
        Ok(session)
    }

    /// Drains the events that accumulated while no evaluation ran (the
    /// dsh as-they-arrive processing folded to the next admission):
    /// the exit observation arms the retained-cleared family, stderr
    /// still accumulates for the exit message, output chunks and late
    /// binding replies are dropped, a stray control frame poisons the
    /// kernel, and a control EOF terminates the process so its exit
    /// event classifies. Returns the poison message, when one landed.
    fn drain_stale_events(&self) -> Option<String> {
        let faces = self.lock().process.take()?;
        let mut ends = StreamEnds::default();
        let mut poison: Option<String> = None;
        while let Ok(event) = faces.rx.try_recv() {
            match event {
                DriverEvent::ChildExited(outcome) => {
                    self.lock().exit_outcome.get_or_insert(outcome);
                }
                DriverEvent::OutputChunk { stderr, text } => {
                    if stderr {
                        let mut inner = self.lock();
                        push_stderr(&mut inner.stderr_tail, &text, &self.config);
                    }
                }
                DriverEvent::OutputEnded { stderr, end } => {
                    ends.record(stderr, end.is_ok());
                }
                DriverEvent::ControlFrame(_) => {
                    poison = Some("frame arrived without an active PTC evaluation".to_owned());
                    break;
                }
                DriverEvent::ControlFailed(error) => {
                    poison = Some(error.to_string());
                    break;
                }
                DriverEvent::ControlEnded(_message) => {
                    if self.lock().exit_outcome.is_none() {
                        faces.terminator.terminate();
                    }
                }
                DriverEvent::BindingReply { .. }
                | DriverEvent::Abort(_)
                | DriverEvent::Deadline
                | DriverEvent::StopGraceExpired { .. } => {}
            }
        }
        if poison.is_some() || self.lock().exit_outcome.is_some() {
            self.lock().phase = Phase::Stopping;
            let _ = stop_faces(&faces, &mut ends);
            self.finish_stop();
            return poison;
        }
        self.lock().process = Some(faces);
        None
    }

    /// Whether the process faces are live.
    fn has_process(&self) -> bool {
        self.lock().process.is_some()
    }

    /// Takes the process faces for the loop; settles the session when
    /// the process vanished.
    fn take_faces(&self, session: &mut Evaluation) -> ProcessFaces {
        let taken = self.lock().process.take();
        if let Some(faces) = taken {
            return faces;
        }
        session.fail(
            LedgerFailureKind::WorkerExit,
            "persistent PTC process unavailable",
        );
        ProcessFaces {
            tx: std::sync::mpsc::channel().0,
            rx: empty_receiver(),
            control_write: Box::new(SinkTransport),
            terminator: Arc::new(NoopTerminator),
            write_queue: WriteQueue::new(1),
            grace_ms: 0.0,
        }
    }

    /// The dispatch prologue: a pre-cancelled run settles immediately
    /// (the dispose text wins over the plain cancellation), else a
    /// ready kernel dispatches the run frame now.
    fn dispatch_or_cancel(
        &self,
        spec: &RunSpec,
        session: &mut Evaluation,
        faces: &mut ProcessFaces,
    ) {
        if spec.cancel.is_cancelled() {
            let disposed = self.lock().dispose_requested;
            let message = if disposed {
                "PTC environment disposed; retained variables were cleared"
            } else {
                "execution canceled; retained variables were cleared"
            };
            session.finish(
                Some(LedgerFailure {
                    kind: LedgerFailureKind::Abort,
                    message: message.to_owned(),
                }),
                None,
                true,
            );
            return;
        }
        if self.lock().ready {
            dispatch(session, faces);
        }
    }

    /// The cleanup arm (dsh `finish`'s `cleanup` choice): discard,
    /// output-limit, an ownerless one-shot, or an external disposal
    /// stops the process; the drained verdict can override the outcome.
    fn cleanup(
        &self,
        _spec: &RunSpec,
        ownerless: bool,
        session: &mut Evaluation,
        faces: ProcessFaces,
    ) {
        let stop = {
            let settlement = session.settled.as_ref();
            let discard = settlement.is_some_and(|settled| settled.discard);
            let dispose_requested = self.lock().dispose_requested;
            discard || dispose_requested || ownerless
        };
        if !stop {
            self.lock().process = Some(faces);
            return;
        }

        self.lock().phase = Phase::Stopping;
        if !stop_faces(&faces, &mut session.ends)
            && session
                .settled
                .as_ref()
                .is_some_and(|settled| settled.failure.is_none())
        {
            session.finish(
                Some(LedgerFailure {
                    kind: LedgerFailureKind::WorkerExit,
                    message: "managed process exited but its output did not drain cleanly"
                        .to_owned(),
                }),
                None,
                true,
            );
        }
        self.finish_stop();
    }

    /// Starts the retained process (dsh `Kernel.start`): resolve the
    /// executable, confine unless the mode is `danger-full-access`, and
    /// spawn the pumps with the control pipe at fd 7.
    ///
    /// # Errors
    ///
    /// The pre-spawn settlement: resolution, confinement, and spawn
    /// failures classify exactly like the per-call arms; the caller
    /// appends the retained-cleared suffix through `fail`.
    fn start_process(&self, spec: &RunSpec) -> Result<ProcessFaces, LedgerFailure> {
        if let Some(reason) = early_cancel_reason(spec) {
            return Err(LedgerFailure {
                kind: LedgerFailureKind::Abort,
                message: reason,
            });
        }
        let launch = self.resolve_launch(spec)?;
        let child = self.spawn_child(spec, &launch)?;
        self.pump_faces(child)
    }

    /// The pre-spawn half of `start_process`: resolution, confinement,
    /// and the launch argv (dsh `Kernel.start` lines 186-196).
    fn resolve_launch(
        &self,
        spec: &RunSpec,
    ) -> Result<crate::runtime::ConfinedArgv, LedgerFailure> {
        let launch = &self.config.launch;
        let executable = match self.seams.resolve_executable(&launch.executable) {
            Ok(executable) => executable,
            Err(error) => {
                let kind = match error {
                    crate::runtime::ResolveExecutableError::NotFound(_)
                    | crate::runtime::ResolveExecutableError::PermissionDenied(_) => {
                        LedgerFailureKind::SandboxUnavailable
                    }
                    crate::runtime::ResolveExecutableError::Other(_) => {
                        LedgerFailureKind::WorkerExit
                    }
                };
                return Err(LedgerFailure {
                    kind,
                    message: error.to_string(),
                });
            }
        };
        if let Some(reason) = early_cancel_reason(spec) {
            return Err(LedgerFailure {
                kind: LedgerFailureKind::Abort,
                message: reason,
            });
        }
        let frame_limit =
            u32::try_from(config_u64(self.config.max_message_bytes)).unwrap_or(u32::MAX);
        let heap_mb = self.config.max_old_generation_size_mb.trunc();
        let heap_flag = format!("--max-old-space-size={heap_mb}");
        let mut argv = vec![executable.to_string_lossy().into_owned()];
        if launch.kind == LaunchKind::NodeScript {
            argv.push(heap_flag);
        }
        match bootstrap_args(launch, frame_limit, true) {
            Ok(bootstrap) => argv.extend(bootstrap),
            Err(message) => {
                return Err(LedgerFailure {
                    kind: LedgerFailureKind::WorkerExit,
                    message,
                });
            }
        }
        let confined = if spec.policy.mode == "danger-full-access" {
            None
        } else {
            match self.seams.confine(argv.clone(), &spec.policy) {
                Ok(confined) => Some(confined),
                Err(ConfineError::Unavailable(message)) => {
                    return Err(LedgerFailure {
                        kind: LedgerFailureKind::SandboxUnavailable,
                        message,
                    });
                }
                Err(ConfineError::Other(message)) => {
                    return Err(LedgerFailure {
                        kind: LedgerFailureKind::WorkerExit,
                        message,
                    });
                }
            }
        };
        self.lock().confined.clone_from(&confined);
        if let Some(reason) = early_cancel_reason(spec) {
            return Err(LedgerFailure {
                kind: LedgerFailureKind::Abort,
                message: reason,
            });
        }
        Ok(confined.unwrap_or(crate::runtime::ConfinedArgv {
            argv,
            enforcement: None,
            runner_failure_rules: Vec::new(),
            denial_signatures: Vec::new(),
        }))
    }

    /// The spawn half of `start_process` (dsh `Kernel.start` lines
    /// 196-220).
    fn spawn_child(
        &self,
        spec: &RunSpec,
        launch: &crate::runtime::ConfinedArgv,
    ) -> Result<SpawnedChild, LedgerFailure> {
        let request = SpawnRequest {
            argv: launch.argv.clone(),
            cwd: spec.cwd.clone(),
            env: child_environment(
                &self.config.launch,
                &format!(
                    "--max-old-space-size={}",
                    self.config.max_old_generation_size_mb.trunc()
                ),
            ),
            grace_ms: self.config.grace_ms,
        };
        match self.seams.spawn(&request) {
            Ok(child) => Ok(child),
            Err(error) => {
                let spawn_failure = {
                    let inner = self.lock();
                    inner.confined.as_ref().is_some_and(|confined| {
                        self.seams.is_spawn_failure(
                            &error,
                            confined.argv.first().map(String::as_str),
                            &spec.cwd,
                        )
                    })
                };
                let kind = if spawn_failure {
                    LedgerFailureKind::SandboxUnavailable
                } else {
                    LedgerFailureKind::WorkerExit
                };
                Err(LedgerFailure {
                    kind,
                    message: error.to_string(),
                })
            }
        }
    }

    /// The pump-thread half of `start_process`: the four movers and
    /// the faces assembly.
    fn pump_faces(&self, child: SpawnedChild) -> Result<ProcessFaces, LedgerFailure> {
        let SpawnedChild {
            control_read,
            control_write,
            stdout,
            stderr,
            terminator,
            mut exit_waiter,
        } = child;
        let (tx, rx) = std::sync::mpsc::channel();
        let max_frame_bytes = config_u64(self.config.max_message_bytes);
        let stdout_tx = tx.clone();
        let stderr_tx = tx.clone();
        let control_tx = tx.clone();
        let exit_tx = tx.clone();
        let spawned = [
            std::thread::Builder::new()
                .name("fr-ptc-persistent-stdout-pump".to_owned())
                .spawn(move || pump_output(false, stdout, &stdout_tx))
                .map(|_| ()),
            std::thread::Builder::new()
                .name("fr-ptc-persistent-stderr-pump".to_owned())
                .spawn(move || pump_output(true, stderr, &stderr_tx))
                .map(|_| ()),
            std::thread::Builder::new()
                .name("fr-ptc-persistent-control-pump".to_owned())
                .spawn(move || pump_control(control_read, max_frame_bytes, &control_tx))
                .map(|_| ()),
            std::thread::Builder::new()
                .name("fr-ptc-persistent-exit-waiter".to_owned())
                .spawn(move || {
                    let outcome = exit_waiter.wait();
                    let _ignored = exit_tx.send(DriverEvent::ChildExited(outcome));
                })
                .map(|_| ()),
        ];
        if spawned.iter().any(Result::is_err) {
            return Err(LedgerFailure {
                kind: LedgerFailureKind::WorkerExit,
                message: "fr-ptc: pump thread spawn failed".to_owned(),
            });
        }
        Ok(ProcessFaces {
            tx,
            rx,
            control_write,
            terminator,
            write_queue: WriteQueue::new(max_frame_bytes),
            grace_ms: self.config.grace_ms,
        })
    }

    /// Handles one driver event (dsh `receive` plus the stream arms).
    #[expect(
        clippy::too_many_lines,
        reason = "the event router covers output, control, interrupt, and reply arms in one match"
    )]
    fn handle(&self, event: DriverEvent, session: &mut Evaluation, faces: &mut ProcessFaces) {
        match event {
            DriverEvent::OutputChunk { stderr, text } => {
                if stderr {
                    {
                        let mut inner = self.lock();
                        push_stderr(&mut inner.stderr_tail, &text, &self.config);
                    }
                }
                session.admit(&text);
                Self::notify_discard(session, faces);
            }
            DriverEvent::OutputEnded { stderr, end } => match end {
                Ok(()) => session.ends.record(stderr, true),
                Err(message) => {
                    session.ends.record(stderr, false);
                    session.fail(LedgerFailureKind::WorkerExit, message);
                }
            },
            DriverEvent::ControlFrame(frame) => self.handle_frame(&frame, session, faces),
            DriverEvent::ControlFailed(error) => {
                session.fail(LedgerFailureKind::Protocol, error.to_string());
            }
            DriverEvent::ControlEnded(_message) => {
                // The dsh transport io arm: the exit path owns the
                // classification, so the process is terminated and the
                // exit event settles the evaluation.
                let already_exited = self.lock().exit_outcome.is_some();
                if !already_exited {
                    faces.terminator.terminate();
                }
            }
            DriverEvent::ChildExited(outcome) => self.handle_exit(outcome, session),
            DriverEvent::BindingReply {
                evaluation_id,
                id,
                bytes,
                result,
            } => {
                if evaluation_id != session.id || session.interrupt.is_some() {
                    return;
                }
                Self::handle_reply(id, bytes, result, session, faces);
            }
            DriverEvent::Abort(reason) => {
                let disposed = self.lock().dispose_requested;
                if disposed {
                    session.finish(
                        Some(LedgerFailure {
                            kind: LedgerFailureKind::Abort,
                            message: "PTC environment disposed; retained variables were cleared"
                                .to_owned(),
                        }),
                        None,
                        true,
                    );
                } else if session.ownerless {
                    session.finish(
                        Some(LedgerFailure {
                            kind: LedgerFailureKind::Abort,
                            message: reason,
                        }),
                        None,
                        true,
                    );
                } else {
                    self.begin_interrupt(
                        session,
                        faces,
                        LedgerFailure {
                            kind: LedgerFailureKind::Abort,
                            message: "execution canceled".to_owned(),
                        },
                    );
                }
            }
            DriverEvent::Deadline => {
                let ms = session.deadline_ms.unwrap_or_default();
                let ready = self.lock().ready;
                let failure = LedgerFailure {
                    kind: LedgerFailureKind::Timeout,
                    message: format!(
                        "execution timed out {} ({ms}ms)",
                        if ready {
                            "during execution"
                        } else {
                            "before code started"
                        }
                    ),
                };
                if session.ownerless {
                    session.finish(Some(failure), None, true);
                } else {
                    self.begin_interrupt(session, faces, failure);
                }
            }
            DriverEvent::StopGraceExpired { id } => {
                if session.id != id {
                    return;
                }
                if let Some(mut failure) = session.interrupt.take() {
                    failure
                        .message
                        .push_str("; retained variables were cleared");
                    session.finish(Some(failure), None, true);
                }
            }
        }
    }

    /// The exit classification arm (dsh `handle.done`): the exit
    /// outcome records once; the first observation settles the active
    /// evaluation with the classified message.
    fn handle_exit(&self, outcome: ExitOutcome, session: &mut Evaluation) {
        let mut inner = self.lock();
        if inner.exit_outcome.replace(outcome).is_some() {
            return;
        }
        let classified = inner.confined.as_ref().and_then(|confined| {
            self.seams.classify_runner_failure(
                outcome.code,
                &inner.stderr_tail,
                &confined.runner_failure_rules,
            )
        });
        let message = exit_message(outcome, &inner.stderr_tail);
        let kind = if classified.is_some() {
            LedgerFailureKind::SandboxUnavailable
        } else {
            LedgerFailureKind::WorkerExit
        };
        drop(inner);
        session.fail(kind, message);
    }

    /// The settled binding reply arm (dsh `receive`'s reply send): the
    /// pending budget releases first; the reply crosses only while the
    /// evaluation is live.
    fn handle_reply(
        id: u64,
        bytes: u64,
        result: Result<crate::runtime::BindingValue, String>,
        session: &mut Evaluation,
        faces: &mut ProcessFaces,
    ) {
        session.pending_calls = session.pending_calls.saturating_sub(1);
        session.pending_bytes = session.pending_bytes.saturating_sub(bytes);
        if session.settled.is_some() {
            return;
        }
        let reply = match result {
            Ok(binding) => {
                crate::wire::collect_image_markers(&binding.value, &mut session.image_refs);
                crate::wire::encode_wire(&binding.value).map_or_else(
                    || {
                        json!({
                            "type": "reply",
                            "id": id,
                            "ok": false,
                            "message": "binding resolution must be lossless JSON",
                        })
                    },
                    |tokens| {
                        let mut reply = json!({
                            "type": "reply",
                            "id": id,
                            "ok": true,
                            "value": Value::Array(tokens),
                        });
                        if let Some(inspection) = binding.inspection {
                            reply["inspection"] = json!(inspection);
                        }
                        reply
                    },
                )
            }
            Err(message) => json!({ "type": "reply", "id": id, "ok": false, "message": message }),
        };
        if let Err(error) = send_frame(faces.control_write.as_mut(), &reply, &faces.write_queue) {
            session.fail(LedgerFailureKind::Protocol, error.to_string());
        }
    }

    /// Sends the one-way discard-output notification after the ledger
    /// truncates, so the child stops producing captured output.
    fn notify_discard(session: &mut Evaluation, faces: &mut ProcessFaces) {
        if !session.discard_sent || session.discard_notified {
            return;
        }
        session.discard_notified = true;
        let frame = json!({ "type": "discard-output" });
        if let Err(error) = send_frame(faces.control_write.as_mut(), &frame, &faces.write_queue) {
            session.fail(LedgerFailureKind::Protocol, error.to_string());
        }
    }

    /// Requests cooperative revocation for a retained evaluation and arms
    /// the stop-grace timer; a timely `done` preserves retained state.
    fn begin_interrupt(
        &self,
        session: &mut Evaluation,
        faces: &mut ProcessFaces,
        failure: LedgerFailure,
    ) {
        if session.interrupt.is_some() || session.settled.is_some() {
            return;
        }
        session.interrupt = Some(failure);
        let session_id = session.id;
        let frame = json!({ "type": "revoke", "id": session.id });
        if let Err(error) = send_frame(faces.control_write.as_mut(), &frame, &faces.write_queue) {
            if let Some(mut failure) = session.interrupt.take() {
                failure
                    .message
                    .push_str("; retained variables were cleared");
                session.finish(Some(failure), None, true);
            }
            let _ = error;
            return;
        }
        let tx = faces.tx.clone();
        let grace = self.config.stop_grace_ms.max(1.0);
        let _spawned = std::thread::Builder::new()
            .name("fr-ptc-stop-grace".to_owned())
            .spawn(move || {
                let _outcome =
                    fr_timeout::WaitToken::new().wait_for(Duration::from_millis(config_u64(grace)));
                let _ignored = tx.send(DriverEvent::StopGraceExpired { id: session_id });
            });
    }

    /// Handles one control frame (dsh `receive`, persistent.ts lines
    /// 222-279): the ready handshake once, then the `{id, payload}`
    /// envelope of the active evaluation.
    #[expect(
        clippy::too_many_lines,
        reason = "the ready handshake, evaluation envelope, and interrupt settlement share one frame router"
    )]
    fn handle_frame(&self, frame: &Frame, session: &mut Evaluation, faces: &mut ProcessFaces) {
        if !frame.value.is_object() {
            session.fail(LedgerFailureKind::Protocol, "invalid persistent PTC frame");
            return;
        }
        let became_ready = {
            let mut inner = self.lock();
            if inner.ready {
                false
            } else {
                if frame.value.get("type").and_then(Value::as_str) != Some("ready") {
                    drop(inner);
                    session.fail(
                        LedgerFailureKind::Protocol,
                        "expected persistent PTC readiness",
                    );
                    return;
                }
                if frame.value.get("version").and_then(Value::as_u64) != Some(6) {
                    drop(inner);
                    session.fail(
                        LedgerFailureKind::Protocol,
                        "bootstrap protocol mismatch; upgrade launch.bootstrapPath with the host",
                    );
                    return;
                }
                inner.ready = true;
                true
            }
        };
        if became_ready {
            if let Some(mut failure) = session.interrupt.take() {
                failure
                    .message
                    .push_str("; retained variables were cleared");
                session.finish(Some(failure), None, true);
                return;
            }
            dispatch(session, faces);
            return;
        }
        let Some(payload) = frame
            .value
            .get("payload")
            .filter(|payload| payload.is_object())
        else {
            session.fail(
                LedgerFailureKind::Protocol,
                "frame does not belong to the active PTC evaluation",
            );
            return;
        };
        if frame.value.get("id").and_then(Value::as_u64) != Some(session.id) {
            session.fail(
                LedgerFailureKind::Protocol,
                "frame does not belong to the active PTC evaluation",
            );
            return;
        }
        match payload
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
        {
            "log" => match payload.get("text").and_then(Value::as_str) {
                Some(text) => {
                    session.admit(text);
                    Self::notify_discard(session, faces);
                }
                None => session.fail(LedgerFailureKind::Protocol, "invalid persistent PTC log"),
            },
            "output-limit" => {
                session.output_truncated = true;
                session.ledger.mark_truncated();
                session.discard_sent = true;
                Self::notify_discard(session, faces);
            }
            "image" => {
                let id = payload.get("id").and_then(Value::as_str);
                let attachment = id.and_then(|id| session.image_refs.get(id).cloned());
                match attachment {
                    Some(attachment) => session.admit_image(attachment),
                    None => {
                        session.fail(LedgerFailureKind::Protocol, "invalid persistent PTC image");
                    }
                }
                Self::notify_discard(session, faces);
            }
            "done" => {
                if let Some(mut failure) = session.interrupt.take() {
                    failure
                        .message
                        .push_str("; retained variables were preserved");
                    session.finish(Some(failure), None, false);
                } else {
                    handle_done(payload, session);
                }
            }
            "call" => self.handle_call(frame, payload, session, faces),
            _ => session.fail(
                LedgerFailureKind::Protocol,
                "unknown persistent PTC message",
            ),
        }
    }

    /// Handles one binding call payload (dsh `receive`'s call arm): the
    /// kernel-lifetime id watermark, the pending double cap, and the
    /// host reply on its helper thread. An undeclared binding answers
    /// with the dsh reply refusal (unlike the per-call arm, which
    /// settles the whole run protocol).
    #[expect(
        clippy::too_many_lines,
        reason = "binding identity, interrupt refusal, caps, and helper-thread dispatch stay together"
    )]
    fn handle_call(
        &self,
        frame: &Frame,
        payload: &Value,
        session: &mut Evaluation,
        faces: &mut ProcessFaces,
    ) {
        let identity = {
            let mut inner = self.lock();
            let valid = payload.get("id").and_then(Value::as_u64) == Some(inner.next_call_id)
                && payload.get("global").is_some_and(Value::is_string)
                && payload.get("name").is_some_and(Value::is_string);
            if valid {
                inner.next_call_id += 1;
            }
            valid
        };
        if !identity {
            session.fail(
                LedgerFailureKind::Protocol,
                "invalid persistent PTC binding identity",
            );
            return;
        }
        let global = payload
            .get("global")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let name = payload
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let function = session
            .bindings
            .get(&global)
            .and_then(|namespace| namespace.functions.get(&name))
            .map(Arc::clone);
        if session.interrupt.is_some() {
            let id = payload
                .get("id")
                .and_then(Value::as_u64)
                .unwrap_or_default();
            let reply = json!({
                "type": "reply",
                "id": id,
                "ok": false,
                "message": "PTC evaluation canceled",
            });
            if let Err(error) = send_frame(faces.control_write.as_mut(), &reply, &faces.write_queue)
            {
                session.fail(LedgerFailureKind::Protocol, error.to_string());
            }
            return;
        }
        let Some(args) = payload.get("args").and_then(crate::wire::decode_wire) else {
            session.fail(
                LedgerFailureKind::Protocol,
                "binding arguments must be lossless JSON",
            );
            return;
        };
        session.pending_calls += 1;
        session.pending_bytes += frame.bytes;
        if session.pending_calls > config_u64(self.config.max_pending_calls)
            || session.pending_bytes > config_u64(self.config.max_message_bytes)
        {
            session.fail(
                LedgerFailureKind::Protocol,
                "pending binding calls exceed configured limits",
            );
            return;
        }
        let id = payload
            .get("id")
            .and_then(Value::as_u64)
            .unwrap_or_default();
        let bytes = frame.bytes;
        let sender = faces.tx.clone();
        let session_id = session.id;
        let spawned = std::thread::Builder::new()
            .name("fr-ptc-persistent-binding-call".to_owned())
            .spawn(move || {
                let result = function.map_or_else(
                    || {
                        Err(
                            "binding is unavailable in this evaluation; reacquire the current tool"
                                .to_owned(),
                        )
                    },
                    |function| (function)(id, args),
                );
                let _ignored = sender.send(DriverEvent::BindingReply {
                    evaluation_id: session_id,
                    id,
                    bytes,
                    result,
                });
            });
        if spawned.is_err() {
            session.pending_calls = session.pending_calls.saturating_sub(1);
            session.pending_bytes = session.pending_bytes.saturating_sub(bytes);
            session.fail(
                LedgerFailureKind::Protocol,
                "persistent PTC binding call could not be dispatched",
            );
        }
    }

    /// Assembles the settled evaluation into the run outcome (dsh
    /// `Kernel.run`'s sandbox wrapper).
    fn assemble_outcome(&self, spec: &RunSpec, session: &mut Evaluation) -> RunOutcome {
        let settlement = session.settled.take().unwrap_or(Settlement {
            failure: Some(LedgerFailure {
                kind: LedgerFailureKind::WorkerExit,
                message: "persistent PTC evaluation ended without a settlement".to_owned(),
            }),
            value: None,
            discard: true,
        });
        let output = std::mem::take(&mut session.outputs);
        let outcome: LedgerOutcome = if let Some(failure) = settlement.failure {
            session.ledger.failure(&output, failure)
        } else {
            let measure = settlement
                .value
                .as_ref()
                .and_then(|value| json_value_bytes_up_to(value, u64::MAX));
            session.ledger.success(&output, measure)
        };
        let logs: Vec<String> = outcome
            .output
            .iter()
            .filter_map(|entry| match entry {
                OutputEntry::Text(text) => Some(text.clone()),
                OutputEntry::Image(_) => None,
            })
            .collect();
        let confined = self.lock().confined.clone();
        let mut sandbox = RunSandbox {
            mode: spec.policy.mode.clone(),
            denied: false,
            enforcement: None,
        };
        if let Some(confined) = &confined {
            sandbox.enforcement.clone_from(&confined.enforcement);
            if let Some(error) = &outcome.error {
                let lowered = error.message.to_lowercase();
                sandbox.denied = error.kind != LedgerFailureKind::SandboxUnavailable
                    && confined
                        .denial_signatures
                        .iter()
                        .any(|signature| lowered.contains(&signature.to_lowercase()));
            }
        }
        RunOutcome {
            logs,
            output: outcome.output,
            output_truncated: outcome.output_truncated,
            value: if outcome.error.is_none() {
                settlement.value
            } else {
                None
            },
            error: outcome.error,
            sandbox,
        }
    }
}

/// Sends the run frame for the active evaluation (dsh `dispatch`): the
/// raw TypeScript program, the namespace declarations, and the combined
/// output cap.
fn dispatch(session: &mut Evaluation, faces: &mut ProcessFaces) {
    let frame = json!({
        "type": "run",
        "id": session.id,
        "cwd": session.cwd,
        "data": session.boot,
    });
    if let Err(error) = send_frame(faces.control_write.as_mut(), &frame, &faces.write_queue) {
        session.fail(LedgerFailureKind::Protocol, error.to_string());
    }
}

/// Handles the terminal done payload (dsh `receive`'s done arm): the
/// validated failure record or the lossless completion decode.
fn handle_done(payload: &Value, session: &mut Evaluation) {
    if payload
        .get("outputTruncated")
        .is_some_and(|value| value.as_bool() == Some(true))
    {
        session.output_truncated = true;
        session.ledger.mark_truncated();
    }
    if let Some(error) = payload.get("error") {
        let valid = error
            .as_object()
            .and_then(|object| {
                let message = object.get("message").and_then(Value::as_str)?;
                let kind = object.get("kind").and_then(Value::as_str)?;
                match kind {
                    "exception" => Some((LedgerFailureKind::Exception, message)),
                    "invalid-output" => Some((LedgerFailureKind::InvalidOutput, message)),
                    "output-limit" => Some((LedgerFailureKind::OutputLimit, message)),
                    _ => None,
                }
            })
            .map(|(kind, message)| LedgerFailure {
                kind,
                message: message.to_owned(),
            });
        let Some(failure) = valid else {
            session.fail(
                LedgerFailureKind::Protocol,
                "invalid persistent PTC failure",
            );
            return;
        };
        session.finish(Some(failure), None, false);
        return;
    }
    let Some(raw) = payload.get("value") else {
        session.finish(None, None, false);
        return;
    };
    match crate::wire::decode_wire(raw) {
        Some(value) => session.finish(None, Some(value), false),
        None => session.finish(
            Some(LedgerFailure {
                kind: LedgerFailureKind::InvalidOutput,
                message: "program completion must be lossless JSON".to_owned(),
            }),
            None,
            false,
        ),
    }
}

/// The policy-watch registration one kernel holds (dsh
/// `processes.register`'s unregister closure).
#[derive(Debug, Clone)]
pub struct WatchRegistration {
    watch: Arc<Mutex<WatchState>>,
    id: u64,
}

impl WatchRegistration {
    /// Removes the registration when the kernel stopped without an
    /// invalidation (idempotent; the invalidation path removes it
    /// too).
    pub fn unregister(&self) {
        let mut state = self
            .watch
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.registrations.remove(&self.id);
    }
}

/// The process-invalidation table (dsh `PolicyProcesses`,
/// policy-processes.ts 1:1).
///
/// Kernels registered under a session's mode are released when a
/// `sandbox/mode` durable event lands with a different mode; admission
/// waits for invalidated releases first.
#[derive(Debug, Default)]
pub struct PolicyWatch {
    state: Arc<Mutex<WatchState>>,
}

/// The watch table state.
#[derive(Debug, Default)]
struct WatchState {
    /// The live registrations by id.
    registrations: HashMap<u64, WatchReg>,
    /// The id sequence.
    next_id: u64,
    /// The disposal flag: no new registrations, everything released.
    disposed: bool,
}

/// One registered release (a kernel disposal).
struct WatchReg {
    /// The owning session; `None` never invalidates.
    session: Option<String>,
    /// The mode the registration observed (the standing mode).
    mode: String,
    /// Whether a mode change invalidated this registration.
    invalidated: bool,
    /// The release body, taken when the release thread starts.
    release: Option<Box<dyn FnOnce() + Send>>,
    /// The spawned release thread (joined from `wait` and `dispose`).
    handle: Option<std::thread::JoinHandle<()>>,
}

impl std::fmt::Debug for WatchReg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WatchReg").finish_non_exhaustive()
    }
}

impl PolicyWatch {
    /// Opens an empty watch.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Tracks one process until its owner confirms cleanup (dsh
    /// `register`). A registration without a session never invalidates;
    /// a disposed watch forgets the release immediately.
    pub fn register(
        &self,
        session: Option<&str>,
        mode: &str,
        release: Box<dyn FnOnce() + Send>,
    ) -> WatchRegistration {
        let id = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.next_id += 1;
            let id = state.next_id;
            if session.is_some() && !state.disposed {
                state.registrations.insert(
                    id,
                    WatchReg {
                        session: session.map(str::to_owned),
                        mode: mode.to_owned(),
                        invalidated: false,
                        release: Some(release),
                        handle: None,
                    },
                );
            }
            id
        };
        WatchRegistration {
            watch: Arc::clone(&self.state),
            id,
        }
    }

    /// The `session/event` observation arm (dsh constructor listener):
    /// a `sandbox/mode` payload with a different mode invalidates every
    /// matching registration and starts its release on a helper thread.
    pub fn on_mode_event(&self, session_id: &str, mode: &str) {
        enum Starter {
            Release(Box<dyn FnOnce() + Send>),
            Join(std::thread::JoinHandle<()>),
        }
        let starters: Vec<(u64, Starter)> = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut starters = Vec::new();
            for (id, reg) in &mut state.registrations {
                if reg.session.as_deref() != Some(session_id) || reg.mode == mode || reg.invalidated
                {
                    continue;
                }
                reg.invalidated = true;
                if let Some(release) = reg.release.take() {
                    starters.push((*id, Starter::Release(release)));
                } else if let Some(handle) = reg.handle.take() {
                    starters.push((*id, Starter::Join(handle)));
                }
            }
            drop(state);
            starters
        };
        for (id, starter) in starters {
            match starter {
                Starter::Release(release) => {
                    let spawned = std::thread::Builder::new()
                        .name(format!("fr-ptc-watch-release-{id}"))
                        .spawn(release);
                    let mut state = self
                        .state
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if let (Some(reg), Ok(handle)) = (state.registrations.get_mut(&id), spawned) {
                        reg.handle = Some(handle);
                    }
                }
                Starter::Join(handle) => {
                    let _ = handle.join();
                }
            }
        }
    }

    /// Waits for the invalidated releases of one session before
    /// admitting another program (dsh `wait`).
    pub fn wait(&self, session_id: Option<&str>) {
        loop {
            let handle: Option<std::thread::JoinHandle<()>> = {
                let mut state = self
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let id = state.registrations.iter().find_map(|(id, reg)| {
                    (reg.invalidated
                        && reg.session.as_deref() == session_id
                        && reg.handle.is_some())
                    .then_some(*id)
                });
                let handle = id.and_then(|id| {
                    state
                        .registrations
                        .get_mut(&id)
                        .and_then(|reg| reg.handle.take())
                });
                drop(state);
                handle
            };
            let Some(handle) = handle else {
                return;
            };
            let _ = handle.join();
        }
    }

    /// Releases every registration and waits for the cleanup (dsh
    /// disposal effect).
    pub fn dispose(&self) {
        let sessions: Vec<String> = {
            let state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut seen: Vec<String> = Vec::new();
            for reg in state.registrations.values() {
                if let Some(session) = &reg.session
                    && !seen.contains(session)
                {
                    seen.push(session.clone());
                }
            }
            drop(state);
            seen
        };
        // An impossible mode invalidates every session-bound
        // registration (the dsh `settle([...processes])` arm).
        for session in sessions {
            self.on_mode_event(&session, "\u{0}invalidated");
        }
        loop {
            let handle: Option<std::thread::JoinHandle<()>> = {
                let mut state = self
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let handle = state
                    .registrations
                    .values_mut()
                    .find_map(|reg| reg.handle.take());
                drop(state);
                handle
            };
            let Some(handle) = handle else {
                return;
            };
            let _ = handle.join();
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

/// The stderr tail update, bounded the dsh `slice(-maxOutputBytes)` way
/// on a char boundary.
fn push_stderr(tail: &mut String, text: &str, config: &PtcConfig) {
    tail.push_str(text);
    let max = usize::try_from(config_u64(config.max_output_bytes)).unwrap_or(usize::MAX);
    if tail.len() > max {
        let mut start = tail.len() - max;
        while !tail.is_char_boundary(start) {
            start += 1;
        }
        tail.drain(..start);
    }
}

/// The dsh `Kernel.exitMessage`: `Node process exited (${code}, signal
/// ${signal})` with the bounded stderr tail appended when present.
fn exit_message(outcome: ExitOutcome, stderr_tail: &str) -> String {
    let code = outcome
        .code
        .map_or_else(|| "null".to_owned(), |code| code.to_string());
    let signal = outcome.signal.and_then(signal_name).unwrap_or("null");
    let mut message = format!("Node process exited ({code}, signal {signal})");
    if !stderr_tail.is_empty() {
        message.push_str(": ");
        message.push_str(stderr_tail);
    }
    message
}

/// Terminates the process and drains both output streams under the
/// grace budget (dsh `terminateProcess`); returns whether both streams
/// ended cleanly.
fn stop_faces(faces: &ProcessFaces, ends: &mut StreamEnds) -> bool {
    faces.terminator.terminate();
    let grace = Duration::from_secs_f64(faces.grace_ms.max(0.0) / 1000.0);
    let deadline = Instant::now() + grace;
    while !ends.both_ended() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        match faces.rx.recv_timeout(remaining) {
            Ok(DriverEvent::OutputEnded { stderr, end }) => {
                ends.record(stderr, end.is_ok());
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    ends.drained_clean()
}

/// The wall-timer arm (dsh persistent `setTimeout`): one thread sleeps
/// until the deadline, then sends the Deadline event; dropping the
/// returned sender cancels the wake so no thread outlives the run.
fn arm_wall_timer(
    spec: &RunSpec,
    tx: &std::sync::mpsc::Sender<DriverEvent>,
) -> Option<std::sync::mpsc::Sender<()>> {
    let deadline_ms = spec.timeout_ms?;
    let (cancel_tx, cancel_rx) = std::sync::mpsc::channel::<()>();
    let tx = tx.clone();
    let spawned = std::thread::Builder::new()
        .name("fr-ptc-persistent-wall-timer".to_owned())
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

/// An empty receiver for the take-faces fallback (the session is
/// already settled; the loop never blocks on it).
fn empty_receiver() -> std::sync::mpsc::Receiver<DriverEvent> {
    let (_tx, rx) = std::sync::mpsc::channel();
    rx
}

/// A write sink for the take-faces fallback faces.
struct SinkTransport;

impl ByteTransport for SinkTransport {
    fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
        Ok(0)
    }
    fn write_all(&mut self, _buf: &[u8]) -> std::io::Result<()> {
        Ok(())
    }
}

/// A no-op terminator for the take-faces fallback faces.
struct NoopTerminator;

impl Terminator for NoopTerminator {
    fn terminate(&self) {}
}

mod table;
pub use table::InMemoryExecution;

#[cfg(test)]
mod tests;
