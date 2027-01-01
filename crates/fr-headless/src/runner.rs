//! The one-shot runner (the dsh `headless/src/index.ts` port over the
//! fr wire).
//!
//! Behavior contract: parse the startup row, read the task (argument or
//! stdin), resolve the Agent (fresh identity or exact adoption with the
//! four refusals plus the live refusal and the resume re-check), drive the
//! task to quiescence, stream provider reasoning to stderr (default mode),
//! flush the session, summarize the durable log for the final answer, and
//! request process exit through the `headless/exit` event. With `--json`
//! the run projects newline-delimited events instead of the final text.
//!
//! Quiescence rides the decision-46 face (the `agent/status` event stream
//! plus a non-blocking query — a blocking require would violate the
//! shell's fast-path invariant): the runner consumes its own bus queue and
//! parks on it, so the whenIdle semantics are the event-driven twin of the
//! dsh `activityDone` do-while — wait for the claim (the Running flip)
//! after a followup, then the Idle commit. The `waitForChildren` lane
//! asks the `subagents` service after every Idle commit (the dsh
//! `subagents?.waitForChildren` projection); a settled parent with no
//! progressing descendants and an unchanged seq leaves the loop, and an
//! absent or refusing service reads as "no children" (the dsh optional
//! chaining face).
//!
//! Completion is log-authoritative: collection reads the durable run
//! slice once and projects the events the advisory pump did not deliver,
//! in seq order (filling mid-slice gaps and de-duplicating), applies the
//! failure cure from that log, and summarizes the same slice. A driver
//! thread that dies without an Idle commit (an uncontained panic) parks
//! the runner forever, exactly like the dsh promise never settling —
//! containment is the driver's own contract.

#[cfg(test)]
use crate::startup::parse;
#[cfg(test)]
use fr_agent_loop::phase::AgentStatus;

mod observer;
use observer::{
    Observer, agent_settled, children_progressing, decode_read, goal_armed, live_probe, observe,
    project_event, read_total,
};
mod sinks;
pub use sinks::Faces;
use sinks::{Sinks, StderrSink, StdoutSink, summarize};
mod run_flow;
#[cfg(test)]
use observer::splice_is_canceled;
use run_flow::stdout_failed_flag;
pub use run_flow::{EXIT_EVENT, run};
#[cfg(test)]
use run_flow::{SETTLE_PROBE_BUDGET, read_total_or_shutdown, run_values, shutdown_or_error};
mod startup_flow;
pub use startup_flow::{
    BusEvent, DriveEnd, ModelSelection, RunOutcome, RunnerBus, RunnerDeps, decode_failure,
    decode_frames, decode_session_event, decode_status, run_stdio,
};
use startup_flow::{create_driver, encode, require, resolve_agent};

#[cfg(test)]
mod tests;
