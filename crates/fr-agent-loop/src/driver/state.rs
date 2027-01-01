// Rust guideline compliant 2026-12-21
//! The loop driver's owned state groups.
//!
//! `LoopDriver` composes these four owners. Their fields are private: the
//! loop-engine implementation modules reach state only through the focused
//! methods below, so ownership and mutation points stay explicit instead of
//! relying on sibling-module field conventions.

use super::types::EventSink;
use super::{
    AgentOptions, DriverError, InstructionsBridge, LlmFace, SessionReads, SkillPreStep,
    SystemPromptFace, ToolsFace,
};
use crate::agent_events::AgentEvents;
use crate::loop_inbox::LoopInbox;
use crate::phase::PhaseMachine;
use crate::plugin_shell::SessionMailbox;
use crate::runtime_context::RuntimeContextProjection;
use crate::session_client::SessionClient;
use fr_session::repair::ToolCallRecovery;
use fr_tools::types::ToolRoute;
use fr_wire::SessionSeq;
use fr_wire::event::AppendOp;
use fr_wire::event::EpochHeader;
use fr_wire::event::SessionEvent;
use fr_wire::event::SessionEventData;
use fr_wire::event::SurfaceOp;
use fr_wire::event::event_type;
use fr_wire::ids::MessageId;
use fr_wire::ids::SessionId;
use serde::Serialize;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

/// Session identity, transport faces, and the injected runtime closures.
pub(super) struct SessionIo {
    session_id: SessionId,
    options: AgentOptions,
    mailbox: Arc<SessionMailbox>,
    events: Arc<AgentEvents>,
    clock: Box<dyn Fn() -> i64 + Send>,
    next_id: Box<dyn Fn() -> MessageId + Send>,
    max_parallel_tool_calls: Box<dyn Fn() -> usize + Send>,
    emit_user_admitted: Box<dyn Fn(&str) + Send>,
}

impl SessionIo {
    #[expect(
        clippy::too_many_arguments,
        reason = "the session IO group owns the injected closures and transport faces in one place"
    )]
    pub(super) fn new(
        session_id: SessionId,
        options: AgentOptions,
        mailbox: Arc<SessionMailbox>,
        events: Arc<AgentEvents>,
        clock: Box<dyn Fn() -> i64 + Send>,
        next_id: Box<dyn Fn() -> MessageId + Send>,
        max_parallel_tool_calls: Box<dyn Fn() -> usize + Send>,
        emit_user_admitted: Box<dyn Fn(&str) + Send>,
    ) -> Self {
        Self {
            session_id,
            options,
            mailbox,
            events,
            clock,
            next_id,
            max_parallel_tool_calls,
            emit_user_admitted,
        }
    }

    pub(super) const fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    pub(super) const fn options(&self) -> &AgentOptions {
        &self.options
    }

    pub(super) fn mailbox(&self) -> &SessionMailbox {
        self.mailbox.as_ref()
    }

    pub(super) fn mailbox_handle(&self) -> Arc<SessionMailbox> {
        Arc::clone(&self.mailbox)
    }

    pub(super) fn events(&self) -> &AgentEvents {
        self.events.as_ref()
    }

    pub(super) fn events_handle(&self) -> Arc<AgentEvents> {
        Arc::clone(&self.events)
    }

    pub(super) fn clock(&self) -> i64 {
        (self.clock)()
    }

    pub(super) fn next_id(&self) -> MessageId {
        (self.next_id)()
    }

    pub(super) fn next_id_ref(&self) -> &(dyn Fn() -> MessageId + Send) {
        self.next_id.as_ref()
    }

    pub(super) fn max_parallel_tool_calls(&self) -> usize {
        (self.max_parallel_tool_calls)()
    }

    pub(super) fn emit_user_admitted(&self, session_id: &str) {
        (self.emit_user_admitted)(session_id);
    }
}

