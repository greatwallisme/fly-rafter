use super::{
    DriverError, GroupOutcome, GroupState, LoopDriver, PlannedCall, TOOL_ABORTED_BEFORE_DISPATCH,
    ToolCallView, ToolExecutionMode, ToolExecutionResult, ToolPrepared, ToolSlot,
    tool_result_message, touched_path,
};
use crate::inbox::InboxTarget;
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

impl LoopDriver {
    /// Schedules one assistant step's tool calls (dsh
    /// `executeToolCalls`): exclusive calls form barriers, parallel
    /// calls use a bounded rolling pool and are reclassified before
    /// start; abort records synthetic results for skipped calls.
    pub(super) fn execute_tool_calls(
        &mut self,
        turn: u64,
        step: u64,
        tool_calls: &[ToolCallView],
    ) -> Result<bool, DriverError> {
        let planned: Vec<PlannedCall> = tool_calls
            .iter()
            .map(|view| PlannedCall {
                id: view.id.clone(),
                name: view.name.clone(),
                raw_arguments: view.raw_arguments.clone(),
                route: self.current_route.clone(),
            })
            .collect();
        let mut next = 0;
        let mut concluded = false;
        while next < planned.len() {
            // Commit before classifying again so registry changes affect
            // unstarted calls.
            let mode = self.tools.execution_mode(&planned[next].exec());
            let group_end = if mode == ToolExecutionMode::Parallel {
                planned.len()
            } else {
                next + 1
            };
            let outcome = self.run_group(turn, step, &planned[next..group_end], mode)?;
            next += outcome.consumed;
            if outcome.concluded {
                concluded = true;
            }
            if outcome.aborted {
                for call in &planned[next..] {
                    self.append_skipped_tool_call(turn, step, call)?;
                }
                return Ok(concluded);
            }
        }
        Ok(concluded)
    }
    /// Runs one exclusive barrier or parallel pool (dsh `runGroup`).
    pub(super) fn run_group(
        &mut self,
        turn: u64,
        step: u64,
        group: &[PlannedCall],
        mode: ToolExecutionMode,
    ) -> Result<GroupOutcome, DriverError> {
        let max_parallel = (self.max_parallel_tool_calls)();
        // The config contract (`dsh maxParallelToolCalls` zod `min(1)`,
        // agent-loop/src/index.ts:346) is enforced loudly at every read:
        // a zero cap would start no call ever and the group would
        // conclude with nothing consumed.
        if max_parallel == 0 {
            return Err(DriverError::Text(
                "max-parallel-tool-calls must be at least 1".to_owned(),
            ));
        }
        let mut state = GroupState {
            slots: group.iter().map(|_| None).collect(),
            call_seqs: group.iter().map(|_| None).collect(),
            in_flight: Vec::new(),
            next_to_start: 0,
            committed: 0,
            started: 0,
            aborted: self.abort_cause().is_some(),
            cancelled: false,
            concluded: false,
        };
        self.group_fill(turn, step, group, mode, max_parallel, &mut state)?;
        while !state.in_flight.is_empty() {
            self.events.flush_stream_mirror();
            self.mailbox.wait_step();
            self.apply_commands();
            if self.abort_cause().is_some() {
                state.aborted = true;
                // Cancel every started call's registry signal before the
                // settle drain: tools bodies (PTC run_code, shell waits)
                // must not keep running for their natural duration.
                self.cancel_group_calls(&mut state);
            }
            for (call_id, settlement) in self.tools.settled().map_err(DriverError::Tool)? {
                let Some(position) = state
                    .in_flight
                    .iter()
                    .position(|index| group[*index].id == call_id)
                else {
                    // A stale settle from an abandoned group: nothing
                    // consumes it here.
                    continue;
                };
                let index = state.in_flight.swap_remove(position);
                let exec = group[index].exec();
                state.slots[index] = Some(ToolSlot {
                    exec,
                    result: settlement.result,
                    needs_post: settlement.needs_post,
                });
            }
            self.group_commit_ready(turn, step, group, &mut state)?;
            if self.abort_cause().is_some() {
                state.aborted = true;
                self.cancel_group_calls(&mut state);
            }
            self.group_fill(turn, step, group, mode, max_parallel, &mut state)?;
        }
        if state.aborted {
            // Started calls and accepted context settle first; every
            // remaining model call then receives an ordered synthetic
            // result before the turn aborts.
            for call in &group[state.started..] {
                self.append_skipped_tool_call(turn, step, call)?;
            }
            return Ok(GroupOutcome {
                consumed: group.len(),
                aborted: true,
                concluded: state.concluded,
            });
        }
        if state.committed != state.started {
            return Err(DriverError::Text(
                "tool-call scheduler: uncommitted settled calls".to_owned(),
            ));
        }
        Ok(GroupOutcome {
            consumed: state.started,
            aborted: false,
            concluded: state.concluded,
        })
    }
    /// Starts calls while the pool window allows (dsh `fillPool`),
    /// reclassifying later calls after ordered commits so registry
    /// changes can create a barrier.
    pub(super) fn group_fill(
        &mut self,
        turn: u64,
        step: u64,
        group: &[PlannedCall],
        mode: ToolExecutionMode,
        max_parallel: usize,
        state: &mut GroupState,
    ) -> Result<(), DriverError> {
        while !state.aborted
            && state.next_to_start < group.len()
            && state.in_flight.len() < max_parallel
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
            self.group_commit_ready(turn, step, group, state)?;
            // Abort may arrive while pre-execute awaits.
            if self.abort_cause().is_some() {
                state.aborted = true;
                self.cancel_group_calls(state);
            }
        }
        Ok(())
    }
    /// Propagates the latched abort once to every in-flight tools call.
    pub(super) fn cancel_group_calls(&mut self, state: &mut GroupState) {
        if !state.cancelled {
            state.cancelled = true;
            self.tools.cancel_in_flight();
        }
    }
    /// Commits settled results along the contiguous model-order prefix
    /// (dsh `commitReady`): post-result settlements finalize first, then
    /// the durable result lands with its call seq and any accepted
    /// context joins the next step boundary's inbox.
    pub(super) fn group_commit_ready(
        &mut self,
        turn: u64,
        step: u64,
        group: &[PlannedCall],
        state: &mut GroupState,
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
                && self.abort_cause().is_none()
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
    pub(super) fn append_skipped_tool_call(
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
    pub(super) fn append_tool_call(
        &mut self,
        turn: u64,
        step: u64,
        call: &PlannedCall,
    ) -> Result<SessionSeq, DriverError> {
        let event = self.commit(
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
    pub(super) fn append_tool_result(
        &mut self,
        turn: u64,
        step: u64,
        call: &PlannedCall,
        result: &ToolExecutionResult,
        call_seq: SessionSeq,
    ) -> Result<(), DriverError> {
        let message = tool_result_message((self.next_id)(), call, result);
        self.commit(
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
