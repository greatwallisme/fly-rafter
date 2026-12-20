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

use crate::agent_events::{EVENT_PRE_STEP, EVENT_REQUEST_ERROR};
use crate::plugin_shell::InboxMutateAction;

mod types;
pub(crate) use types::llm_error;
use types::{
    AdmissionInputs, EnterStep, GroupOutcome, GroupState, PlannedCall, PreparedStep, RequestBuild,
    StepEndReason, ToolSlot, TurnFlow, request_proposal, to_wire_config, turn_failure,
};
pub use types::{
    AgentOptions, DrainedGeneration, DriverDeps, DriverError, InstructionsBridge, LlmFace,
    PreparedCall, PromptAssembly, RestoreView, SessionReads, SkillPreStep, SystemPromptFace,
    TOOL_ABORTED_BEFORE_DISPATCH, ToolExecution, ToolExecutionMode, ToolExecutionResult,
    ToolPrepared, ToolSettlement, ToolsFace,
};
mod loop_engine;
pub use loop_engine::LoopDriver;
mod instruction_flow;
#[cfg(test)]
use instruction_flow::split_after_claimed_batch;
use instruction_flow::{
    ToolCallView, assistant_message, developer_message, is_runtime_context_message,
    is_user_message, rewrite_content, tool_call_views, tool_result_message, touched_path,
};
mod retry;
use retry::{AttemptEnd, RetryRuling};
mod tool_dispatch;
mod turn_boundary;

#[cfg(test)]
mod test_support;

#[cfg(test)]
mod tests_loop;

#[cfg(test)]
mod tests_instructions;

#[cfg(test)]
mod tests_dispatch_retry;