/// The durable commit log and its two observation projections.
pub(super) struct Journal {
    client: SessionClient,
    runtime_context: RuntimeContextProjection,
    last_seq: u64,
    step_recovery: Option<ToolCallRecovery>,
}

impl Journal {
    pub(super) const fn new(
        client: SessionClient,
        runtime_context: RuntimeContextProjection,
        last_seq: u64,
    ) -> Self {
        Self {
            client,
            runtime_context,
            last_seq,
            step_recovery: None,
        }
    }

    pub(super) const fn last_seq(&self) -> u64 {
        self.last_seq
    }

    pub(super) const fn runtime_context(&self) -> &RuntimeContextProjection {
        &self.runtime_context
    }

    pub(super) fn clear_step_recovery(&mut self) {
        self.step_recovery = None;
    }

    pub(super) fn begin_step_recovery(&mut self, recovery: ToolCallRecovery) {
        self.step_recovery = Some(recovery);
    }

    /// Commits one typed event through the journal observer chain.
    ///
    /// # Errors
    ///
    /// Returns the session-client append failure.
    pub(super) fn commit<T: Serialize + ?Sized>(
        &mut self,
        type_name: &str,
        data: &T,
        surface_op: Option<&SurfaceOp>,
        source_event_seqs: Option<&[SessionSeq]>,
    ) -> Result<SessionEvent, DriverError> {
        let event = self
            .client
            .append_typed(type_name, data, surface_op, source_event_seqs)?;
        Ok(self.observe_committed(event))
    }

    fn observe_committed(&mut self, event: SessionEvent) -> SessionEvent {
        self.last_seq = event.seq.get();
        self.runtime_context.observe(&event);
        if let Some(recovery) = &mut self.step_recovery {
            recovery.observe(&event);
        }
        event
    }

    /// Appends the recovery results for a failed step's unanswered tool
    /// calls (dsh the catch-block `toolRecovery.results()` loop).
    ///
    /// # Errors
    ///
    /// Returns the recovery-fold or durable-append failure.
    pub(super) fn recover_step_results(&mut self) -> Result<(), DriverError> {
        let Some(recovery) = self.step_recovery.take() else {
            return Ok(());
        };
        for event in recovery
            .results()
            .map_err(|error| DriverError::Text(error.to_string()))?
        {
            let SessionEventData::ToolResult(data) = &event.data else {
                continue;
            };
            let seqs = event.source_event_seqs.clone();
            self.commit(
                event_type::TOOL_RESULT,
                data,
                Some(&SurfaceOp::Append(AppendOp)),
                seqs.as_deref(),
            )?;
        }
        Ok(())
    }
}

impl EventSink for Journal {
    fn append_event(
        &mut self,
        type_name: &str,
        data: &serde_json::Value,
        surface_op: Option<&SurfaceOp>,
        source_event_seqs: Option<&[SessionSeq]>,
    ) -> Result<SessionEvent, DriverError> {
        let event = self
            .client
            .append(type_name, data, surface_op, source_event_seqs)?;
        Ok(self.observe_committed(event))
    }
}

/// The turn/step state machine, inbox, and per-attempt bookkeeping.
#[expect(
    clippy::struct_excessive_bools,
    reason = "the turn state mirrors independent one-shot flags from the dsh driver; folding them into enums would obscure the transitions"
)]
pub(super) struct TurnState {
    machine: PhaseMachine,
    inbox: LoopInbox,
    touched_paths: Vec<String>,
    request_header_logged: bool,
    persisted_header_loaded: bool,
    persisted_header: Option<EpochHeader>,
    tool_history_unneeded: bool,
    request_surface_generation: u64,
    assistant_attempt_counter: u64,
    assistant_stream_revision: Arc<AtomicU64>,
    kick_pending: bool,
    current_route: Option<ToolRoute>,
    /// The selection this step's requests run under (dsh
    /// `selection.assembled`): the pre-step snapshot every attempt of the
    /// step reuses, so a `SET_OPTIONS` landing mid-step applies from the
    /// next step and never splits the admitted notice from the request.
    assembled_options: AgentOptions,
    /// Whether that selection came from the Session's recorded
    /// model-selection state (dsh `AgentModel.current()`): authoritative,
    /// so a missing effort means the provider default instead of the
    /// logged header's explicit effort restored on a route-only resume.
    selection_recorded: bool,
    /// The captured model step whose declarations this step's calls admit
    /// (dsh `ToolStep`).
    current_tool_step: Option<u64>,
}

