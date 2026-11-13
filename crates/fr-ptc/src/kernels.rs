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
use crate::ledger::{LedgerFailure, LedgerFailureKind, LedgerOutcome, OutputLedger};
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
struct Evaluation {
    /// The evaluation id (the envelope key).
    id: u64,
    /// The wall-clock budget, for the deadline message.
    deadline_ms: Option<f64>,
    /// The combined output ledger with the retained-cleared override.
    ledger: OutputLedger,
    /// The admitted program logs.
    logs: Vec<String>,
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
    fn new(id: u64, spec: &RunSpec, config: &PtcConfig) -> Self {
        let decls: Vec<NamespaceDecl> = spec
            .bindings
            .iter()
            .map(|binding| binding.decl.clone())
            .collect();
        let boot = boot_payload(&spec.program, &decls, config_u64(config.max_output_bytes));
        let cwd = spec.cwd.clone();
        Self {
            id,
            deadline_ms: spec.timeout_ms,
            ledger: OutputLedger::new(
                config_u64(config.max_output_bytes),
                Some(format!(
                    "retained variables were cleared; outer output exceeded {} bytes",
                    config.max_output_bytes
                )),
            ),
            logs: Vec::new(),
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

    /// Admits one program output chunk (dsh persistent `admit`): on
    /// overflow the text is pushed for the limit rebuild and the
    /// evaluation settles output-limit.
    fn admit(&mut self, text: String) {
        if self.settled.is_some() {
            return;
        }
        if !self.ledger.admit(&text, &mut self.logs) {
            self.logs.push(text);
            self.finish(
                Some(LedgerFailure {
                    kind: LedgerFailureKind::OutputLimit,
                    message: "output limit exceeded".to_owned(),
                }),
                None,
                true,
            );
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
        let mut session = match self.prologue(spec) {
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
    fn prologue(&self, spec: &RunSpec) -> Result<Evaluation, Box<Evaluation>> {
        let poison = self.drain_stale_events();
        let mut inner = self.lock();
        if let Some(message) = poison {
            // A stray control frame arrived between evaluations (dsh
            // `receive` without an active evaluation): the kernel
            // stops and the run fails closed with the protocol text.
            let mut session = Evaluation::new(0, spec, &self.config);
            drop(inner);
            session.fail(LedgerFailureKind::Protocol, message);
            self.finish_stop();
            return Err(Box::new(session));
        }
        if inner.phase == Phase::Stopped && inner.exit_outcome.is_none() {
            // Disposed or stopped kernels never evaluate (the table
            // replaces them); this arm guards direct callers.
            let mut session = Evaluation::new(0, spec, &self.config);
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
            let mut session = Evaluation::new(0, spec, &self.config);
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
        let session = Evaluation::new(inner.sequence, spec, &self.config);
        inner.active_cancel = Some(spec.cancel.clone());
        inner.stderr_tail.clear();
        drop(inner);
        if !self.has_process() {
            match self.start_process(spec) {
                Ok(faces) => self.lock().process = Some(faces),
                Err(failure) => {
                    let mut settled = Evaluation::new(0, spec, &self.config);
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
                | DriverEvent::Deadline => {}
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
            let overflow = settlement.is_some_and(|settled| {
                settled
                    .failure
                    .as_ref()
                    .is_some_and(|failure| failure.kind == LedgerFailureKind::OutputLimit)
            });
            let dispose_requested = self.lock().dispose_requested;
            discard || overflow || dispose_requested || ownerless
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
    fn handle(&self, event: DriverEvent, session: &mut Evaluation, faces: &mut ProcessFaces) {
        match event {
            DriverEvent::OutputChunk { stderr, text } => {
                if stderr {
                    {
                        let mut inner = self.lock();
                        push_stderr(&mut inner.stderr_tail, &text, &self.config);
                    }
                }
                session.admit(text);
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
            DriverEvent::BindingReply { id, bytes, result } => {
                Self::handle_reply(id, bytes, result, session, faces);
            }
            DriverEvent::Abort(_reason) => {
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
            }
            DriverEvent::Deadline => {
                let ms = session.deadline_ms.unwrap_or_default();
                session.finish(
                    Some(LedgerFailure {
                        kind: LedgerFailureKind::Timeout,
                        message: format!(
                            "execution deadline reached ({ms}ms); retained variables were cleared"
                        ),
                    }),
                    None,
                    true,
                );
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
        result: Result<Value, String>,
        session: &mut Evaluation,
        faces: &mut ProcessFaces,
    ) {
        session.pending_calls = session.pending_calls.saturating_sub(1);
        session.pending_bytes = session.pending_bytes.saturating_sub(bytes);
        if session.settled.is_some() {
            return;
        }
        let reply = match result {
            Ok(value) => crate::wire::encode_wire(&value).map_or_else(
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
            Err(message) => {
                json!({ "type": "reply", "id": id, "ok": false, "message": message })
            }
        };
        if let Err(error) = send_frame(faces.control_write.as_mut(), &reply, &faces.write_queue) {
            session.fail(LedgerFailureKind::Protocol, error.to_string());
        }
    }

    /// Handles one control frame (dsh `receive`, persistent.ts lines
    /// 222-279): the ready handshake once, then the `{id, payload}`
    /// envelope of the active evaluation.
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
                inner.ready = true;
                true
            }
        };
        if became_ready {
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
                Some(text) => session.admit(text.to_owned()),
                None => session.fail(LedgerFailureKind::Protocol, "invalid persistent PTC log"),
            },
            "output-limit" => session.finish(
                Some(LedgerFailure {
                    kind: LedgerFailureKind::OutputLimit,
                    message: "output limit exceeded".to_owned(),
                }),
                None,
                true,
            ),
            "done" => handle_done(payload, session),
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
    fn handle_call(
        &self,
        frame: &Frame,
        payload: &Value,
        session: &mut Evaluation,
        faces: &ProcessFaces,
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
                let _ignored = sender.send(DriverEvent::BindingReply { id, bytes, result });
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
        let logs = std::mem::take(&mut session.logs);
        let outcome: LedgerOutcome = if let Some(failure) = settlement.failure {
            if failure.kind == LedgerFailureKind::OutputLimit {
                session.ledger.limit(&logs)
            } else {
                session.ledger.failure(logs, failure)
            }
        } else {
            let measure = settlement
                .value
                .as_ref()
                .and_then(|value| json_value_bytes_up_to(value, u64::MAX));
            session.ledger.success(logs, measure)
        };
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
            logs: outcome.logs,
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
        let discard = failure.kind == LedgerFailureKind::OutputLimit;
        session.finish(Some(failure), None, discard);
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

/// The per-session retained kernel table (dsh `InMemoryExecution`,
/// persistent.ts lines 283-375).
pub struct InMemoryExecution {
    config: PtcConfig,
    seams: Arc<dyn ExecSeams>,
    watch: Arc<PolicyWatch>,
    inner: Mutex<TableInner>,
}

impl std::fmt::Debug for InMemoryExecution {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InMemoryExecution").finish_non_exhaustive()
    }
}

/// The table state.
#[derive(Debug, Default)]
struct TableInner {
    /// The retained kernels by owner id.
    owners: HashMap<String, Arc<Kernel>>,
    /// Every live kernel (owner-bound and in-flight ownerless).
    kernels: Vec<Arc<Kernel>>,
    /// The disposal flag: no new runs, everything disposed.
    disposed: bool,
}

impl InMemoryExecution {
    /// Opens one empty table.
    #[must_use]
    pub fn new(config: PtcConfig, seams: Arc<dyn ExecSeams>, watch: Arc<PolicyWatch>) -> Self {
        Self {
            config,
            seams,
            watch,
            inner: Mutex::new(TableInner::default()),
        }
    }

    /// The policy watch (the bridge's per-call prologue waits on it).
    #[must_use]
    pub fn watch(&self) -> Arc<PolicyWatch> {
        Arc::clone(&self.watch)
    }

    /// Evaluates one resolved program, retaining state per owner (dsh
    /// `InMemoryExecution.run` plus the fr M1 agent-liveness release).
    ///
    /// # Errors
    ///
    /// The persistent refusal family: disposal, unresolved inputs, the
    /// release-before-policy-switch rule, and the single-concurrency
    /// gate.
    pub fn run(
        &self,
        spec: &RunSpec,
        owner: Option<&str>,
        agent_live: Option<&dyn Fn(&str) -> bool>,
    ) -> Result<RunOutcome, PersistentRunError> {
        {
            let disposed = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .disposed;
            if disposed {
                return Err(PersistentRunError::RunAfterDisposal);
            }
        }
        if !spec.cwd.is_absolute()
            || spec
                .timeout_ms
                .is_some_and(|timeout| !crate::config::is_safe_integer(timeout) || timeout <= 0.0)
        {
            return Err(PersistentRunError::UnresolvedInputs);
        }
        let mut kernel: Option<Arc<Kernel>> = owner.and_then(|owner| {
            self.inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .owners
                .get(owner)
                .cloned()
        });
        if let Some(kernel) = &kernel {
            kernel.assert_idle()?;
            if !kernel.is_closed() && !kernel.policy_matches(&spec.policy) {
                return Err(PersistentRunError::ReleaseBeforeSwitch);
            }
        }
        // The M1 agent-disposal equivalent: no event exists, so
        // admission checks liveness lazily and releases dead owners.
        if let Some(agent) = owner.filter(|_| kernel.is_some())
            && let Some(live) = agent_live
            && !live(agent)
        {
            self.release(agent);
            kernel = None;
        }
        let kernel = match kernel {
            Some(kernel) if !kernel.is_closed() => kernel,
            _ => {
                let kernel = Arc::new(Kernel::new(
                    self.config.clone(),
                    spec.policy.clone(),
                    Arc::clone(&self.seams),
                ));
                let registration = {
                    let kernel = Arc::clone(&kernel);
                    self.watch.register(
                        spec.policy.session_id.as_deref(),
                        &spec.policy.mode,
                        Box::new(move || kernel.dispose()),
                    )
                };
                kernel.attach_registration(registration);
                let mut inner = self
                    .inner
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some(owner) = owner {
                    inner.owners.insert(owner.to_owned(), Arc::clone(&kernel));
                }
                inner.kernels.push(Arc::clone(&kernel));
                kernel
            }
        };
        let outcome = kernel.run(spec, owner.is_none());
        if owner.is_none() {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            inner.kernels.retain(|live| !Arc::ptr_eq(live, &kernel));
        }
        Ok(outcome)
    }

    /// The owner's kernel, when one is retained (test inspection).
    #[cfg(test)]
    fn kernel_of(&self, owner: &str) -> Option<Arc<Kernel>> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .owners
            .get(owner)
            .cloned()
    }

    /// Releases one owner's retained process and awaits its cleanup
    /// (dsh `InMemoryExecution.release`).
    pub fn release(&self, owner: &str) {
        let kernel = {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            inner.owners.remove(owner)
        };
        if let Some(kernel) = kernel {
            kernel.dispose();
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            inner.kernels.retain(|live| !Arc::ptr_eq(live, &kernel));
        }
    }

    /// Disposes every retained kernel and refuses future runs (dsh
    /// `InMemoryExecution`'s disposal effect).
    pub fn dispose(&self) {
        let kernels: Vec<Arc<Kernel>> = {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            inner.disposed = true;
            inner.owners.clear();
            std::mem::take(&mut inner.kernels)
        };
        for kernel in kernels {
            kernel.dispose();
        }
        self.watch.dispose();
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{ChildDouble, HostHalves, ScriptedExit, ScriptedReader, ScriptedSeams};
    use serde_json::json;
    use std::collections::BTreeMap;

    /// One connected scripted child with immediately-clean streams and
    /// an exit on termination.
    fn scripted_child() -> (ChildDouble, HostHalves) {
        ChildDouble::new(
            ScriptedReader::eof(),
            ScriptedReader::eof(),
            ScriptedExit::on_terminate(Some(0)),
        )
    }

    /// The standing policy under one session.
    fn policy(mode: &str) -> PolicyRequest {
        PolicyRequest {
            mode: mode.to_owned(),
            workspace_root: "/ws".to_owned(),
            session_id: Some("s1".to_owned()),
        }
    }

    /// One resolved run spec over the given policy.
    fn run_spec(mode: &str, timeout_ms: Option<f64>) -> RunSpec {
        RunSpec {
            program: "return 1".to_owned(),
            bindings: Vec::new(),
            cwd: std::path::PathBuf::from("/ws"),
            timeout_ms,
            policy: policy(mode),
            cancel: Cancellation::new(),
        }
    }

    /// The happy-path table over one queued child.
    fn table(halves: HostHalves) -> (InMemoryExecution, Arc<ScriptedSeams>) {
        let seams = ScriptedSeams::with_child(halves);
        (
            InMemoryExecution::new(
                PtcConfig::default(),
                dyn_seams(&seams),
                Arc::new(PolicyWatch::new()),
            ),
            seams,
        )
    }

    /// The trait-object seams for the table construction (the
    /// concrete clone is pinned first so the unsize coercion applies
    /// at the return, where inference cannot unify the target).
    fn dyn_seams(seams: &Arc<ScriptedSeams>) -> Arc<dyn ExecSeams> {
        let concrete: Arc<ScriptedSeams> = Arc::clone(seams);
        concrete
    }

    /// Reads the run frame and asserts the envelope dispatch protocol.
    fn expect_run_frame(child: &ChildDouble, id: u64) -> Value {
        let frame = child.recv();
        assert_eq!(frame["type"], json!("run"), "the run frame: {frame}");
        assert_eq!(frame["id"], json!(id), "the evaluation id: {frame}");
        frame
    }

    /// Sends the ready handshake.
    fn ready(child: &ChildDouble) {
        child.send(&json!({ "type": "ready" }));
    }

    /// Sends one done envelope for the evaluation.
    fn done(child: &ChildDouble, id: u64, tokens: &Value) {
        child.send(&json!({ "id": id, "payload": { "type": "done", "value": tokens } }));
    }

    #[test]
    fn release_before_policy_switch() {
        // First run retains the process under the standing policy.
        let (child, halves) = scripted_child();
        let (table, seams) = table(halves);
        let table = Arc::new(table);
        ready(&child);
        done(&child, 1, &json!(["first"]));
        let first = table
            .run(&run_spec("workspace-write", None), Some("agent-1"), None)
            .expect("the first run");
        assert!(first.error.is_none(), "clean run: {first:?}");
        expect_run_frame(&child, 1);
        assert_eq!(seams.spawn_calls().len(), 1, "one process spawned");

        // While the process lives, a second concurrent run for the same
        // owner is refused (the first evaluation is parked on a silent
        // child riding the retained process).
        let parked_spec = run_spec("workspace-write", None);
        let parked_table = Arc::clone(&table);
        let parked = std::thread::Builder::new()
            .name("fr-ptc-parked-run".to_owned())
            .spawn(move || parked_table.run(&parked_spec, Some("agent-1"), None))
            .expect("the parked run spawns");
        expect_run_frame(&child, 2);
        let second = table
            .run(&run_spec("workspace-write", None), Some("agent-1"), None)
            .expect_err("the concurrent run refuses");
        assert_eq!(second, PersistentRunError::ConcurrentRuns);
        done(&child, 2, &json!(["parked"]));
        let parked_outcome = parked.join().expect("the parked run joins");
        let parked_outcome = parked_outcome.expect("the parked outcome");
        assert!(
            parked_outcome.error.is_none(),
            "parked run settles cleanly: {parked_outcome:?}"
        );

        // A different policy for the live owner refuses verbatim until
        // the environment is released.
        let switch = table
            .run(&run_spec("danger-full-access", None), Some("agent-1"), None)
            .expect_err("the policy switch refuses");
        assert_eq!(switch, PersistentRunError::ReleaseBeforeSwitch);

        // After the release the new policy starts a fresh process.
        table.release("agent-1");
        let (child_three, halves_three) = scripted_child();
        seams.queue_child(halves_three);
        ready(&child_three);
        done(&child_three, 1, &json!(["third"]));
        let third = table
            .run(&run_spec("danger-full-access", None), Some("agent-1"), None)
            .expect("the post-release run");
        assert!(third.error.is_none(), "clean run: {third:?}");
        assert_eq!(
            seams.spawn_calls().len(),
            2,
            "the release frees the process"
        );
        table.dispose();
    }
    #[test]
    fn retained_process_serves_sequential_evaluations() {
        let (child, halves) = scripted_child();
        let (table, seams) = table(halves);
        let table = Arc::new(table);
        // The pipe buffers the first exchange: the ready handshake and
        // the first done envelope precede the run.
        ready(&child);
        done(&child, 1, &json!(["one"]));
        let first = table
            .run(&run_spec("workspace-write", None), Some("agent-1"), None)
            .expect("the first run");
        assert!(first.error.is_none(), "clean run: {first:?}");
        let frame = expect_run_frame(&child, 1);
        assert_eq!(frame["data"]["code"], json!("return 1"));
        // The second evaluation answers its own run frame: a scripted
        // envelope may only cross after the dispatch (a done frame
        // arriving while idle is the dsh protocol violation the drain
        // poisons).
        let second_spec = run_spec("workspace-write", None);
        let thread_table = Arc::clone(&table);
        let second_worker = std::thread::Builder::new()
            .name("fr-ptc-second-run".to_owned())
            .spawn(move || thread_table.run(&second_spec, Some("agent-1"), None))
            .expect("the second run spawns");
        expect_run_frame(&child, 2);
        done(&child, 2, &json!(["two"]));
        let second = second_worker.join().expect("the second run joins");
        let second = second.expect("the second outcome");
        assert!(second.error.is_none(), "clean run: {second:?}");
        assert_eq!(second.value, Some(json!("two")));
        assert_eq!(
            seams.spawn_calls().len(),
            1,
            "no respawn between evaluations"
        );
        table.dispose();
    }
    #[test]
    fn retained_cleared_after_worker_exit() {
        let (child, halves) = scripted_child();
        let exit = Arc::clone(&halves.exit);
        let (table, seams) = table(halves);
        let table = Arc::new(table);
        ready(&child);
        done(&child, 1, &json!(["kept"]));
        let first = table
            .run(&run_spec("workspace-write", None), Some("agent-1"), None)
            .expect("the first run");
        assert!(first.error.is_none(), "clean run: {first:?}");
        expect_run_frame(&child, 1);
        drop(first);

        // The process dies around the next admission: whether the exit
        // observation arms the pre-arm or settles the in-flight
        // evaluation, the verbatim outcome is identical.
        exit.observe_terminated();
        let second = table
            .run(&run_spec("workspace-write", None), Some("agent-1"), None)
            .expect("the post-exit run settles");
        let error = second.error.expect("the retained-cleared outcome");
        assert_eq!(error.kind, LedgerFailureKind::WorkerExit);
        assert_eq!(
            error.message,
            "Node process exited (0, signal null); retained variables were cleared"
        );
        assert_eq!(seams.spawn_calls().len(), 1, "the pre-arm never respawns");
        table.dispose();
    }
    #[test]
    fn timeout_discards_the_retained_environment() {
        let config = PtcConfig {
            timeout_ms: 50.0,
            grace_ms: 200.0,
            ..PtcConfig::default()
        };
        let (child, halves) = scripted_child();
        let seams = ScriptedSeams::with_child(halves);
        let table = Arc::new(InMemoryExecution::new(
            config,
            dyn_seams(&seams),
            Arc::new(PolicyWatch::new()),
        ));
        // Only the ready handshake is scripted: the deadline arms the
        // timeout while the child stays silent.
        ready(&child);
        let run = run_spec("workspace-write", Some(50.0));
        let thread_table = Arc::clone(&table);
        let worker = std::thread::Builder::new()
            .name("fr-ptc-timeout-run".to_owned())
            .spawn(move || thread_table.run(&run, Some("agent-1"), None))
            .expect("the run spawns");
        expect_run_frame(&child, 1);
        let outcome = worker.join().expect("the timed-out run joins");
        let outcome = outcome.expect("the outcome");
        let error = outcome.error.expect("the timeout outcome");
        assert_eq!(error.kind, LedgerFailureKind::Timeout);
        assert_eq!(
            error.message,
            "execution deadline reached (50ms); retained variables were cleared"
        );
        // The discard stopped the process: the next run respawns.
        let (child_two, halves_two) = scripted_child();
        seams.queue_child(halves_two);
        ready(&child_two);
        done(&child_two, 1, &json!(["again"]));
        let again = table
            .run(&run_spec("workspace-write", None), Some("agent-1"), None)
            .expect("the post-timeout run");
        assert!(again.error.is_none(), "clean run: {again:?}");
        expect_run_frame(&child_two, 1);
        assert_eq!(seams.spawn_calls().len(), 2, "the discard respawns");
        table.dispose();
    }
    #[test]
    fn dispose_during_evaluation_settles_verbatim() {
        let (child, halves) = scripted_child();
        let (table, _seams) = table(halves);
        let table = Arc::new(table);
        ready(&child);
        let run = run_spec("workspace-write", None);
        let thread_table = Arc::clone(&table);
        let worker = std::thread::Builder::new()
            .name("fr-ptc-dispose-run".to_owned())
            .spawn(move || thread_table.run(&run, Some("agent-1"), None))
            .expect("the run spawns");
        expect_run_frame(&child, 1);
        let kernel = table.kernel_of("agent-1").expect("the retained kernel");
        kernel.dispose();
        let outcome = worker.join().expect("the disposed run joins");
        let outcome = outcome.expect("the outcome");
        let error = outcome.error.expect("the dispose outcome");
        assert_eq!(error.kind, LedgerFailureKind::Abort);
        assert_eq!(
            error.message,
            "PTC environment disposed; retained variables were cleared"
        );
        assert!(kernel.is_closed());
        table.dispose();
    }

    #[test]
    fn ownerless_runs_stop_the_process() {
        let (child, halves) = scripted_child();
        let (table, seams) = table(halves);
        let table = Arc::new(table);
        ready(&child);
        done(&child, 1, &json!(["one"]));
        let first = table
            .run(&run_spec("workspace-write", None), None, None)
            .expect("the first ownerless run");
        assert!(first.error.is_none(), "clean run: {first:?}");
        expect_run_frame(&child, 1);
        let (child_two, halves_two) = scripted_child();
        seams.queue_child(halves_two);
        ready(&child_two);
        done(&child_two, 1, &json!(["two"]));
        let second = table
            .run(&run_spec("workspace-write", None), None, None)
            .expect("the second ownerless run");
        assert!(second.error.is_none(), "clean run: {second:?}");
        expect_run_frame(&child_two, 1);
        assert_eq!(seams.spawn_calls().len(), 2, "each one-shot run respawns");
        table.dispose();
    }
    #[test]
    fn output_limit_rebuilds_the_retained_message() {
        let config = PtcConfig {
            max_output_bytes: 1024.0,
            ..PtcConfig::default()
        };
        let (child, halves) = scripted_child();
        let seams = ScriptedSeams::with_child(halves);
        let table = Arc::new(InMemoryExecution::new(
            config,
            dyn_seams(&seams),
            Arc::new(PolicyWatch::new()),
        ));
        ready(&child);
        let run = run_spec("workspace-write", None);
        let thread_table = Arc::clone(&table);
        let worker = std::thread::Builder::new()
            .name("fr-ptc-output-limit-run".to_owned())
            .spawn(move || thread_table.run(&run, Some("agent-1"), None))
            .expect("the run spawns");
        expect_run_frame(&child, 1);
        child.send(&json!({ "id": 1, "payload": { "type": "log", "text": "x".repeat(2000) } }));
        let outcome = worker.join().expect("the run joins");
        let outcome = outcome.expect("the outcome");
        let error = outcome.error.expect("the output-limit outcome");
        assert_eq!(error.kind, LedgerFailureKind::OutputLimit);
        // The cap fits the full override diagnostic with a fitting log
        // prefix, exactly the dsh limit() accounting.
        assert_eq!(
            error.message,
            "retained variables were cleared; outer output exceeded 1024 bytes"
        );
        table.dispose();
    }

    #[test]
    fn undeclared_binding_replies_and_continues() {
        let (child, halves) = scripted_child();
        let (table, _seams) = table(halves);
        let table = Arc::new(table);
        ready(&child);
        let binding = BindingNamespace {
            decl: NamespaceDecl {
                global: "tools".to_owned(),
                names: vec!["echo".to_owned()],
                error_class: None,
            },
            functions: BTreeMap::from([(
                "echo".to_owned(),
                Arc::new(|_id, args| Ok::<Value, String>(args)) as crate::runtime::BindingFn,
            )]),
        };
        let mut spec = run_spec("workspace-write", None);
        spec.bindings = vec![binding];
        let run = spec;
        let thread_table = Arc::clone(&table);
        let worker = std::thread::Builder::new()
            .name("fr-ptc-binding-run".to_owned())
            .spawn(move || thread_table.run(&run, Some("agent-1"), None))
            .expect("the run spawns");
        expect_run_frame(&child, 1);
        child.send(&json!({
            "id": 1,
            "payload": { "type": "call", "id": 1, "global": "tools", "name": "ghost", "args": [1] },
        }));
        let reply = child.recv();
        assert_eq!(reply["type"], json!("reply"));
        assert_eq!(reply["id"], json!(1));
        assert_eq!(reply["ok"], json!(false));
        assert_eq!(
            reply["message"],
            json!("binding is unavailable in this evaluation; reacquire the current tool")
        );
        done(&child, 1, &json!(["settled"]));
        let outcome = worker.join().expect("the run joins");
        let outcome = outcome.expect("the outcome");
        assert!(
            outcome.error.is_none(),
            "the program continues: {outcome:?}"
        );
        assert_eq!(outcome.value, Some(json!("settled")));
        table.dispose();
    }

    #[test]
    fn run_after_disposal_refuses_verbatim() {
        let (_child, halves) = scripted_child();
        let (table, _seams) = table(halves);
        let table = Arc::new(table);
        table.dispose();
        let refused = table
            .run(&run_spec("workspace-write", None), Some("agent-1"), None)
            .expect_err("the disposed table refuses");
        assert_eq!(refused, PersistentRunError::RunAfterDisposal);
    }

    #[test]
    fn policy_watch_releases_on_mode_change() {
        let (child, halves) = scripted_child();
        let (table, seams) = table(halves);
        let table = Arc::new(table);
        ready(&child);
        done(&child, 1, &json!(["kept"]));
        let first = table
            .run(&run_spec("workspace-write", None), Some("agent-1"), None)
            .expect("the first run");
        assert!(first.error.is_none(), "clean run: {first:?}");
        expect_run_frame(&child, 1);
        drop(first);
        let kernel = table.kernel_of("agent-1").expect("the retained kernel");
        let watch = table.watch();
        watch.on_mode_event("s1", "danger-full-access");
        watch.wait(Some("s1"));
        assert!(kernel.is_closed(), "the invalidation disposed the kernel");
        let (child_two, halves_two) = scripted_child();
        seams.queue_child(halves_two);
        ready(&child_two);
        done(&child_two, 1, &json!(["fresh"]));
        let second = table
            .run(&run_spec("workspace-write", None), Some("agent-1"), None)
            .expect("the post-invalidation run");
        assert!(second.error.is_none(), "clean run: {second:?}");
        expect_run_frame(&child_two, 1);
        assert_eq!(seams.spawn_calls().len(), 2, "the invalidation respawns");
        table.dispose();
    }
    #[test]
    fn resolve_persistent_verbatim_messages() {
        let config = PtcConfig::default();
        let refused = resolve_persistent(
            "return 1".to_owned(),
            Vec::new(),
            Some(std::path::PathBuf::from("relative/dir")),
            None,
            policy("workspace-write"),
            Cancellation::new(),
            &config,
        )
        .expect_err("the relative cwd refuses");
        assert_eq!(refused, "persistent PTC: cwd must be absolute");

        let clamp = resolve_persistent(
            "return 1".to_owned(),
            Vec::new(),
            None,
            Some(700_000.0),
            policy("workspace-write"),
            Cancellation::new(),
            &config,
        )
        .expect("the clamped deadline resolves");
        assert_eq!(
            clamp.timeout_ms,
            Some(600_000.0),
            "the hint clamps to the maximum"
        );
    }

    #[test]
    fn stray_frame_between_evaluations_fails_closed() {
        let (child, halves) = scripted_child();
        let (table, seams) = table(halves);
        let table = Arc::new(table);
        ready(&child);
        done(&child, 1, &json!(["kept"]));
        let first = table
            .run(&run_spec("workspace-write", None), Some("agent-1"), None)
            .expect("the first run");
        assert!(first.error.is_none(), "clean run: {first:?}");
        expect_run_frame(&child, 1);
        drop(first);
        // A protocol-violating stray envelope arrives while no
        // evaluation runs: the next admission fails closed and the
        // retained environment is discarded. Which dsh-verbatim text
        // fires is an ordering fact (the pump may deliver the stray
        // before the drain runs or after the next dispatch); both arms
        // settle protocol with the retained-cleared suffix.
        child.send(&json!({ "id": 99, "payload": { "type": "log", "text": "late" } }));
        let second = table
            .run(&run_spec("workspace-write", None), Some("agent-1"), None)
            .expect("the poisoned run settles");
        let error = second.error.expect("the protocol outcome");
        assert_eq!(error.kind, LedgerFailureKind::Protocol);
        assert!(
            error.message.contains("active PTC evaluation"),
            "the dsh verbatim family: {error:?}"
        );
        assert!(
            error.message.ends_with("; retained variables were cleared"),
            "the retained-cleared suffix: {error:?}"
        );
        // The poison discarded the environment: the next run respawns.
        let (child_two, halves_two) = scripted_child();
        seams.queue_child(halves_two);
        ready(&child_two);
        done(&child_two, 1, &json!(["fresh"]));
        let third = table
            .run(&run_spec("workspace-write", None), Some("agent-1"), None)
            .expect("the post-poison run");
        assert!(third.error.is_none(), "clean run: {third:?}");
        assert_eq!(seams.spawn_calls().len(), 2, "the poison respawns");
        table.dispose();
    }
}
