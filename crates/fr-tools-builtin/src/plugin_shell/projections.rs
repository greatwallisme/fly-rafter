// Rust guideline compliant 2026-12-30
//! Projection-unit registrations for the builtin-tools activation: the five
//! self-held projections, the host-only `todoReminder` fold unit, and the
//! `sessionListMetadata` fold/view unit.

use super::HostLink;
use super::activation::step;
use serde_json::json;

/// Registers the five self-held projections — the `todos` projection
/// (stateVersion 2), the `goal` projection (stateVersion 6), the timed
/// `userQuestions` projection (stateVersion 2), the `plan` projection
/// (stateVersion 3), and `sideConversations` — plus the host-only
/// `todoReminder` fold unit, then pushes each self-held cell's initial
/// (empty-log) state through the registry's `update` face. The 3A
/// push ruling: the registration carries no fold endpoint, so the
/// registry's state-of answers the pushed cell with no fold relay (the
/// prompt-assembly ring stays cut). (The `workingDirectory` projection
/// registers in its owner plugin since 18d.)
pub(super) fn register_projection(link: &HostLink) -> Option<()> {
    for (key, version, view) in [
        (
            crate::todo::PROJECTION_KEY,
            crate::todo::STATE_VERSION,
            crate::service::METHOD_TODOS_VIEW,
        ),
        (
            crate::goal::PROJECTION_KEY,
            crate::goal::STATE_VERSION,
            crate::service::METHOD_GOAL_VIEW,
        ),
        (
            crate::user_questions::PROJECTION_KEY,
            crate::user_questions::STATE_VERSION,
            crate::service::METHOD_USER_QUESTIONS_VIEW,
        ),
        (
            crate::plan_mode::PROJECTION_KEY,
            crate::plan_mode::STATE_VERSION,
            crate::service::METHOD_PLAN_VIEW,
        ),
        (
            crate::side_conversations::PROJECTION_KEY,
            crate::side_conversations::STATE_VERSION,
            crate::service::METHOD_SIDE_CONVERSATIONS_VIEW,
        ),
    ] {
        step(
            link,
            fr_wire::services::session_projections::SERVICE_NAME,
            fr_wire::services::session_projections::METHOD_REGISTER,
            serde_json::to_vec(&json!({
                "key": key,
                "stateVersion": version,
                "view": { "service": crate::service::SERVICE_NAME, "method": view },
            }))
            .ok()?
            .as_slice(),
        )?;
    }
    // The host-only `todoReminder` unit (dsh `stateVersion: 1`, no wire
    // view): a fold unit whose fold endpoint lives on this activation's
    // service face.
    step(
        link,
        fr_wire::services::session_projections::SERVICE_NAME,
        fr_wire::services::session_projections::METHOD_REGISTER,
        serde_json::to_vec(&json!({
            "key": crate::todo_reminder::PROJECTION_KEY,
            "stateVersion": crate::todo_reminder::STATE_VERSION,
            "fold": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_TODO_REMINDER_FOLD,
            },
            "eventTypes": [
                crate::todo::CHANGE_EVENT,
                fr_wire::event::event_type::USER_MESSAGE,
                fr_wire::event::event_type::ASSISTANT_MESSAGE,
            ],
            "dataFields": {
                crate::todo::CHANGE_EVENT: ["todos"],
                fr_wire::event::event_type::USER_MESSAGE: ["source"],
                fr_wire::event::event_type::ASSISTANT_MESSAGE: [],
            },
        }))
        .ok()?
        .as_slice(),
    )?;
    // The `sessionListMetadata` unit (dsh session-query `list-metadata.ts`,
    // stateVersion 1): blankness and latest human-prompt recency folded per
    // Session, with the identity wire view the cache listing reads.
    step(
        link,
        fr_wire::services::session_projections::SERVICE_NAME,
        fr_wire::services::session_projections::METHOD_REGISTER,
        serde_json::to_vec(&crate::session_list_metadata::registration_payload())
            .ok()?
            .as_slice(),
    )?;
    Some(())
}
