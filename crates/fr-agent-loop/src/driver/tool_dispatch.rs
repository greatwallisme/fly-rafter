use super::types::{EventSink, append_typed_event};
use super::{
    DriverError, GroupState, PlannedCall, TOOL_ABORTED_BEFORE_DISPATCH, ToolCallView,
    ToolExecutionMode, ToolExecutionResult, ToolPrepared, ToolSlot, ToolsFace, tool_result_message,
    touched_path,
};
use crate::inbox::InboxTarget;
use crate::loop_inbox::LoopInbox;
use fr_tools::types::ToolRoute;
use fr_wire::ContentBlock;
use fr_wire::KnownContentBlock;
use fr_wire::RawObject;
use fr_wire::SessionSeq;
use fr_wire::event::AppendOp;
use fr_wire::event::SurfaceOp;
use fr_wire::event::ToolCallData;
use fr_wire::event::ToolResultData;
use fr_wire::event::ToolResultError;
use fr_wire::event::event_type;
use fr_wire::ids::MessageId;

/// The narrow state view one tool group operates on.
///
/// Scheduling owns no driver fields: the loop engine lends only the tools
/// face, event sink, inbox, touched-path buffer, id source, route stamp,
/// and parallel window.
pub(super) struct ToolGroup<'a> {
    tools: &'a mut dyn ToolsFace,
    events: &'a mut dyn EventSink,
    inbox: &'a mut LoopInbox,
    touched_paths: &'a mut Vec<String>,
    next_id: &'a dyn Fn() -> MessageId,
    current_route: Option<ToolRoute>,
    tool_step: Option<u64>,
    max_parallel: usize,
}

