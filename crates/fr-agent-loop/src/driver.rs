// Rust guideline compliant 2026-10-27
//! The loop driver body (dsh `agent.ts` `ReactLoopAgent` port).
//!
//! One [`LoopDriver`] owns one session's turn/step control flow. The
//! public entry (`send` and friends, dsh's four entries plus `cancel`)
//! arrive as queued mailbox commands applied by the driver itself — the
//! durable application points (inbox splice, abort latch) live loop-side
//! under Q79-A, unlike dsh's synchronous caller-thread mutations.
//!
//! Every dsh `throwIfAborted` site becomes one `LoopDriver::poll` mailbox
//! poll: drain and apply commands, fold an observed shutdown into a
//! disposed cancel, then surface a latched cause as
//! [`DriverError::Aborted`]. LLM streams consume through the Q84-B2
//! generation face (`begin`, notification wake, non-blocking `drain`);
//! dispatched tool calls settle the same way (decision 46's slow-work
//! invariant applied to the tools face). The seams themselves
//! (`SessionReads`, `SystemPromptFace`, `LlmFace`, `ToolsFace`) are the
//! Q81-A loop-side consumer wrappers, driven in tests by doubles until
//! the real services attach in Phases 14/15/18.
//!
//! Structurally absent dsh faces, each documented where it would have
//! appeared: `deepFreeze`/`WeakSet` request freezing (Rust value
//! semantics already make the derived request immutable),
//! `activityDone`/`whenIdle` awaiting (decision 46 rebuilds it as the
//! `agent/status` event plus the non-blocking status query), and the
//! initiator scope (initiator attribution travels explicitly in
//! payloads).

use crate::agent_events::AgentEvents;
use crate::agent_events::ErrorPayload;
use crate::agent_events::{EVENT_PRE_STEP, EVENT_REQUEST_FINISH};
use crate::inbox::InboxTarget;
use crate::loop_inbox::LoopInbox;
use crate::phase::AbortLatch;
use crate::phase::Phase;
use crate::phase::PhaseMachine;
use crate::plugin_shell::InboundCommand;
use crate::plugin_shell::InboxMutateAction;
use crate::plugin_shell::SessionMailbox;
use crate::runtime_context::RuntimeContextProjection;
use crate::session_client::SessionClient;
use crate::turn_boundary::fold_turn_boundary;
use fr_wire::event::CancelCause;
use fr_wire::ids::SessionId;
use fr_wire::message::Message;
use std::fmt;
use std::sync::Arc;

use self::state::{Journal, Seams, SessionIo, TurnState};

mod request;
mod state;
mod step;
mod stream;
mod tools;
mod turn;
mod types;
pub(crate) use types::llm_error;
use types::{
    AdmissionInputs, EnterStep, GroupOutcome, GroupState, PlannedCall, PreparedStep, RequestBuild,
    StepEndReason, ToolSlot, TurnFlow, request_proposal, to_wire_config, turn_failure,
};
pub use types::{
    AgentOptions, AssembleFacts, DrainedGeneration, DriverDeps, DriverError, InstructionsBridge,
    LlmFace, PreparedCall, PromptAssembly, RestoreView, SessionReads, SkillPreStep,
    SystemPromptFace, TOOL_ABORTED_BEFORE_DISPATCH, ToolExecution, ToolExecutionMode,
    ToolExecutionResult, ToolPrepared, ToolSettlement, ToolsFace,
};
mod instruction_flow;
#[cfg(test)]
use instruction_flow::split_after_claimed_batch;
use instruction_flow::{
    ToolCallView, assistant_message, developer_message, is_runtime_context_message,
    is_user_message, rewrite_content, tool_call_views, tool_result_message, touched_path,
};
mod retry;
mod tool_dispatch;
mod turn_boundary;

/// The one-session loop driver. Construct through [`LoopDriver::new`]
/// (which restores the durable state), then hand it to a thread running
/// [`LoopDriver::run`].
pub struct LoopDriver {
    io: SessionIo,
    journal: Journal,
    state: TurnState,
    seams: Seams,
}

