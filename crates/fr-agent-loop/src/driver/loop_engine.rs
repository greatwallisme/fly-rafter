use super::{
    AdmissionInputs, AgentOptions, AttemptEnd, DriverDeps, DriverError, EVENT_PRE_STEP, EnterStep,
    InboxMutateAction, InstructionsBridge, LlmFace, PreparedCall, PreparedStep, RequestBuild,
    RetryRuling, SessionReads, SkillPreStep, StepEndReason, SystemPromptFace, ToolsFace,
    assistant_message, developer_message, is_runtime_context_message, is_user_message, llm_error,
    request_proposal, rewrite_content, to_wire_config, tool_call_views, turn_failure,
};
use crate::agent_events::AgentEvents;
use crate::agent_events::AssistantStreamPayload;
use crate::agent_events::ErrorPayload;
use crate::agent_events::PreStepDecision;
use crate::agent_events::PreStepEventPayload;
use crate::agent_events::PreStepPayload;
use crate::agent_events::RequestPayload;
use crate::assistant_stream::AssistantStreamAttempt;
use crate::assistant_stream::FrameSink;
use crate::assistant_stream::RevisionAllocator;
use crate::assistant_stream::SettlementType;
use crate::inbox::InboxTarget;
use crate::loop_inbox::LoopInbox;
use crate::outbound::WATERFALL_MODE;
use crate::phase::AbortLatch;
use crate::phase::Phase;
use crate::phase::PhaseMachine;
use crate::plugin_shell::InboundCommand;
use crate::plugin_shell::SessionMailbox;
use crate::runtime_context::RuntimeContextProjection;
use crate::runtime_context::SystemPromptDecisionInput;
use crate::runtime_context::project_system_prompt;
use crate::session_client::SessionClient;
use crate::turn_boundary::fold_turn_boundary;
use fr_llm::adapter::GenerateOptions;
use fr_llm::adapter::LlmCallConfig;
use fr_llm::adapter::RequestMessage;
use fr_session::repair::ToolCallRecovery;
use fr_session::session::canonical_header;
use fr_wire::ContentBlock;
use fr_wire::KnownContentBlock;
use fr_wire::RawObject;
use fr_wire::SessionSeq;
use fr_wire::TrueOnly;
use fr_wire::call_config::CallControls;
use fr_wire::call_config::FinishReason;
use fr_wire::call_config::FinishReasonKind;
use fr_wire::call_config::SystemPromptUpdate;
use fr_wire::call_config::ToolSchema;
use fr_wire::event::AppendOp;
use fr_wire::event::AssistantAttemptData;
use fr_wire::event::AssistantMessageData;
use fr_wire::event::CancelCause;
use fr_wire::event::DeveloperMessageData;
use fr_wire::event::EpochHeader;
use fr_wire::event::RequestContextData;
use fr_wire::event::RequestHeaderData;
use fr_wire::event::RequestHeaderReason;
use fr_wire::event::SurfaceOp;
use fr_wire::event::SystemMessageData;
use fr_wire::event::TurnEndReasonKind;
use fr_wire::event::event_type;
use fr_wire::ids::MessageId;
use fr_wire::ids::SessionId;
use fr_wire::message::Message;
use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

/// The one-session loop driver. Construct through [`LoopDriver::new`]
/// (which restores the durable state), then hand it to a thread running
/// [`LoopDriver::run`].
pub struct LoopDriver {
    pub(super) session_id: SessionId,
    pub(super) options: AgentOptions,
    pub(super) mailbox: Arc<SessionMailbox>,
    pub(super) machine: PhaseMachine,
    pub(super) events: Arc<AgentEvents>,
    pub(super) client: SessionClient,
    pub(super) inbox: LoopInbox,
    pub(super) runtime_context: RuntimeContextProjection,
    pub(super) reads: Box<dyn SessionReads>,
    pub(super) prompt: Box<dyn SystemPromptFace>,
    pub(super) llm: Box<dyn LlmFace>,
    pub(super) tools: Box<dyn ToolsFace>,
    pub(super) instructions: Option<Box<dyn InstructionsBridge>>,
    /// The skills pre-step bridge (the `'skills'` service seam; absent
    /// = the transform is not wired).
    pub(super) skills: Option<Box<dyn SkillPreStep>>,
    /// Paths the fs tools touched since the last compose (dsh
    /// `executionTouches` collapsed into the pre-step call; the
    /// asynchronous projection tail is a structural absence under the
    /// single-threaded loop — the next pre-step recomposes over the same
    /// paths either way).
    pub(super) touched_paths: Vec<String>,
    pub(super) clock: Box<dyn Fn() -> i64 + Send>,
    pub(super) next_id: Box<dyn Fn() -> MessageId + Send>,
    pub(super) max_parallel_tool_calls: Box<dyn Fn() -> usize + Send>,
    pub(super) emit_user_admitted: Box<dyn Fn(&str) + Send>,
    pub(super) request_header_logged: bool,
    pub(super) request_surface_generation: u64,
    pub(super) assistant_attempt_counter: u64,
    pub(super) assistant_stream_revision: Arc<AtomicU64>,
    /// The session's log seq at the last committed append (the Q4B
    /// `agent/error` `seq` fact: the consumer's `atOffset` at the failure
    /// moment; restored from the log tail, advanced by every commit).
    pub(super) last_seq: u64,
    /// The step-scoped tool recovery (dsh registers a `session/event`
    /// observer around each step; the driver observes its own committed
    /// appends at the same boundary).
    pub(super) step_recovery: Option<ToolCallRecovery>,
    /// Whether a woken driver must run its kick (the in-thread stand-in
    /// for dsh `wakeDriver`'s async spawn).
    pub(super) kick_pending: bool,
    /// The current attempt's model route (set per request in `step`;
    /// the tool executions stamp it so wire consumers like the MCP
    /// image-admission gate can resolve the route, the dsh
    /// request-header config twin).
    pub(super) current_route: Option<fr_tools::types::ToolRoute>,
}

impl fmt::Debug for LoopDriver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The injected seams are not debug-printable; the identity and
        // request faces carry the useful state.
        f.debug_struct("LoopDriver")
            .field("session_id", &self.session_id)
            .field("options", &self.options)
            .field("machine", &self.machine)
            .field("request_header_logged", &self.request_header_logged)
            .field(
                "request_surface_generation",
                &self.request_surface_generation,
            )
            .field("assistant_attempt_counter", &self.assistant_attempt_counter)
            .field("kick_pending", &self.kick_pending)
            .finish_non_exhaustive()
    }
}