impl<'a> ToolGroup<'a> {
    #[expect(
        clippy::too_many_arguments,
        reason = "the group carries the step's route and tool-step facts beside the pipeline seams"
    )]
    pub(super) fn new(
        tools: &'a mut dyn ToolsFace,
        events: &'a mut dyn EventSink,
        inbox: &'a mut LoopInbox,
        touched_paths: &'a mut Vec<String>,
        next_id: &'a dyn Fn() -> MessageId,
        current_route: Option<ToolRoute>,
        tool_step: Option<u64>,
        max_parallel: usize,
    ) -> Self {
        Self {
            tools,
            events,
            inbox,
            touched_paths,
            next_id,
            current_route,
            tool_step,
            max_parallel,
        }
    }

    pub(super) fn plan(&self, tool_calls: &[ToolCallView]) -> Vec<PlannedCall> {
        tool_calls
            .iter()
            .map(|view| PlannedCall {
                id: view.id.clone(),
                name: view.name.clone(),
                raw_arguments: view.raw_arguments.clone(),
                route: self.current_route.clone(),
                tool_step: self.tool_step,
            })
            .collect()
    }

    pub(super) fn execution_mode(&mut self, call: &PlannedCall) -> ToolExecutionMode {
        self.tools.execution_mode(&call.exec())
    }

    /// Starts calls while the pool window allows (dsh `fillPool`),
    /// reclassifying later calls after ordered commits so registry
    /// changes can create a barrier.
    ///
    /// # Errors
    ///
    /// Returns the durable append or tools-face refusal.
    pub(super) fn fill(
        &mut self,
        turn: u64,
        step: u64,
        group: &[PlannedCall],
        mode: ToolExecutionMode,
        state: &mut GroupState,
        aborted: bool,
    ) -> Result<(), DriverError> {
        while !state.aborted
            && state.next_to_start < group.len()
            && state.in_flight.len() < self.max_parallel
        {
            let index = state.next_to_start;
            if index > 0
                && mode == ToolExecutionMode::Parallel
                && self.tools.execution_mode(&group[index].exec()) != ToolExecutionMode::Parallel
            {
                break;
            }
            // The durable call is appended before prepare so its result
            // can cite the seq.
            state.call_seqs[index] = Some(self.append_tool_call(turn, step, &group[index])?);
            state.started += 1;
            let exec = group[index].exec();
            match self.tools.prepare(&exec).map_err(DriverError::Tool)? {
                ToolPrepared::Dispatch { exec } => {
                    self.tools.dispatch(&exec).map_err(DriverError::Tool)?;
                    state.in_flight.push(index);
                }
                ToolPrepared::PostResult { exec, result } => {
                    state.slots[index] = Some(ToolSlot {
                        exec,
                        result,
                        needs_post: true,
                    });
                }
                ToolPrepared::FinalResult { exec, result } => {
                    state.slots[index] = Some(ToolSlot {
                        exec,
                        result,
                        needs_post: false,
                    });
                }
            }
            state.next_to_start += 1;
            self.commit_ready(turn, step, group, state, aborted)?;
            // Abort may arrive while pre-execute awaits.
            if aborted {
                state.aborted = true;
                self.cancel_calls(state);
            }
        }
        Ok(())
    }

    /// Propagates the latched abort once to every in-flight tools call.
    pub(super) fn cancel_calls(&mut self, state: &mut GroupState) {
        if !state.cancelled {
            state.cancelled = true;
            self.tools.cancel_in_flight();
        }
    }

    /// Commits settled results along the contiguous model-order prefix
    /// (dsh `commitReady`): post-result settlements finalize first, then
    /// the durable result lands with its call seq and any accepted
    /// context joins the next step boundary's inbox.
    ///
    /// # Errors
    ///
    /// Returns the tools-face settlement, inbox, or durable-append refusal.
    pub(super) fn commit_ready(
        &mut self,
        turn: u64,
        step: u64,
        group: &[PlannedCall],
        state: &mut GroupState,
        aborted: bool,
    ) -> Result<(), DriverError> {
        while state.committed < group.len() {
            let Some(slot) = state.slots[state.committed].take() else {
                break;
            };
            let call = &group[state.committed];
            let result = if slot.needs_post {
                self.tools
                    .finalize(&slot.exec, slot.result)
                    .map_err(DriverError::Tool)?
            } else {
                self.tools
                    .finish(&slot.exec, slot.result)
                    .map_err(DriverError::Tool)?
            };
            // A successful, un-aborted fs-tool touch feeds the next
            // compose (dsh the `tools/result` listener; the nested
            // execution ancestry is a Phase 18 structural absence — the
            // M1 tools face carries no parent chain to float).
            if !result.is_error
                && !aborted
                && let Some(path) = touched_path(&slot.exec)
            {
                self.touched_paths.push(path);
            }
            let call_seq =
                state.call_seqs[state.committed].expect("a started slot carries its tool/call seq");
            self.append_tool_result(turn, step, call, &result, call_seq)?;
            for context in result.additional_contexts {
                let len = i64::try_from(self.inbox.next_step().len())
                    .expect("an in-memory list length fits i64 on every supported target");
                self.inbox
                    .splice(InboxTarget::NextStep, len, 0, vec![context])
                    .map_err(DriverError::Inbox)?;
            }
            if result.concludes_turn {
                state.concluded = true;
            }
            state.committed += 1;
        }
        Ok(())
    }

    /// Appends the durable call/result pair for a model call skipped
    /// after cancellation (dsh `appendSkippedToolCall`).
    ///
    /// # Errors
    ///
    /// Returns the durable-append refusal.
    pub(super) fn append_skipped(
        &mut self,
        turn: u64,
        step: u64,
        call: &PlannedCall,
    ) -> Result<(), DriverError> {
        let call_seq = self.append_tool_call(turn, step, call)?;
        let result = ToolExecutionResult {
            content: vec![ContentBlock::Known(KnownContentBlock::Text {
                text: "Error: tool call aborted before dispatch".to_owned(),
            })],
            is_error: true,
            error: Some(ToolResultError {
                name: "AbortError".to_owned(),
                code: TOOL_ABORTED_BEFORE_DISPATCH.to_owned(),
                reason: None,
            }),
            meta: None,
            additional_contexts: Vec::new(),
            concludes_turn: false,
        };
        self.append_tool_result(turn, step, call, &result, call_seq)
    }

    /// Appends one `tool/call` and returns the seq its result must cite.
    fn append_tool_call(
        &mut self,
        turn: u64,
        step: u64,
        call: &PlannedCall,
    ) -> Result<SessionSeq, DriverError> {
        let event = append_typed_event(
            self.events,
            event_type::TOOL_CALL,
            &ToolCallData {
                turn,
                step,
                call_id: call.id.clone(),
                name: call.name.clone(),
                arguments: call.raw_arguments.clone(),
                extra: RawObject::new(),
            },
            None,
            None,
        )?;
        Ok(event.seq)
    }

    /// Appends one model-ordered result linked to its call event (dsh
    /// `appendToolResult`).
    fn append_tool_result(
        &mut self,
        turn: u64,
        step: u64,
        call: &PlannedCall,
        result: &ToolExecutionResult,
        call_seq: SessionSeq,
    ) -> Result<(), DriverError> {
        let message = tool_result_message((self.next_id)(), call, result);
        append_typed_event(
            self.events,
            event_type::TOOL_RESULT,
            &ToolResultData {
                turn,
                step,
                message,
                error: result.error.clone(),
                meta: result.meta.clone(),
                extra: RawObject::new(),
            },
            Some(&SurfaceOp::Append(AppendOp)),
            Some(&[call_seq]),
        )?;
        Ok(())
    }
}