impl TurnState {
    pub(super) fn new(
        machine: PhaseMachine,
        inbox: LoopInbox,
        request_surface_generation: u64,
    ) -> Self {
        Self {
            machine,
            inbox,
            touched_paths: Vec::new(),
            request_header_logged: false,
            persisted_header_loaded: false,
            persisted_header: None,
            tool_history_unneeded: false,
            request_surface_generation,
            assistant_attempt_counter: 0,
            assistant_stream_revision: Arc::new(AtomicU64::new(0)),
            kick_pending: false,
            current_route: None,
            assembled_options: AgentOptions::default(),
            selection_recorded: false,
            current_tool_step: None,
        }
    }

    pub(super) const fn machine(&self) -> &PhaseMachine {
        &self.machine
    }

    pub(super) const fn machine_mut(&mut self) -> &mut PhaseMachine {
        &mut self.machine
    }

    pub(super) const fn inbox(&self) -> &LoopInbox {
        &self.inbox
    }

    pub(super) const fn inbox_mut(&mut self) -> &mut LoopInbox {
        &mut self.inbox
    }

    pub(super) const fn inbox_and_touched_mut(&mut self) -> (&mut LoopInbox, &mut Vec<String>) {
        (&mut self.inbox, &mut self.touched_paths)
    }

    pub(super) const fn request_header_logged(&self) -> bool {
        self.request_header_logged
    }

    pub(super) const fn mark_request_header_logged(&mut self) {
        self.request_header_logged = true;
    }

    /// Whether the cached header snapshot must be (re)read: never loaded,
    /// or lost after a `take_persisted_header` on a step that failed
    /// before restoring it while this instance already logged a header.
    ///
    /// Without the re-read every later request would fail on the stale
    /// "logged header is missing from the session read" check although
    /// the session still holds the header.
    pub(super) const fn persisted_header_missing(&self) -> bool {
        !self.persisted_header_loaded
            || (self.request_header_logged && self.persisted_header.is_none())
    }

    pub(super) const fn persisted_header(&self) -> Option<&EpochHeader> {
        self.persisted_header.as_ref()
    }

    pub(super) fn load_persisted_header(&mut self, header: Option<EpochHeader>) {
        self.persisted_header = header;
        self.persisted_header_loaded = true;
    }

    pub(super) const fn take_persisted_header(&mut self) -> Option<EpochHeader> {
        self.persisted_header.take()
    }

    pub(super) fn restore_persisted_header(&mut self, header: Option<EpochHeader>) {
        self.persisted_header = header;
        self.persisted_header_loaded = true;
    }

    pub(super) const fn tool_history_unneeded(&self) -> bool {
        self.tool_history_unneeded
    }

    pub(super) const fn set_tool_history_unneeded(&mut self, unneeded: bool) {
        self.tool_history_unneeded = unneeded;
    }

    pub(super) const fn request_surface_generation(&self) -> u64 {
        self.request_surface_generation
    }

    pub(super) const fn set_request_surface_generation(&mut self, generation: u64) {
        self.request_surface_generation = generation;
    }

    pub(super) const fn assistant_attempt_counter(&self) -> u64 {
        self.assistant_attempt_counter
    }

    pub(super) const fn next_attempt(&mut self) -> u64 {
        self.assistant_attempt_counter = self.assistant_attempt_counter + 1;
        self.assistant_attempt_counter
    }