impl fmt::Debug for LoopDriver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The injected seams are not debug-printable; the identity and
        // request faces carry the useful state.
        f.debug_struct("LoopDriver")
            .field("session_id", self.io.session_id())
            .field("options", self.io.options())
            .field("machine", self.state.machine())
            .field("request_header_logged", &self.state.request_header_logged())
            .field(
                "request_surface_generation",
                &self.state.request_surface_generation(),
            )
            .field(
                "assistant_attempt_counter",
                &self.state.assistant_attempt_counter(),
            )
            .field("kick_pending", &self.state.kick_pending())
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
        let journal = Journal::new(client, runtime_context, last_seq);
        let io = SessionIo::new(
            session_id,
            options,
            mailbox,
            events,
            clock,
            next_id,
            max_parallel_tool_calls,
            emit_user_admitted,
        );
        let state = TurnState::new(machine, inbox, request_surface_generation);
        let seams = Seams::new(reads, prompt, llm, tools, instructions, skills);
        Ok(Self {
            io,
            journal,
            state,
            seams,
        })
    }
    /// Marks the declared options as the Session's recorded model
    /// selection (dsh `AgentModel.current()`): its effort absence is the
    /// provider default, never the logged header's explicit effort.
    pub const fn mark_selection_recorded(&mut self) {
        self.state.mark_selection_recorded();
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
            self.io.events().flush_stream_mirror();
            self.io.mailbox().wait_idle();
            if self.io.mailbox().is_shutdown() {
                return;
            }
            // An idle driver consumes no notifications; absorbing the
            // wake here keeps the next step's first park honest (Q84-B2
            // loss is harmless).
            self.io.mailbox().absorb_wake();
            self.sync_window();
            self.apply_commands();
            while self.state.take_kick_pending() {
                self.kick();
                if self.io.mailbox().is_shutdown() {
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
        if !matches!(self.state.machine().phase(), Phase::Idle { .. }) {
            return Err(DriverError::Text(format!(
                "agent \"{}\" already has active work",
                self.io.session_id()
            )));
        }
        // The window marker is the single maintenance fact both forms
        // share: an open remote window means a remote job owns the loop,
        // and this in-process form must refuse just like the wire face.
        if self.io.mailbox().window_active() {
            return Err(DriverError::Text(format!(
                "agent \"{}\" already has active work",
                self.io.session_id()
            )));
        }
        let Phase::Idle { last_turn } = *self.state.machine().phase() else {
            unreachable!("the idle check above holds");
        };
        // Register a local window so a concurrent wire `begin` (and the
        // poll/end faces) sees this job as the active maintenance; the
        // token is never observed outside this call.
        let token = self
            .io
            .mailbox()
            .maintenance_begin(self.io.session_id().as_str())
            .expect("the idle checks above hold");
        self.state.machine_mut().commit(Phase::Maintenance {
            abort: AbortLatch::new(),
            last_turn,
            wake_requested: false,
        });
        // The entry doubles as a command application point: a wake queued
        // before the job latches behind the maintenance phase exactly as
        // dsh's synchronous send would.
        self.apply_commands();
        let result = {
            let Phase::Maintenance { abort, .. } = self.state.machine_mut().phase_mut() else {
                unreachable!("committed above");
            };
            job(abort)
        };
        let (cause, wake_requested, last_turn) = match self.state.machine().phase() {
            Phase::Maintenance {
                abort,
                last_turn,
                wake_requested,
            } => (abort.aborted_cause().cloned(), *wake_requested, *last_turn),
            _ => unreachable!("the job cannot leave the maintenance phase"),
        };
        let disposed = matches!(cause, Some(CancelCause::Disposed));
        if !disposed && wake_requested && self.state.inbox().has_pending() {
            self.state
                .machine_mut()
                .commit_handoff(Phase::Idle { last_turn });
            let _ = self.io.mailbox().maintenance_end(&token);
            self.wake_driver(false);
            return result;
        }
        self.state.machine_mut().commit(Phase::Idle { last_turn });
        // Drop the local window; the phase is already converged, so the
        // convergence rider is not needed.
        let _ = self.io.mailbox().maintenance_end(&token);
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
        while let Some(command) = self.io.mailbox().pop_command() {
            self.apply_one_command(command);
            self.io.mailbox().command_applied();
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
            // Clears every pending inbox occurrence (the dsh
            // `agent.inbox.clear()` carrier).
            InboundCommand::ClearInbox => {
                let result = self.state.inbox_mut().clear().map_err(DriverError::Inbox);
                if let Err(error) = result {
                    drop(self.throw_error(error));
                }
            }
            // Prepends one input at the head of an inbox queue (the dsh
            // `agent.inbox.prepend` closure face). A duplicate id already
            // pending in either queue is skipped (dsh `restoreOtherClaimed`);
            // `wakeup` starts a turn when the loop is idle.
            InboundCommand::PrependInput {
                target,
                message,
                wakeup,
            } => {
                let waking_after_abort = wakeup && self.non_idle_aborted();
                let already_pending = fr_wire::inbox::message_id(&message)
                    .is_some_and(|id| self.state.inbox().contains(id));
                if !already_pending {
                    let result = self
                        .state
                        .inbox_mut()
                        .prepend(target, message)
                        .map_err(DriverError::Inbox);
                    if let Err(error) = result {
                        drop(self.throw_error(error));
                        return;
                    }
                }
                if wakeup {
                    self.wake_driver(waking_after_abort);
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
                let Some(existing) = self.pending_message(item_id).cloned() else {
                    return Ok(());
                };
                self.state
                    .inbox_mut()
                    .replace(item_id, rewrite_content(&existing, &content))
                    .map_err(DriverError::Inbox)?;
            }
            InboxMutateAction::Remove => {
                self.state
                    .inbox_mut()
                    .remove(item_id)
                    .map_err(DriverError::Inbox)?;
            }
            InboxMutateAction::Steer => {
                let Some(existing) = self.pending_message(item_id).cloned() else {
                    return Ok(());
                };
                if self.state.machine().status() != crate::phase::AgentStatus::Running
                    || !self
                        .state
                        .inbox()
                        .next_turn()
                        .iter()
                        .any(|message| crate::inbox::message_id(message) == Some(item_id))
                {
                    return Ok(());
                }
                let events = self
                    .state
                    .inbox_mut()
                    .steer(item_id, &existing)
                    .map_err(DriverError::Inbox)?;
                self.state.inbox_mut().apply_committed(&events)?;
            }
        }
        Ok(())
    }
    /// The pending message the folded inbox holds for one id, if any.
    pub(super) fn pending_message(&self, item_id: &fr_wire::ids::MessageId) -> Option<&Message> {
        self.state
            .inbox()
            .next_turn()
            .iter()
            .chain(self.state.inbox().next_step().iter())
            .find(|message| crate::inbox::message_id(message) == Some(item_id))
    }
    /// Mirrors an open remote maintenance window into the driver's phase
    /// machine (the idle arm only): the window and the `Running` commit
    /// serialize on the shell's window marker, so a window opened during
    /// the begin/running race still lands the maintenance phase before
    /// any queued command applies.
    pub(super) fn sync_window(&mut self) {
        if !self.io.mailbox().window_active() {
            return;
        }
        if let Phase::Idle { last_turn } = *self.state.machine().phase() {
            self.state.machine_mut().commit(Phase::Maintenance {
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
        } = *self.state.machine().phase()
        else {
            return;
        };
        let cause = latch.aborted_cause().cloned();
        let disposed = matches!(cause, Some(CancelCause::Disposed));
        if !disposed && wake_requested && self.state.inbox().has_pending() {
            self.state
                .machine_mut()
                .commit_handoff(Phase::Idle { last_turn });
            self.wake_driver(false);
            return;
        }
        self.state.machine_mut().commit(Phase::Idle { last_turn });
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
        self.state
            .inbox_mut()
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
        self.io.mailbox().clear_cancel_pending();
        if !keep_inbox {
            self.state.inbox_mut().clear().map_err(DriverError::Inbox)?;
            self.set_wake_requested(false);
        }
        self.arm_latch(cause);
        // A cancel during a maintenance window arms the window's shared
        // abort flag (the dsh job signal's wire face): the remote job's
        // poll observes it and aborts its in-flight summarization. The
        // flag arms whether or not the driver has mirrored the window
        // into the phase machine yet.
        if self.io.mailbox().window_active() {
            self.io.mailbox().mark_window_aborted();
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
        let mailbox = self.io.mailbox_handle();
        mailbox.with_turn_transition(|| {
            // Mirror a fresh remote window before the idle arm runs, so a
            // send racing the window latches behind maintenance instead of
            // opening a running phase beside it.
            self.sync_window();
            if !matches!(self.state.machine().phase(), Phase::Idle { .. }) {
                let disposed = matches!(self.abort_cause(), Some(CancelCause::Disposed));
                let latching = matches!(self.state.machine().phase(), Phase::Maintenance { .. });
                if !disposed && (latching || wake_after_abort) {
                    self.set_wake_requested(true);
                }
                return;
            }
            self.state.request_kick();
            let Phase::Idle { last_turn } = *self.state.machine().phase() else {
                unreachable!("the idle check above holds");
            };
            self.state.machine_mut().commit(Phase::Running {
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
        } = self.state.machine().phase()
        {
            let (turn, wake_requested) = (*turn, *wake_requested);
            if wake_requested && self.state.inbox().has_pending() {
                // The wake handoff: publish no transient Idle — the
                // queued turn re-enters Running immediately, so the
                // whenIdle mirror cannot settle between the turns (the
                // settlement-notice turn must run to its end).
                self.state
                    .machine_mut()
                    .commit_handoff(Phase::Idle { last_turn: turn });
                self.wake_driver(false);
                return;
            }
            self.state
                .machine_mut()
                .commit(Phase::Idle { last_turn: turn });
        }
    }
    /// One dsh `throwIfAborted` site: apply queued commands, fold an
    /// observed shutdown into a disposed cancel (the in-thread stand-in
    /// for dsh's factory-ownership abort), then surface a latched cause.
    pub(super) fn poll(&mut self) -> Result<(), DriverError> {
        self.apply_commands();
        if self.io.mailbox().is_shutdown() {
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
        let (turn, step) = match self.state.machine().phase() {
            Phase::Running { turn, step, .. } => (*turn, *step),
            Phase::Idle { last_turn } | Phase::Maintenance { last_turn, .. } => (*last_turn, 0),
        };
        // The emission-time log tail is the max of the two in-thread
        // writers (the driver's committed turns/steps and the inbox
        // splices) — the Q4B `seq` fact the consumer anchors atOffset on.
        self.io.events().emit_error(&ErrorPayload {
            session_id: self.io.session_id().as_str().to_owned(),
            turn,
            step,
            error: turn_failure(error),
            seq: self.journal.last_seq().max(self.state.inbox().last_seq()),
        });
    }
    pub(super) fn non_idle_aborted(&self) -> bool {
        self.abort_cause().is_some()
    }
    pub(super) fn abort_cause(&self) -> Option<CancelCause> {
        match self.state.machine().phase() {
            Phase::Idle { .. } => None,
            Phase::Maintenance { abort, .. } | Phase::Running { abort, .. } => {
                abort.aborted_cause().cloned()
            }
        }
    }
    pub(super) fn arm_latch(&mut self, cause: CancelCause) {
        match self.state.machine_mut().phase_mut() {
            Phase::Idle { .. } => {}
            Phase::Maintenance { abort, .. } | Phase::Running { abort, .. } => abort.abort(cause),
        }
    }
    pub(super) const fn set_wake_requested(&mut self, value: bool) {
        if let Some(wake_requested) = self.wake_requested_slot() {
            *wake_requested = value;
        }
    }
    pub(super) const fn wake_requested_slot(&mut self) -> Option<&mut bool> {
        match self.state.machine_mut().phase_mut() {
            Phase::Idle { .. } => None,
            Phase::Maintenance { wake_requested, .. } | Phase::Running { wake_requested, .. } => {
                Some(wake_requested)
            }
        }
    }
    /// The running position, with dsh's verbatim refusal for the caller
    /// that supplied one.
    pub(super) fn running_position(&self, refusal: &str) -> Result<(u64, u64), DriverError> {
        match self.state.machine().phase() {
            Phase::Running { turn, step, .. } => Ok((*turn, *step)),
            _ => Err(DriverError::Text(format!(
                "agent \"{}\": {refusal}",
                self.io.session_id()
            ))),
        }
    }

    #[cfg(test)]
    pub(super) fn set_skills(&mut self, skills: Box<dyn SkillPreStep>) {
        self.seams.set_skills(skills);
    }
}

#[cfg(test)]
mod test_support;

#[cfg(test)]
mod tests_loop;

#[cfg(test)]
mod tests_instructions;

#[cfg(test)]
mod tests_dispatch_retry;

#[cfg(test)]
mod tests_request_seed;
