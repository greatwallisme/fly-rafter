// Rust guideline compliant 2026-12-21
//! The loop driver's owned state groups.
//!
//! `LoopDriver` composes these four owners; sibling driver modules never
//! receive the driver or these structs directly — they operate on narrow
//! context structs defined in their own modules. Only the loop-engine
//! implementation modules (children of `loop_engine`) reach the fields.

use super::super::types::EventSink;
use super::super::{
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
    pub(super) session_id: SessionId,
    pub(super) options: AgentOptions,
    pub(super) mailbox: Arc<SessionMailbox>,
    pub(super) events: Arc<AgentEvents>,
    pub(super) clock: Box<dyn Fn() -> i64 + Send>,
    pub(super) next_id: Box<dyn Fn() -> MessageId + Send>,
    pub(super) max_parallel_tool_calls: Box<dyn Fn() -> usize + Send>,
    pub(super) emit_user_admitted: Box<dyn Fn(&str) + Send>,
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
    pub(super) fn commit<T: Serialize>(
        &mut self,
        type_name: &str,
        data: &T,
        surface_op: Option<&SurfaceOp>,
        source_event_seqs: Option<&[SessionSeq]>,
    ) -> Result<SessionEvent, DriverError> {
        let value =
            serde_json::to_value(data).map_err(|error| DriverError::Text(error.to_string()))?;
        self.append_event(type_name, &value, surface_op, source_event_seqs)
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
            let data = match &event.data {
                SessionEventData::ToolResult(data) => serde_json::to_value(data)
                    .map_err(|error| DriverError::Text(error.to_string()))?,
                _ => continue,
            };
            let seqs = event.source_event_seqs.clone();
            self.commit(
                event_type::TOOL_RESULT,
                &data,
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
        self.last_seq = event.seq.get();
        self.runtime_context.observe(&event);
        if let Some(recovery) = &mut self.step_recovery {
            recovery.observe(&event);
        }
        Ok(event)
    }
}

/// The turn/step state machine, inbox, and per-attempt bookkeeping.
pub(super) struct TurnState {
    pub(super) machine: PhaseMachine,
    pub(super) inbox: LoopInbox,
    pub(super) touched_paths: Vec<String>,
    pub(super) request_header_logged: bool,
    pub(super) request_surface_generation: u64,
    pub(super) assistant_attempt_counter: u64,
    pub(super) assistant_stream_revision: Arc<AtomicU64>,
    pub(super) kick_pending: bool,
    pub(super) current_route: Option<ToolRoute>,
}

/// The external service faces injected into one driver.
pub(super) struct Seams {
    pub(super) reads: Box<dyn SessionReads>,
    pub(super) prompt: Box<dyn SystemPromptFace>,
    pub(super) llm: Box<dyn LlmFace>,
    pub(super) tools: Box<dyn ToolsFace>,
    pub(super) instructions: Option<Box<dyn InstructionsBridge>>,
    pub(super) skills: Option<Box<dyn SkillPreStep>>,
}