    pub(super) const fn assistant_stream_revision(&self) -> &Arc<AtomicU64> {
        &self.assistant_stream_revision
    }

    pub(super) const fn kick_pending(&self) -> bool {
        self.kick_pending
    }

    pub(super) const fn take_kick_pending(&mut self) -> bool {
        let pending = self.kick_pending;
        self.kick_pending = false;
        pending
    }

    pub(super) const fn request_kick(&mut self) {
        self.kick_pending = true;
    }

    pub(super) fn set_current_route(&mut self, route: ToolRoute) {
        self.current_route = Some(route);
    }

    pub(super) fn current_route(&self) -> Option<ToolRoute> {
        self.current_route.clone()
    }

    /// Records the step's request selection snapshot (the pre-step read of
    /// the mailbox's effective options).
    pub(super) fn set_assembled_options(&mut self, options: AgentOptions) {
        self.assembled_options = options;
    }

    /// Whether the declared selection is the Session's recorded choice.
    pub(super) const fn selection_recorded(&self) -> bool {
        self.selection_recorded
    }

    /// Marks the declared selection as the Session's recorded choice.
    pub(super) const fn mark_selection_recorded(&mut self) {
        self.selection_recorded = true;
    }

    /// The selection this step's requests run under.
    pub(super) const fn assembled_options(&self) -> &AgentOptions {
        &self.assembled_options
    }

    /// Records the captured model step for this step's tool calls.
    pub(super) const fn set_current_tool_step(&mut self, step: Option<u64>) {
        self.current_tool_step = step;
    }

    /// The captured model step whose declarations this step's calls admit.
    pub(super) const fn current_tool_step(&self) -> Option<u64> {
        self.current_tool_step
    }
}

/// The external service faces injected into one driver.
pub(super) struct Seams {
    reads: Box<dyn SessionReads>,
    prompt: Box<dyn SystemPromptFace>,
    llm: Box<dyn LlmFace>,
    tools: Box<dyn ToolsFace>,
    instructions: Option<Box<dyn InstructionsBridge>>,
    skills: Option<Box<dyn SkillPreStep>>,
}

impl Seams {
    pub(super) fn new(
        reads: Box<dyn SessionReads>,
        prompt: Box<dyn SystemPromptFace>,
        llm: Box<dyn LlmFace>,
        tools: Box<dyn ToolsFace>,
        instructions: Option<Box<dyn InstructionsBridge>>,
        skills: Option<Box<dyn SkillPreStep>>,
    ) -> Self {
        Self {
            reads,
            prompt,
            llm,
            tools,
            instructions,
            skills,
        }
    }

    pub(super) fn reads_mut(&mut self) -> &mut dyn SessionReads {
        self.reads.as_mut()
    }

    pub(super) fn prompt_mut(&mut self) -> &mut dyn SystemPromptFace {
        self.prompt.as_mut()
    }

    pub(super) fn llm_mut(&mut self) -> &mut dyn LlmFace {
        self.llm.as_mut()
    }

    pub(super) fn tools_mut(&mut self) -> &mut dyn ToolsFace {
        self.tools.as_mut()
    }

    pub(super) const fn instructions_present(&self) -> bool {
        self.instructions.is_some()
    }

    pub(super) fn take_instructions(&mut self) -> Option<Box<dyn InstructionsBridge>> {
        self.instructions.take()
    }

    pub(super) fn restore_instructions(&mut self, bridge: Box<dyn InstructionsBridge>) {
        self.instructions = Some(bridge);
    }

    pub(super) fn skills_mut(&mut self) -> Option<&mut (dyn SkillPreStep + 'static)> {
        self.skills.as_deref_mut()
    }

    #[cfg(test)]
    pub(super) fn set_skills(&mut self, skills: Box<dyn SkillPreStep>) {
        self.skills = Some(skills);
    }
}