impl LoopDriver {
    /// Restores the driver over the session's committed log: turn
    /// boundary, inbox, and runtime-context retention all fold from the
    /// same events the live mutations write.
    ///
    /// # Errors
    ///
    /// Returns the first restore fold failure.
    pub fn new(
        session_id: &str,
        options: AgentOptions,
        mailbox: Arc<SessionMailbox>,
        events: Arc<AgentEvents>,
        mut deps: DriverDeps,
    ) -> Result<Self, DriverError> {
        let view = deps.reads.restore().map_err(DriverError::Session)?;
        let mut boundary = crate::turn_boundary::init();
        for event in &view.events {
            boundary = fold_turn_boundary(boundary, event);
        }
        let session_id = SessionId::new(session_id.to_owned());
        // Publish the declared route (the dsh `agent.options` face; the
        // query route fields are the summarizer's third target fallback)
        // and seed the live-update cell the M3 ACP `SET_OPTIONS` face
        // mutates.
        mailbox.set_route(options.provider.clone(), options.model.clone());
        mailbox.set_declared_options(options.clone());
        let client = SessionClient::new(mailbox.outbound(), session_id.as_str());
        let mut inbox = LoopInbox::restored(client.clone(), Arc::clone(&events), &view.events)?;
        inbox.set_pending_sink(mailbox.pending_inbox_handle());
        let runtime_context =
            RuntimeContextProjection::restore(view.events.iter().rev(), &view.surface);
        let request_surface_generation = deps
            .reads
            .surface_generation()
            .map_err(DriverError::Session)?;
        let last_seq = view.events.last().map_or(0, |event| event.seq.get());
        let machine = PhaseMachine::new(
            session_id.as_str(),
            Phase::Idle {
                last_turn: boundary.last_turn,
            },
            Arc::clone(&events),
            mailbox.status_cell(),
        );
        let DriverDeps {
            reads,
            prompt,
            llm,
            tools,
            instructions,
            skills,
            clock,
            next_id,
            max_parallel_tool_calls,
            emit_user_admitted,
        } = deps;
        // The config contract (`dsh maxParallelToolCalls` zod `min(1)`,
        // agent-loop/src/index.ts:346) holds at construction too: reject
        // a zero cap loudly here, where the assembling face can map it,
        // instead of discovering it as a silent no-progress group later.
        if (max_parallel_tool_calls)() == 0 {
            return Err(DriverError::Text(
                "max-parallel-tool-calls must be at least 1".to_owned(),
            ));
        }
        Ok(Self {
            session_id,
            options,
            mailbox,
            machine,
            events,
            client,
            inbox,
            runtime_context,
            reads,
            prompt,
            llm,
            tools,
            instructions,
            skills,
            touched_paths: Vec::new(),
            clock,
            next_id,
            max_parallel_tool_calls,
            emit_user_admitted,
            request_header_logged: false,
            request_surface_generation,
            assistant_attempt_counter: 0,
            assistant_stream_revision: Arc::new(AtomicU64::new(0)),
            last_seq,
            step_recovery: None,
            kick_pending: false,
            current_route: None,
        })
    }
    /// The drive loop (the thread body): park, apply queued commands,
    /// and run woken kicks until shutdown. A kick's convergence can
    /// re-request a wake, so the inner loop drains the flag before
    /// parking again.
    ///
    /// # Panics
    ///
    /// Panics if a mailbox lock is poisoned (a holder panicked).
    pub fn run(&mut self) {
        loop {
            self.events.flush_stream_mirror();
            self.mailbox.wait_idle();
            if self.mailbox.is_shutdown() {
                return;
            }
            // An idle driver consumes no notifications; absorbing the
            // wake here keeps the next step's first park honest (Q84-B2
            // loss is harmless).
            self.mailbox.absorb_wake();
            self.sync_window();
            self.apply_commands();
            while self.kick_pending {
                self.kick_pending = false;
                self.kick();
                if self.mailbox.is_shutdown() {
                    return;
                }
            }
        }
    }
    /// Runs one structured job under the maintenance phase (dsh
    /// `runMaintenance`): new steps refuse while it runs, and a wake
    /// latched during the job replays once it converges. The job runs on
    /// the driver's own thread, so a cancel queued mid-job lands at its
    /// completion — the dsh synchronous signal face is structurally gone
    /// (Q79-A) and the latch the job observes stays live for future
    /// arms.
    ///
    /// # Errors
    ///
    /// Returns the job's failure, or the active-work rejection when the
    /// loop is not idle.
    ///
    /// # Panics
    ///
    /// Panics if the mailbox lock is poisoned (a holder panicked).
    pub fn run_maintenance<T>(
        &mut self,
        job: impl FnOnce(&AbortLatch) -> Result<T, DriverError>,
    ) -> Result<T, DriverError> {
        if !matches!(self.machine.phase(), Phase::Idle { .. }) {
            return Err(DriverError::Text(format!(
                "agent \"{}\" already has active work",
                self.session_id
            )));
        }
        // The window marker is the single maintenance fact both forms
        // share: an open remote window means a remote job owns the loop,
        // and this in-process form must refuse just like the wire face.
        if self.mailbox.window_active() {
            return Err(DriverError::Text(format!(
                "agent \"{}\" already has active work",
                self.session_id
            )));
        }
        let Phase::Idle { last_turn } = *self.machine.phase() else {
            unreachable!("the idle check above holds");
        };
        // Register a local window so a concurrent wire `begin` (and the
        // poll/end faces) sees this job as the active maintenance; the
        // token is never observed outside this call.
        let token = self
            .mailbox
            .maintenance_begin(self.session_id.as_str())
            .expect("the idle checks above hold");
        self.machine.commit(Phase::Maintenance {
            abort: AbortLatch::new(),
            last_turn,
            wake_requested: false,
        });
        // The entry doubles as a command application point: a wake queued
        // before the job latches behind the maintenance phase exactly as
        // dsh's synchronous send would.
        self.apply_commands();
        let result = {
            let Phase::Maintenance { abort, .. } = self.machine.phase_mut() else {
                unreachable!("committed above");
            };
            job(abort)
        };
        let (cause, wake_requested, last_turn) = match self.machine.phase() {
            Phase::Maintenance {
                abort,
                last_turn,
                wake_requested,
            } => (abort.aborted_cause().cloned(), *wake_requested, *last_turn),
            _ => unreachable!("the job cannot leave the maintenance phase"),
        };
        let disposed = matches!(cause, Some(CancelCause::Disposed));
        if !disposed && wake_requested && self.inbox.has_pending() {
            self.machine.commit_handoff(Phase::Idle { last_turn });
            let _ = self.mailbox.maintenance_end(&token);
            self.wake_driver(false);
            return result;
        }
        self.machine.commit(Phase::Idle { last_turn });
        // Drop the local window; the phase is already converged, so the
        // convergence rider is not needed.
        let _ = self.mailbox.maintenance_end(&token);
        result
    }
    /// Applies every queued inbound command in enqueue order, one at a
    /// time: the popped command stays visible to the status query face
    /// until its durable effect commits (the mailbox's in-flight
    /// counter), so the whenIdle fence never sees scheduled work as
    /// drained mid-handoff (the settlement-notice teardown race). A
    /// failed durable application reports through the loop's failure
    /// face: dsh surfaces these throws to the synchronous caller, which
    /// the queued-application architecture structurally cannot (the
    /// entry already returned "queued").
    pub(super) fn apply_commands(&mut self) {
        while let Some(command) = self.mailbox.pop_command() {
            self.apply_one_command(command);
            self.mailbox.command_applied();
        }
    }
    /// Applies one popped inbound command (the per-command body of
    /// [`Self::apply_commands`]).
    pub(super) fn apply_one_command(&mut self, command: InboundCommand) {
        match command {
            InboundCommand::Input {
                target,
                message,
                wakeup,
            } => {
                let result = self.send(target, message, wakeup);
                if let Err(error) = result {
                    drop(self.throw_error(error));
                }
            }
            InboundCommand::Cancel { cause, keep_inbox } => {
                let result = self.cancel(cause, keep_inbox);
                if let Err(error) = result {
                    drop(self.throw_error(error));
                }
            }
            // The remote window's convergence rider: the window is
            // already closed shell-side; commit the idle phase and
            // replay a latched wake (the dsh `runMaintenance`
            // `finally`). A no-op when the phase never mirrored the
            // window (it closed before the driver parked again).
            InboundCommand::MaintenanceEnd => self.converge_maintenance(),
            // A queued-occurrence mutation (the dsh
            // `agent.inbox.replace` / `remove` closure face): the loop
            // thread owns the folded inbox, so the durable splice happens
            // here, not on the shell's caller.
            InboundCommand::Mutate { item_id, action } => {
                let result = self.mutate_inbox(&item_id, action);
                if let Err(error) = result {
                    drop(self.throw_error(error));
                }
            }
        }
    }
    /// Applies one queued-occurrence mutation to the folded inbox (the
    /// dsh `agent.inbox.replace` / `remove` closure face): an edit swaps
    /// the pending message's content, a remove drops it out of the queue.
    /// A stale id (already claimed or removed) is a no-op, matching the
    /// shell's `found` check winning the race.
    pub(super) fn mutate_inbox(
        &mut self,
        item_id: &fr_wire::ids::MessageId,
        action: InboxMutateAction,
    ) -> Result<(), DriverError> {
        match action {
            InboxMutateAction::Edit { content } => {
                let Some(existing) = self.pending_message(item_id) else {
                    return Ok(());
                };
                self.inbox
                    .replace(item_id, rewrite_content(existing, &content))
                    .map_err(DriverError::Inbox)?;
            }
            InboxMutateAction::Remove => {
                self.inbox.remove(item_id).map_err(DriverError::Inbox)?;
            }
            InboxMutateAction::Steer => {
                let Some(existing) = self.pending_message(item_id).cloned() else {
                    return Ok(());
                };
                if self.machine.status() != crate::phase::AgentStatus::Running
                    || !self
                        .inbox
                        .next_turn()
                        .iter()
                        .any(|message| crate::inbox::message_id(message) == Some(item_id))
                {
                    return Ok(());
                }
                let events = self
                    .inbox
                    .steer(item_id, &existing)
                    .map_err(DriverError::Inbox)?;
                self.inbox.apply_committed(&events)?;
            }
        }
        Ok(())
    }
    /// The pending message the folded inbox holds for one id, if any.
    pub(super) fn pending_message(&self, item_id: &fr_wire::ids::MessageId) -> Option<&Message> {
        self.inbox
            .next_turn()
            .iter()
            .chain(self.inbox.next_step().iter())
            .find(|message| crate::inbox::message_id(message) == Some(item_id))
    }
    /// Mirrors an open remote maintenance window into the driver's phase
    /// machine (the idle arm only): the window and the `Running` commit
    /// serialize on the shell's window marker, so a window opened during
    /// the begin/running race still lands the maintenance phase before
    /// any queued command applies.
    pub(super) fn sync_window(&mut self) {
        if !self.mailbox.window_active() {
            return;
        }
        if let Phase::Idle { last_turn } = *self.machine.phase() {
            self.machine.commit(Phase::Maintenance {
                abort: AbortLatch::new(),
                last_turn,
                wake_requested: false,
            });
        }
    }
    /// Converges the maintenance phase (the dsh `runMaintenance`
    /// `finally`): commit idle, then replay a latched wake unless the
    /// window was disposed.
    pub(super) fn converge_maintenance(&mut self) {
        let Phase::Maintenance {
            abort: ref latch,
            last_turn,
            wake_requested,
        } = *self.machine.phase()
        else {
            return;
        };
        let cause = latch.aborted_cause().cloned();
        let disposed = matches!(cause, Some(CancelCause::Disposed));
        if !disposed && wake_requested && self.inbox.has_pending() {
            self.machine.commit_handoff(Phase::Idle { last_turn });
            self.wake_driver(false);
            return;
        }
        self.machine.commit(Phase::Idle { last_turn });
    }
    /// Queues one input (dsh `send`): waking input that cannot join an
    /// aborted activity starts the next turn instead — classified
    /// before the insertion so a reentrant cancel from a splice observer
    /// cannot reclassify it.
    pub(super) fn send(
        &mut self,
        target: InboxTarget,
        message: Message,
        wakeup: bool,
    ) -> Result<(), DriverError> {
        let waking_after_abort = wakeup && self.non_idle_aborted();
        let resolved = if waking_after_abort {
            InboxTarget::NextTurn
        } else {
            target
        };
        self.inbox
            .splice(resolved, i64::MAX, 0, vec![message])
            .map_err(DriverError::Inbox)?;
        if wakeup {
            self.wake_driver(waking_after_abort);
        }
        Ok(())
    }
    /// Requests cancellation (dsh `cancel`): without `keep_inbox` the
    /// pending input is durably cleared and a latched wake forgotten;
    /// a non-idle loop's latch takes the cause (first cause wins).
    pub(super) fn cancel(
        &mut self,
        cause: CancelCause,
        keep_inbox: bool,
    ) -> Result<(), DriverError> {
        // The queued-cancel marker belongs to the command application, not
        // to the durable clear's outcome: a failed inbox clear must not leave
        // the automatic-compaction probe permanently cancelled.
        self.mailbox.clear_cancel_pending();
        if !keep_inbox {
            self.inbox.clear().map_err(DriverError::Inbox)?;
            self.set_wake_requested(false);
        }
        self.arm_latch(cause);
        // A cancel during a maintenance window arms the window's shared
        // abort flag (the dsh job signal's wire face): the remote job's
        // poll observes it and aborts its in-flight summarization. The
        // flag arms whether or not the driver has mirrored the window
        // into the phase machine yet.
        if self.mailbox.window_active() {
            self.mailbox.mark_window_aborted();
        }
        Ok(())
    }
    /// Starts one driver, or latches its wake behind maintenance or an
    /// aborted activity (dsh `wakeDriver`): disposal never latches, so
    /// a tearing down driver waits on no model turn. The idle arm opens
    /// the running phase under the transition mutex — the same
    /// serialization domain as `SessionMailbox::maintenance_begin`, so
    /// "mirror the window, then commit running" is atomic against
    /// "check the status, then open the window" and the two admission
    /// checks can never interleave into a running turn beside an open
    /// window.
    pub(super) fn wake_driver(&mut self, wake_after_abort: bool) {
        // An owned clone: the closure borrows `self` mutably, so the
        // mailbox must not be reached through `self` inside the call.
        let mailbox = Arc::clone(&self.mailbox);
        mailbox.with_turn_transition(|| {
            // Mirror a fresh remote window before the idle arm runs, so a
            // send racing the window latches behind maintenance instead of
            // opening a running phase beside it.
            self.sync_window();
            if !matches!(self.machine.phase(), Phase::Idle { .. }) {
                let disposed = matches!(self.abort_cause(), Some(CancelCause::Disposed));
                let latching = matches!(self.machine.phase(), Phase::Maintenance { .. });
                if !disposed && (latching || wake_after_abort) {
                    self.set_wake_requested(true);
                }
                return;
            }
            self.kick_pending = true;
            let Phase::Idle { last_turn } = *self.machine.phase() else {
                unreachable!("the idle check above holds");
            };
            self.machine.commit(Phase::Running {
                abort: AbortLatch::new(),
                turn: last_turn,
                step: 0,
                wake_requested: false,
            });
        });
    }
    /// Runs turns until one ends without queued work (dsh `kick`):
    /// reported failures and cancellation are contained at this
    /// boundary; convergence replays a latched wake.
    pub(super) fn kick(&mut self) {
        while matches!(self.turn(), Ok(true)) {}
        if let Phase::Running {
            turn,
            wake_requested,
            ..
        } = self.machine.phase()
        {
            let (turn, wake_requested) = (*turn, *wake_requested);
            if wake_requested && self.inbox.has_pending() {
                // The wake handoff: publish no transient Idle — the
                // queued turn re-enters Running immediately, so the
                // whenIdle mirror cannot settle between the turns (the
                // settlement-notice turn must run to its end).
                self.machine.commit_handoff(Phase::Idle { last_turn: turn });
                self.wake_driver(false);
                return;
            }
            self.machine.commit(Phase::Idle { last_turn: turn });
        }
    }
    /// One dsh `throwIfAborted` site: apply queued commands, fold an
    /// observed shutdown into a disposed cancel (the in-thread stand-in
    /// for dsh's factory-ownership abort), then surface a latched cause.
    pub(super) fn poll(&mut self) -> Result<(), DriverError> {
        self.apply_commands();
        if self.mailbox.is_shutdown() {
            self.arm_latch(CancelCause::Disposed);
        }
        if let Some(cause) = self.abort_cause() {
            return Err(DriverError::Aborted(cause));
        }
        Ok(())
    }
    /// Reports one failure at its live boundary (dsh `throwError` emits
    /// then rethrows; the returned error is the rethrow).
    pub(super) fn throw_error(&self, error: DriverError) -> DriverError {
        self.emit_error(&error);
        error
    }
    /// The emit half of dsh `throwError` (the position comes from the
    /// live phase).
    pub(super) fn emit_error(&self, error: &DriverError) {
        let (turn, step) = match self.machine.phase() {
            Phase::Running { turn, step, .. } => (*turn, *step),
            Phase::Idle { last_turn } | Phase::Maintenance { last_turn, .. } => (*last_turn, 0),
        };
        // The emission-time log tail is the max of the two in-thread
        // writers (the driver's committed turns/steps and the inbox
        // splices) — the Q4B `seq` fact the consumer anchors atOffset on.
        self.events.emit_error(&ErrorPayload {
            session_id: self.session_id.as_str().to_owned(),
            turn,
            step,
            error: turn_failure(error),
            seq: self.last_seq.max(self.inbox.last_seq()),
        });
    }
    pub(super) fn non_idle_aborted(&self) -> bool {
        self.abort_cause().is_some()
    }
    pub(super) fn abort_cause(&self) -> Option<CancelCause> {
        match self.machine.phase() {
            Phase::Idle { .. } => None,
            Phase::Maintenance { abort, .. } | Phase::Running { abort, .. } => {
                abort.aborted_cause().cloned()
            }
        }
    }
    pub(super) fn arm_latch(&mut self, cause: CancelCause) {
        match self.machine.phase_mut() {
            Phase::Idle { .. } => {}
            Phase::Maintenance { abort, .. } | Phase::Running { abort, .. } => abort.abort(cause),
        }
    }
    pub(super) fn set_wake_requested(&mut self, value: bool) {
        if let Some(wake_requested) = self.wake_requested_slot() {
            *wake_requested = value;
        }
    }
    #[expect(
        clippy::missing_const_for_fn,
        reason = "phase_mut is not const-callable; the compiler is the source of truth"
    )]
    pub(super) fn wake_requested_slot(&mut self) -> Option<&mut bool> {
        match self.machine.phase_mut() {
            Phase::Idle { .. } => None,
            Phase::Maintenance { wake_requested, .. } | Phase::Running { wake_requested, .. } => {
                Some(wake_requested)
            }
        }
    }
    /// The running position, with dsh's verbatim refusal for the caller
    /// that supplied one.
    pub(super) fn running_position(&self, refusal: &str) -> Result<(u64, u64), DriverError> {
        match self.machine.phase() {
            Phase::Running { turn, step, .. } => Ok((*turn, *step)),
            _ => Err(DriverError::Text(format!(
                "agent \"{}\": {refusal}",
                self.session_id
            ))),
        }
    }
    /// Proposes one step boundary (dsh `preStep`): claim, assemble,
    /// waterfall, with abort checks around the assembled prompt.
    pub(super) fn pre_step(
        &mut self,
        target: InboxTarget,
        turn: u64,
        step: u64,
    ) -> Result<PreparedStep, DriverError> {
        self.running_position("pre-step outside running phase")?;
        let claimed = self.inbox.claim(target, turn).map_err(DriverError::Inbox)?;
        // The admitted follow-up selection pins this turn (dsh
        // `onInboxClaimed` + `pinTurn`); a later `SET_OPTIONS` only
        // affects the next turn.
        self.mailbox.pin_selection(turn, &claimed);
        let assembly = self.prompt.assemble().map_err(DriverError::Prompt)?;
        self.poll()?;
        // The kernel chain runs the bus listeners first (dsh: one kernel
        // waterfall wraps every listener and the default tail; the fr port
        // keeps the in-process registry as the middle layer and the
        // runtime-context tail as the innermost). An untouched chain
        // reports the original payload bytes (the identity continuation);
        // a short-circuiting listener's chain value is the decision JSON.
        let wire = PreStepEventPayload {
            session_id: self.session_id.as_str().to_owned(),
            messages: claimed,
            turn,
            step,
        };
        let bytes = serde_json::to_vec(&wire).map_err(|error| {
            DriverError::Dispatch(format!("pre-step payload encode failed: {error}"))
        })?;
        // The instructions fold needs the claimed batch after the
        // waterfall consumed it (dsh's listener closes over `messages`).
        let claimed_copy = self.instructions.is_some().then(|| wire.messages.clone());
        let reply = self
            .events
            .outbound()
            .dispatch(EVENT_PRE_STEP, WATERFALL_MODE, &bytes)
            .map_err(|error| DriverError::Dispatch(error.to_string()))?;
        let decision = if reply == bytes {
            let runtime_context = &self.runtime_context;
            let next_id = &self.next_id;
            let joined = assembly.joined_sections.clone();
            let sections = assembly.context_sections.clone();
            self.events.waterfall_pre_step(
                PreStepPayload {
                    messages: wire.messages,
                    turn,
                    step,
                },
                Box::new(move |payload| {
                    let context = runtime_context.project(&joined, &sections, next_id);
                    let mut messages = payload.messages;
                    if let Some(context) = context {
                        messages.push(context);
                    }
                    PreStepDecision::Enter {
                        messages,
                        starts_request_series: false,
                    }
                }),
            )
        } else {
            let decision = Self::decode_pre_step_decision(&reply)?;
            // The kernel chain short-circuited, so the in-process
            // runtime-context tail (the innermost continuation in dsh's
            // single waterfall) never ran. dsh's order is
            // `[...claimed, context, reading]`: the prepended listener
            // appends after a tail that has already put the snapshot in
            // the batch. A short-circuiting listener appends its own
            // messages after the batch it received, so every message past
            // the claimed prefix is a post-context append and the snapshot
            // belongs before them.
            self.insert_runtime_context_after_batch(
                decision,
                &wire.messages,
                &assembly.joined_sections,
                &assembly.context_sections,
            )
        };
        self.poll()?;
        // The skills pre-step transform (the 16f batch-2 service band):
        // called only on an `Enter` decision (dsh both pre-step
        // listeners early-return a reject untouched), after the
        // runtime-context tail and before the workspace-instructions
        // fold — the skill injections land last in the batch.
        let decision = match self.skills.as_mut() {
            None => decision,
            Some(bridge) => match decision {
                PreStepDecision::Reject => decision,
                PreStepDecision::Enter {
                    messages,
                    starts_request_series,
                } => {
                    let messages = bridge
                        .pre_step(self.session_id.as_str(), messages)
                        .map_err(DriverError::Skills)?;
                    PreStepDecision::Enter {
                        messages,
                        starts_request_series,
                    }
                }
            },
        };
        let decision = match self.instructions.take() {
            None => decision,
            Some(mut bridge) => {
                let folded = self.instructions_fold(
                    bridge.as_mut(),
                    claimed_copy.as_deref().unwrap_or_default(),
                    decision,
                    step,
                );
                self.instructions = Some(bridge);
                folded?
            }
        };
        Ok(match decision {
            PreStepDecision::Reject => PreparedStep::Reject,
            PreStepDecision::Enter {
                messages,
                starts_request_series,
            } => PreparedStep::Enter(EnterStep {
                messages,
                starts_request_series,
                assembly,
            }),
        })
    }
    /// Executes one admitted step (dsh `step`): render once, then retry
    /// the request loop until one attempt settles.
    pub(super) fn step(&mut self, enter: &EnterStep) -> Result<Option<StepEndReason>, DriverError> {
        self.running_position("step outside running phase")?;
        let (turn, step) = self.running_position("step outside running phase")?;
        self.poll()?;
        let rendered_prompt = enter.assembly.rendered_prompt.clone();
        let mut first_attempt = true;
        loop {
            let (config, prepared, persisted_header) = self.prepare_request(turn, step)?;
            self.current_route = Some(fr_tools::types::ToolRoute {
                provider: config.provider.clone(),
                model: config.model.clone(),
            });
            let current = self
                .prompt
                .refresh_context(&enter.assembly)
                .map_err(DriverError::Prompt)?;
            let context = self.runtime_context.project(
                &current.joined_sections,
                &current.context_sections,
                || (self.next_id)(),
            );
            self.poll()?;
            let starts_request_series = first_attempt && enter.starts_request_series;
            let prepared_ref = prepared.as_ref();
            let in_history = prepared_ref.is_some_and(|p| {
                p.model.system_prompt_update == Some(SystemPromptUpdate::InHistory)
            });
            let surface_generation = self
                .reads
                .surface_generation()
                .map_err(DriverError::Session)?;
            let starts_series = starts_request_series
                || self.request_surface_generation != surface_generation
                || (prepared_ref.is_none_or(|p| p.model.tool_update.is_none())
                    && Self::tools_changed(persisted_header.as_ref(), &enter.assembly.tools));
            self.admit_step_inputs(
                enter,
                &AdmissionInputs {
                    rendered_prompt: &rendered_prompt,
                    context: context.as_ref(),
                    in_history,
                    starts_series,
                    first_attempt,
                    turn,
                    step,
                },
            )?;
            first_attempt = false;
            let request = self.build_request(RequestBuild {
                config: &config,
                prepared: prepared_ref,
                tools: &enter.assembly.tools,
                turn,
                step,
                starts_request_series,
                baseline: persisted_header.as_ref(),
            })?;

            let mut live = self.begin_attempt(turn, step);
            let mut started = false;
            let stream_result =
                self.consume_stream(&request, prepared_ref, &mut live, &mut started);
            match stream_result {
                Ok(()) => {}
                Err(error) => {
                    if !started {
                        return Err(error);
                    }
                    let settled = self.settle_interrupted(turn, step, &request, &mut live);
                    if let Err(settlement_error) = settled {
                        return Err(DriverError::Settlement {
                            source: Box::new(error),
                            settlement: Box::new(settlement_error),
                        });
                    }
                    return Err(error);
                }
            }
            let attempt = self.finish_attempt(turn, step, &request, prepared_ref, &mut live);
            match attempt {
                Ok(AttemptEnd::Retry) => {}
                Ok(AttemptEnd::Done(end)) => return Ok(end),
                Err(error) => {
                    if !live.ended() {
                        live.abandon();
                    }
                    return Err(error);
                }
            }
        }
    }
    /// Commits one attempt's model-visible input (dsh step's admission
    /// block): the system-prompt projection's commits, then the claimed
    /// batch with the runtime-context snapshot admitted exactly once.
    pub(super) fn admit_step_inputs(
        &mut self,
        enter: &EnterStep,
        admission: &AdmissionInputs<'_>,
    ) -> Result<(), DriverError> {
        let AdmissionInputs {
            rendered_prompt,
            context,
            in_history,
            starts_series,
            first_attempt,
            turn,
            step,
        } = *admission;
        let nodes = self
            .reads
            .system_prompt_nodes()
            .map_err(DriverError::Session)?;
        let commits = project_system_prompt(
            &nodes,
            rendered_prompt,
            SystemPromptDecisionInput {
                in_history,
                starts_series,
            },
            || (self.next_id)(),
        );
        for commit in commits {
            self.commit(
                event_type::SYSTEM_MESSAGE,
                &SystemMessageData {
                    turn,
                    step,
                    message: commit.message.clone(),
                    extra: RawObject::new(),
                },
                Some(&commit.intent.surface_op),
                commit.intent.source_event_seqs.as_deref(),
            )?;
        }
        // The runtime-context snapshot is admitted exactly once per step:
        // at the first owned slot, or failing that after the loop
        // (retries never re-admit it).
        let mut context_admitted = false;
        if first_attempt {
            for message in &enter.messages {
                if is_runtime_context_message(message) {
                    if let (true, Some(snapshot)) = (!context_admitted, context) {
                        self.commit(
                            event_type::USER_MESSAGE,
                            snapshot,
                            Some(&SurfaceOp::Append(AppendOp)),
                            None,
                        )?;
                        context_admitted = true;
                    }
                } else {
                    self.commit(
                        event_type::USER_MESSAGE,
                        message,
                        Some(&SurfaceOp::Append(AppendOp)),
                        None,
                    )?;
                }
            }
        }
        if let (false, Some(snapshot)) = (context_admitted, context) {
            self.commit(
                event_type::USER_MESSAGE,
                snapshot,
                Some(&SurfaceOp::Append(AppendOp)),
                None,
            )?;
        }
        // The user-interjection mirror (Q102′A): fire-and-forget once per
        // admitted batch that carries a user-source message (the dsh
        // `agent/pre-step` reset predicate), after the batch committed.
        if first_attempt && enter.messages.iter().any(is_user_message) {
            (self.emit_user_admitted)(self.session_id.as_str());
        }
        Ok(())
    }
    /// Resolves the request config and binds its adapter (dsh
    /// `prepareRequest`), tolerating `NO_ADAPTER` for middleware-proposed
    /// routes.
    pub(super) fn prepare_request(
        &mut self,
        turn: u64,
        step: u64,
    ) -> Result<(LlmCallConfig, Option<PreparedCall>, Option<EpochHeader>), DriverError> {
        let persisted = self.reads.request_header().map_err(DriverError::Session)?;
        // The effective route: the turn-pinned selection first, then the
        // live declared options (the M3 ACP model-control face).
        let options = self
            .mailbox
            .pinned_selection(turn)
            .unwrap_or_else(|| self.mailbox.declared_options());
        let route = LlmCallConfig {
            provider: options.provider.clone().unwrap_or_default(),
            model: options.model.clone().unwrap_or_default(),
            controls: CallControls::default(),
            agent_loop: false,
        };
        // A loop instance starts from its declared route, restoring only
        // an explicit effort owned by that exact model.
        let persisted_effort = persisted
            .as_ref()
            .filter(|header| {
                header.config.provider == route.provider && header.config.model == route.model
            })
            .filter(|header| {
                header
                    .adapter_defaults
                    .as_ref()
                    .is_none_or(|defaults| defaults.reasoning_effort.is_none())
            })
            .and_then(|header| header.config.controls.reasoning_effort.clone());
        let effort = options.reasoning_effort.clone().or(persisted_effort);
        let seed = if self.request_header_logged {
            request_proposal(
                persisted
                    .as_ref()
                    .expect("the instance logged the header it now folds"),
            )
        } else {
            let mut seed = route;
            seed.controls.reasoning_effort = effort;
            seed.controls.max_tokens = options.max_tokens;
            seed
        };
        let proposed = self
            .events
            .waterfall_request(RequestPayload { turn, step }, Box::new(move |_| seed));
        self.poll()?;
        if proposed.provider.is_empty() || proposed.model.is_empty() {
            return Err(DriverError::Text(format!(
                "agent \"{}\" has no provider/model: set AgentOptions.provider and AgentOptions.model or supply both via the agent/request waterfall",
                self.session_id
            )));
        }
        match self.llm.prepare_call(&proposed) {
            Ok(prepared) => Ok((prepared.config.clone(), Some(prepared), persisted)),
            Err(error) if error.code() == "NO_ADAPTER" => Ok((proposed, None, persisted)),
            Err(error) => Err(DriverError::Llm(error)),
        }
    }
    /// Logs the resolved header snapshot (dsh buildRequest's three-state
    /// publication): the first request is `initial`/`resume`, a changed
    /// canonical header is `change` with the tool delta, and an unchanged
    /// header on a series boundary is `series` alone. The change test is
    /// the dsh `headerEquals` (order-sensitive wire-JSON schema compare).
    pub(super) fn log_request_header(
        &mut self,
        header: &EpochHeader,
        baseline: Option<&EpochHeader>,
        starts_series: bool,
    ) -> Result<Option<SessionSeq>, DriverError> {
        if !self.request_header_logged {
            let reason = if baseline.is_none() {
                RequestHeaderReason::Initial
            } else {
                RequestHeaderReason::Resume
            };
            let event = self.commit(
                event_type::REQUEST_HEADER,
                &RequestHeaderData {
                    header: header.clone(),
                    reason,
                    starts_series: starts_series.then_some(TrueOnly),
                    extra: RawObject::new(),
                },
                None,
                None,
            )?;
            self.request_header_logged = true;
            return Ok(Some(event.seq));
        }
        if baseline.is_none_or(|logged| !fr_session::session::header_equals(logged, header)) {
            let event = self.commit(
                event_type::REQUEST_HEADER,
                &RequestHeaderData {
                    header: header.clone(),
                    reason: RequestHeaderReason::Change,
                    starts_series: starts_series.then_some(TrueOnly),
                    extra: RawObject::new(),
                },
                None,
                None,
            )?;
            return Ok(Some(event.seq));
        }
        if starts_series {
            self.commit(
                event_type::REQUEST_HEADER,
                &RequestHeaderData {
                    header: header.clone(),
                    reason: RequestHeaderReason::Series,
                    starts_series: None,
                    extra: RawObject::new(),
                },
                None,
                None,
            )?;
        }
        Ok(None)
    }
    /// Appends the `developer/message` describing tool additions and removals
    /// against the baseline header (dsh the tool-delta developer turn). The
    /// `headerSeq` is carried exactly when an addition is present.
    pub(super) fn commit_tool_delta(
        &mut self,
        baseline: &EpochHeader,
        tools: &[ToolSchema],
        turn: u64,
        step: u64,
        header_seq: SessionSeq,
    ) -> Result<(), DriverError> {
        let previous: HashSet<&str> = baseline
            .tools
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|tool| tool.name.as_str())
            .collect();
        let current: HashSet<&str> = tools.iter().map(|tool| tool.name.as_str()).collect();
        let additions: Vec<ContentBlock> = tools
            .iter()
            .filter(|tool| !previous.contains(tool.name.as_str()))
            .map(|tool| {
                ContentBlock::Known(KnownContentBlock::ToolAddition {
                    tool_name: tool.name.clone(),
                })
            })
            .collect();
        let mut content = additions.clone();
        content.extend(
            baseline
                .tools
                .as_deref()
                .unwrap_or_default()
                .iter()
                .filter(|tool| !current.contains(tool.name.as_str()))
                .map(|tool| {
                    ContentBlock::Known(KnownContentBlock::ToolRemoval {
                        tool_name: tool.name.clone(),
                    })
                }),
        );
        if content.is_empty() {
            return Ok(());
        }
        let message = developer_message((self.next_id)(), content);
        self.commit(
            event_type::DEVELOPER_MESSAGE,
            &DeveloperMessageData {
                turn,
                step,
                message,
                header_seq: (!additions.is_empty()).then_some(header_seq),
                extra: RawObject::new(),
            },
            Some(&SurfaceOp::Append(AppendOp)),
            None,
        )?;
        Ok(())
    }
    /// Logs the resolved envelope and derives the request from the
    /// admitted surface (dsh `buildRequest`). The derived messages are
    /// freshly read values; Rust ownership is the freeze.
    pub(super) fn build_request(
        &mut self,
        input: RequestBuild<'_>,
    ) -> Result<GenerateOptions, DriverError> {
        let RequestBuild {
            config,
            prepared,
            tools,
            turn,
            step,
            starts_request_series,
            baseline,
        } = input;
        let surface_generation = self
            .reads
            .surface_generation()
            .map_err(DriverError::Session)?;
        let header = canonical_header(&EpochHeader {
            config: to_wire_config(config),
            adapter_defaults: prepared.and_then(|p| p.adapter_defaults),
            tools: (!tools.is_empty()).then(|| tools.to_vec()),
        });
        let starts_series =
            starts_request_series || self.request_surface_generation != surface_generation;
        let header_seq = self.log_request_header(&header, baseline, starts_series)?;
        if let (Some(baseline), Some(header_seq)) = (baseline, header_seq) {
            self.commit_tool_delta(baseline, tools, turn, step, header_seq)?;
        }
        self.request_surface_generation = surface_generation;

        let request_context = RequestContextData {
            provider: config.provider.clone(),
            model: config.model.clone(),
            context_window: prepared.and_then(|p| p.model.context.map(|c| c.context_window)),
            system_prompt_update: prepared.and_then(|p| p.model.system_prompt_update),
            extra: RawObject::new(),
        };
        if self
            .reads
            .request_context()
            .map_err(DriverError::Session)?
            .as_ref()
            != Some(&request_context)
        {
            self.commit(event_type::REQUEST_CONTEXT, &request_context, None, None)?;
        }
        self.poll()?;
        let messages = self
            .reads
            .derive_messages()
            .map_err(DriverError::Session)?
            .into_iter()
            .map(RequestMessage::Durable)
            .collect();
        Ok(GenerateOptions {
            provider: config.provider.clone(),
            model: config.model.clone(),
            reasoning_effort: config.controls.reasoning_effort.clone(),
            messages,
            system: None,
            tools: header.tools,
            tool_history: Some(self.reads.tool_history().map_err(DriverError::Session)?),
            temperature: config.controls.temperature,
            max_tokens: config.controls.max_tokens,
            stop: config.controls.stop.clone(),
            signal: None,
            session_id: Some(self.session_id.clone()),
            purpose: None,
        })
    }
    /// Builds one attempt frame publisher bound to this driver's counters
    /// (dsh the `AssistantStreamAttempt` construction).
    pub(super) fn begin_attempt(&mut self, turn: u64, step: u64) -> AssistantStreamAttempt {
        self.assistant_attempt_counter += 1;
        let attempt = self.assistant_attempt_counter;
        let revision = Arc::clone(&self.assistant_stream_revision);
        let events = Arc::clone(&self.events);
        let session_id = self.session_id.as_str().to_owned();
        let next_revision: RevisionAllocator =
            Box::new(move || revision.fetch_add(1, Ordering::Relaxed) + 1);
        let emit: FrameSink = Box::new(move |frame| {
            events.emit_assistant_stream(&AssistantStreamPayload {
                session_id: session_id.clone(),
                frame: frame.clone(),
            });
        });
        AssistantStreamAttempt::new(&self.session_id, attempt, turn, step, next_revision, emit)
    }
    /// Consumes one generation (dsh the stream for-await): begin, start,
    /// then poll-drain-park until the terminal batch lands. On any
    /// failure the generation is best-effort aborted; the settlement
    /// below derives from the delivered prefix.
    pub(super) fn consume_stream(
        &mut self,
        request: &GenerateOptions,
        prepared: Option<&PreparedCall>,
        live: &mut AssistantStreamAttempt,
        started: &mut bool,
    ) -> Result<(), DriverError> {
        let generation = self
            .llm
            .begin(request, prepared)
            .map_err(DriverError::Llm)?;
        let result = self.pump_generation(&generation, live, started);
        if result.is_err() {
            // Best effort: flag the worker cancelled, then discard the
            // buffered tail — the interrupted settlement below already
            // derives from the delivered prefix, so nothing will drain
            // again and the buffer would otherwise outlive the attempt.
            drop(self.llm.abort(&generation));
            drop(self.llm.release(&generation));
        }
        result
    }
    pub(super) fn pump_generation(
        &mut self,
        generation: &str,
        live: &mut AssistantStreamAttempt,
        started: &mut bool,
    ) -> Result<(), DriverError> {
        self.poll()?;
        live.start();
        *started = true;
        loop {
            self.poll()?;
            let drained = self.llm.drain(generation).map_err(DriverError::Llm)?;
            let time = (self.clock)();
            for chunk in drained.chunks {
                live.push(time, chunk)
                    .map_err(|rejection| DriverError::Text(rejection.to_string()))?;
            }
            if drained.done {
                // dsh checks the signal once more after the loop ends.
                return self.poll();
            }
            // No frame waits on a parked loop (PRD 22 batching).
            self.events.flush_stream_mirror();
            self.mailbox.wait_step();
        }
    }
    /// Settles one interrupted or failed stream (dsh the catch arm):
    /// aborted with visible content commits an interrupted
    /// `assistant/message`, otherwise an `assistant/attempt`.
    pub(super) fn settle_interrupted(
        &mut self,
        turn: u64,
        step: u64,
        request: &GenerateOptions,
        live: &mut AssistantStreamAttempt,
    ) -> Result<(), DriverError> {
        let aborted = self.abort_cause().is_some();
        if aborted {
            let content = live.interrupted_blocks();
            if !content.is_empty() {
                let message = assistant_message(
                    (self.next_id)(),
                    content,
                    &request.provider,
                    &request.model,
                    live,
                )?;
                let stream = live.stream();
                let usage = live.usage();
                let driver = &mut *self;
                live.settle(SettlementType::AssistantMessage, move || {
                    driver
                        .commit(
                            event_type::ASSISTANT_MESSAGE,
                            &AssistantMessageData {
                                turn,
                                step,
                                message,
                                stream,
                                usage,
                                interrupted: Some(TrueOnly),
                                extra: RawObject::new(),
                            },
                            Some(&SurfaceOp::Append(AppendOp)),
                            None,
                        )
                        .map(|event| event.seq)
                })?;
                return Ok(());
            }
        }
        let stream = live.stream();
        let driver = &mut *self;
        live.settle(SettlementType::AssistantAttempt, move || {
            driver
                .commit(
                    event_type::ASSISTANT_ATTEMPT,
                    &AssistantAttemptData {
                        turn,
                        step,
                        stream,
                        extra: RawObject::new(),
                    },
                    None,
                    None,
                )
                .map(|event| event.seq)
        })?;
        Ok(())
    }
    /// Settles one completed stream (dsh the post-stream block): failed
    /// finishes settle an attempt and consult the retry waterfall;
    /// successful ones commit the message and continue into tools.
    pub(super) fn finish_attempt(
        &mut self,
        turn: u64,
        step: u64,
        request: &GenerateOptions,
        prepared: Option<&PreparedCall>,
        live: &mut AssistantStreamAttempt,
    ) -> Result<AttemptEnd, DriverError> {
        let finish = live.finish();
        let failure = match &finish {
            FinishReason::Known(
                FinishReasonKind::Error { failure } | FinishReasonKind::Aborted { failure },
            ) => Some(failure.clone()),
            _ => None,
        };
        if let Some(failure) = failure {
            {
                let stream = live.stream();
                let driver = &mut *self;
                live.settle(SettlementType::AssistantAttempt, move || {
                    driver
                        .commit(
                            event_type::ASSISTANT_ATTEMPT,
                            &AssistantAttemptData {
                                turn,
                                step,
                                stream,
                                extra: RawObject::new(),
                            },
                            None,
                            None,
                        )
                        .map(|event| event.seq)
                })?;
            }
            let ruling = self.retry_ruling(turn, step, request, prepared, &failure)?;
            self.poll()?;
            let Some(ruling) = ruling else {
                return Err(DriverError::Llm(llm_error(&failure)));
            };
            let (delay_ms, wire_retry_id, wire_retry) = match ruling {
                RetryRuling::InProcess => (0.0, None, None),
                RetryRuling::Scheduled {
                    delay_ms,
                    retry_id,
                    retry,
                } => (delay_ms, retry_id, retry),
            };
            self.settle_retry_wait(
                turn,
                step,
                &failure,
                delay_ms,
                wire_retry_id.as_deref(),
                wire_retry,
            )?;
            return Ok(AttemptEnd::Retry);
        }
        let message = assistant_message(
            (self.next_id)(),
            live.blocks()
                .map_err(|error| DriverError::Text(error.to_string()))?,
            &request.provider,
            &request.model,
            live,
        )?;
        {
            let settle_message = message.clone();
            let stream = live.stream();
            let usage = live.usage();
            let driver = &mut *self;
            live.settle(SettlementType::AssistantMessage, move || {
                driver
                    .commit(
                        event_type::ASSISTANT_MESSAGE,
                        &AssistantMessageData {
                            turn,
                            step,
                            message: settle_message,
                            stream,
                            usage,
                            interrupted: None,
                            extra: RawObject::new(),
                        },
                        Some(&SurfaceOp::Append(AppendOp)),
                        None,
                    )
                    .map(|event| event.seq)
            })?;
        }
        if matches!(finish, FinishReason::Known(FinishReasonKind::MaxTokens)) {
            return Ok(AttemptEnd::Done(Some(TurnEndReasonKind::MaxTokens)));
        }
        let tool_calls = tool_call_views(&message);
        if tool_calls.is_empty() {
            return Ok(AttemptEnd::Done(Some(TurnEndReasonKind::Completed)));
        }
        let concluded = self.execute_tool_calls(turn, step, &tool_calls)?;
        Ok(AttemptEnd::Done(
            concluded.then_some(TurnEndReasonKind::Completed),
        ))
    }
}
