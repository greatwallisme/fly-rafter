#![cfg_attr(
    not(feature = "plugin"),
    allow(
        dead_code,
        unused_imports,
        reason = "the DSO export shell is gated off for rlib consumers"
    )
)]
// Rust guideline compliant 2026-10-29
//! The dylib artifact shell: descriptor, activation wiring, and the
//! export table (the fr-shell judgment shape).
//!
//! The activation sequence declares the durable change event type,
//! grants the two consumers, reads the mounted shell's default mode,
//! registers the two prompt sections, the `workingDirectory`
//! projection, and the two tools — any refusal declines the activation
//! fail-closed (a half-wired tools fabric must not exist).

mod host_link;
pub use host_link::HostLink;
mod state;
pub use state::BuiltinState;
use state::{
    ProjectionCells, ProjectionChanges, ProjectionState, SessionEventHeaderMirror,
    SessionEventMirror,
};
mod wire_seams;
use wire_seams::{WirePresentSeams, WireSeams};
mod remote_fs;
use remote_fs::{WireRemoteFs, WireStandingPolicy};
mod goal_and_plan;
use goal_and_plan::{
    WireGoalSeams, WirePlanSeams, WireSessionAppend, answer_via_endpoints, serve_goal,
    serve_plan_mode,
};
mod interactions;
use interactions::serve_user_questions;
mod session_query_registrations;
use session_query_registrations::WireSessionQuery;
pub use session_query_registrations::{
    session_event_read_registration, session_event_search_registration,
    session_event_trace_registration, session_search_registration, session_trace_registration,
};
mod tool_registrations;
use tool_registrations::register_tools;
mod projections;
use projections::register_projection;

pub use tool_registrations::{
    apply_patch_registration, ask_user_question_registration, cordis_inspect_registration,
    create_goal_registration, exit_plan_mode_registration, get_goal_registration,
    job_kill_registration, job_list_registration, job_output_registration,
    load_workspace_dependencies_registration, persistent_bash_registration,
    persistent_pwsh_registration, plugin_manager_registration, present_registration,
    schedule_create_registration, schedule_create_registration_with, schedule_edit_registration,
    schedule_list_registration, schedule_view_registration, skill_registration,
    terminal_close_registration, terminal_list_registration, terminal_open_registration,
    terminal_read_registration, terminal_send_registration, terminal_send_registration_with,
    terminal_signal_registration, todo_write_registration, update_goal_registration,
    web_fetch_registration, web_search_registration,
};
mod activation;
#[cfg(feature = "plugin")]
pub use activation::DOUGONG_PLUGIN_EXPORTS;
pub(crate) use activation::WebSection;
#[cfg(test)]
pub(crate) use activation::prompt_sections;
pub use activation::{
    EV_INBOX_CLAIMED, EV_JOB_SETTLED, EV_SESSION_CREATED, EV_SESSION_DISPOSED, EV_SESSION_EVENT,
    EVENT_AGENT_CREATED, EVENT_INBOX_CLAIMED, EVENT_JOB_SETTLED, EVENT_SESSION_CREATED,
    EVENT_SESSION_DISPOSED, EVENT_SESSION_EVENT, PLUGIN_NAME,
};
use activation::{
    RegistrationRow, build_web_runtime, declare_change_event, emit_web_providers_changed,
    read_default_mode, register_finalize_listeners, register_plan_policy_section,
    register_sections, register_sidechat_policy_section, register_spill_listeners, step,
    watch_release_targets,
};

/// Refreshes the `schedule_create` registration's `target` description.
///
/// The help names the Host schedule service's effective `new`-target
/// spacing (dsh computes it from `ctx.schedule.deliveryLimits()` at
/// registration; fr's tools-builtin activates before the schedule service
/// grants the forwarding link, so the schedule service pushes the limits
/// after its grant). Answers `None` when the registry refuses either step.
#[must_use]
pub fn refresh_schedule_create(link: &HostLink, new_session_interval_seconds: i64) -> Option<()> {
    let unregister = serde_json::to_vec(&serde_json::json!({ "id": "schedule_create" })).ok()?;
    step(
        link,
        fr_wire::services::tools::SERVICE_NAME,
        fr_wire::services::tools::METHOD_UNREGISTER,
        &unregister,
    )?;
    let registration = schedule_create_registration_with(new_session_interval_seconds);
    let bytes = serde_json::to_vec(&registration).ok()?;
    if step(
        link,
        fr_wire::services::tools::SERVICE_NAME,
        fr_wire::services::tools::METHOD_REGISTER,
        &bytes,
    )
    .is_some()
    {
        return Some(());
    }
    // Restore a working registration rather than leaving the tool absent
    // when the refreshed row is refused.
    let fallback = serde_json::to_vec(&schedule_create_registration()).ok()?;
    step(
        link,
        fr_wire::services::tools::SERVICE_NAME,
        fr_wire::services::tools::METHOD_REGISTER,
        &fallback,
    )?;
    None
}

#[cfg(test)]
use activation::{
    DESCRIPTOR, call, handle_session_created, handle_session_disposed, handle_session_event, setup,
    teardown,
};
#[cfg(test)]
use activation::{SectionGates, prompt_sections_with};
#[cfg(test)]
use interactions::{serve_user_questions_answer, serve_user_questions_wait_status};

#[cfg(test)]
mod answerer_tests;
#[cfg(test)]
mod extra_tests;
#[cfg(test)]
mod plan_tests;
#[cfg(test)]
mod projection_cache_tests;
#[cfg(test)]
mod tests;
