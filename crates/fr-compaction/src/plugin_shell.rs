//! The C-ABI dylib plugin shell (PRD 4.5): fr-compaction's artifact
//! surface over the dougong dynamic channel.
//!
//! Kernel-family edge: this module (and the [`HostLink`] wrapper) are
//! the only `dougong-abi` consumers; the rest of the crate stays a plain
//! rlib.
//!
//! The shell provides the `'compaction'` service: the compact-now arm
//! (the dsh `compactNow` / `/compact` behavior face) and the two spill
//! callback endpoints, plus the describe echo. The compact-now job runs
//! inside the caller's frame over the agent service's remote maintenance
//! window (the dsh `runMaintenance` admission split across the
//! BEGIN/POLL/END faces; the Q2=2 cancellation ruling): a `require`
//! frame re-entering the loop's own job callback would deterministically
//! refuse (`STATUS_REENTRANCY`), and a push-style abort would arrive
//! only after the job finished.
//!
//! The four automatic-compaction listeners mount as kernel listeners
//! (the dsh `ctx.on` faces; the 2026-11-02 ruling: each plugin
//! self-registers, the loop stays lean). Both waterfall listeners pass
//! through the CPS protocol: the dsh pre-step listener always calls
//! `next()` after its work, and the request-error listener either rules
//! `{kind: 'retry'}` (a short-circuit chain value) or defers like the
//! rest of the chain.
//!
//! The `auto` config gate mirrors the dsh registration gate: the kernel
//! delivers declared events unconditionally, so the handlers consult
//! the resolved flag where the dsh plugin would not have registered.
//!
//! The summary-error recovery hook dispatches `compaction/summary-error`
//! through the plugin-owned relay thread: an on-event (or call) foreign
//! entry may not originate a dispatch (deterministic
//! `STATUS_REENTRANCY`), so the recovery wait blocks on the relay's
//! reply while the dispatch runs on the relay's clean stack.
//!
//! Thread discipline: the relay and the startup sweep are the only
//! plugin-owned threads; `teardown` joins them before returning (vtable
//! calls after `teardown` are documented undefined behavior).

#[cfg(test)]
use dougong_abi::MODE_WATERFALL;
pub use fr_wire::services::compaction::{METHOD_COMPACT_NOW, METHOD_DESCRIBE, SERVICE_NAME};

mod host_link;
pub use host_link::HostLink;
mod state;
pub use state::ShellState;
use state::{
    DisposedMirror, FailureFacts, HeaderOnlyView, ModelSelectionMirror, PreStepMirror, Relay,
    RemoteMeter, RequestFinishMirror, SessionEventMirror, SpillEnterFacts, SpillEnterMirror,
    SpillExitMirror, SpillLogEnterMirror, SpillLogExitMirror, StatusMirror, SummaryErrorEvent,
};
mod maintenance;
use maintenance::{MaintenanceWindow, WindowAbortProbe, now_ms, serve_compact_now, signed_cutoff};
mod spill;
use spill::{SpillArm, serve_spill_endpoint};
mod event_service;
pub use event_service::{
    EV_DISPOSED, EV_PRE_STEP, EV_REQUEST_FINISH, EV_SESSION_EVENT, EV_STATUS, handle_pre_step,
    handle_request_finish, handle_session_disposed, handle_session_event, handle_status,
};
use event_service::{RecoverHook, SummarizeHook, on_event, on_next, route_of};
mod activation;
pub use activation::{DOUGONG_PLUGIN_EXPORTS, PLUGIN_NAME, dispatch};
use activation::{log_info, log_warn, log_warn_global, run_startup_sweep};

#[cfg(test)]
use activation::{DESCRIPTOR, declare_events};
#[cfg(test)]
use maintenance::{WindowGuard, maintenance_begin};
#[cfg(test)]
use spill::spill_failure_notice;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_model_switch;
#[cfg(test)]
mod tests_seed;
