use super::LoopDriver;
use super::tool_dispatch::ToolGroup;
use super::{
    DriverError, GroupOutcome, GroupState, PlannedCall, ToolCallView, ToolExecutionMode, ToolSlot,
};

impl LoopDriver {
    /// Schedules one assistant step's tool calls (dsh
    /// `executeToolCalls`): exclusive calls form barriers, parallel
    /// calls use a bounded rolling pool and are reclassified before
    /// start; abort records synthetic results for skipped calls.
    ///
    /// # Errors
    ///
    /// Returns the tool scheduling, settlement, or durable-append refusal.
    pub(super) fn execute_tool_calls(
        &mut self,
        turn: u64,
        step: u64,
        tool_calls: &[ToolCallView],
    ) -> Result<bool, DriverError> {
        let planned = self.tool_group().plan(tool_calls);
        let mut next = 0;
        let mut concluded = false;
        while next < planned.len() {
            // Commit before classifying again so registry changes affect
            // unstarted calls.
            let mode = {
                let mut group = self.tool_group();
                group.execution_mode(&planned[next])
            };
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
                    self.tool_group().append_skipped(turn, step, call)?;
                }
                return Ok(concluded);
            }
        }
        Ok(concluded)
    }

    /// Runs one exclusive barrier or parallel pool (dsh `runGroup`).
    ///
    /// # Errors
    ///
    /// Returns the tools-face, inbox, or durable-append refusal.
    pub(in crate::driver) fn run_group(
        &mut self,
        turn: u64,
        step: u64,
        group: &[PlannedCall],
        mode: ToolExecutionMode,
    ) -> Result<GroupOutcome, DriverError> {
        let max_parallel = self.io.max_parallel_tool_calls();
        // The config contract (`dsh maxParallelToolCalls` zod `min(1)`,
        // agent-loop/src/index.ts:346) is enforced loudly at every read:
        // a zero cap would start no call ever and the group would
        // conclude with nothing consumed.
        if max_parallel == 0 {
            return Err(DriverError::Text(
                "max-parallel-tool-calls must be at least 1".to_owned(),
            ));
        }
        let aborted = self.abort_cause().is_some();
        let mut state = GroupState {
            slots: group.iter().map(|_| None).collect(),
            call_seqs: group.iter().map(|_| None).collect(),
            in_flight: Vec::new(),
            next_to_start: 0,
            committed: 0,
            started: 0,
            aborted,
            cancelled: false,
            concluded: false,
        };
        self.tool_group_with(max_parallel)
            .fill(turn, step, group, mode, &mut state, aborted)?;
        while !state.in_flight.is_empty() {
            self.io.events().flush_stream_mirror();
            self.io.mailbox().wait_step();
            self.apply_commands();
            let aborted = self.abort_cause().is_some();
            if aborted {
                state.aborted = true;
                // Cancel every started call's registry signal before the
                // settle drain: tools bodies (PTC run_code, shell waits)
                // must not keep running for their natural duration.
                self.tool_group_with(max_parallel).cancel_calls(&mut state);
            }
            for (call_id, settlement) in self
                .seams
                .tools_mut()
                .settled()
                .map_err(DriverError::Tool)?
            {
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
            self.tool_group_with(max_parallel)
                .commit_ready(turn, step, group, &mut state, aborted)?;
            let aborted = self.abort_cause().is_some();
            if aborted {
                state.aborted = true;
                self.tool_group_with(max_parallel).cancel_calls(&mut state);
            }
            self.tool_group_with(max_parallel)
                .fill(turn, step, group, mode, &mut state, aborted)?;
        }
        if state.aborted {
            // Started calls and accepted context settle first; every
            // remaining model call then receives an ordered synthetic
            // result before the turn aborts.
            for call in &group[state.started..] {
                self.tool_group().append_skipped(turn, step, call)?;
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

    fn tool_group(&mut self) -> ToolGroup<'_> {
        let max_parallel = self.io.max_parallel_tool_calls();
        self.tool_group_with(max_parallel)
    }

    fn tool_group_with(&mut self, max_parallel: usize) -> ToolGroup<'_> {
        let current_route = self.state.current_route();
        let tool_step = self.state.current_tool_step();
        let (inbox, touched_paths) = self.state.inbox_and_touched_mut();
        ToolGroup::new(
            self.seams.tools_mut(),
            &mut self.journal,
            inbox,
            touched_paths,
            self.io.next_id_ref(),
            current_route,
            tool_step,
            max_parallel,
        )
    }
}
