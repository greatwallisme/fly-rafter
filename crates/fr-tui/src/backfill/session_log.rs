// Rust guideline compliant 2026-12-24
//! Session-log reads for TUI backfill and prompt-history import.
//!
//! Live reads use `SESSION_READ`; a detached stored session falls back to
//! `PERSISTED_COLD_READ`. Full-log reads and the prompt-history import's
//! `types` projection both page under the 16 MiB ABI reply ceiling, so a
//! tool-heavy session never reaches the UI process whole.

use fr_wire::event::SessionEvent;
use fr_wire::services::session_persistence;

use super::SessionLogRead;
use crate::plugin_shell::HostLink;

/// Event types the prompt-history importer needs: direct human prompts plus
/// the cwd markers that attribute them to a workspace.
const PROMPT_HISTORY_TYPES: &[&str] = &["user/message", "working-directory/change"];

/// Reads one session's full log through the paged persistence read faces.
///
/// The live `SESSION_READ` face answers a session attached to this process
/// and refuses a detached stored session with the store's own
/// `is not live in this store` wording; only that refusal falls back to the
/// durable `PERSISTED_COLD_READ` face. Both reads page under the 16 MiB
/// ABI reply ceiling. Every other failure is fail-closed: the launch aborts
/// instead of entering the loop.
///
/// # Errors
///
/// Returns the `session cannot be loaded: ...` refusal text.
pub fn read_session_log(link: &HostLink, session_id: &str) -> Result<Vec<SessionEvent>, String> {
    read_session_log_data(link, session_id).map(|log| log.events)
}

/// Reads the prompt-relevant events of one session log and its envelope
/// metadata.
///
/// The peer projects the stored/live log to [`PROMPT_HISTORY_TYPES`] and
/// pages the projection under the reply ceiling, so a large tool-heavy
/// session is not decoded into the UI process and the cold read does not
/// pin the full decoded log in the backend cache.
///
/// # Errors
///
/// Returns the `session cannot be loaded: ...` refusal text.
pub fn read_session_prompt_log_data(
    link: &HostLink,
    session_id: &str,
) -> Result<SessionLogRead, String> {
    read_session_log_data_filtered(link, session_id, Some(PROMPT_HISTORY_TYPES))
}

/// Reads one session's full log and its envelope metadata.
///
/// # Errors
///
/// Returns the `session cannot be loaded: ...` refusal text.
pub fn read_session_log_data(link: &HostLink, session_id: &str) -> Result<SessionLogRead, String> {
    read_session_log_data_filtered(link, session_id, None)
}

fn read_session_log_data_filtered(
    link: &HostLink,
    session_id: &str,
    types: Option<&[&str]>,
) -> Result<SessionLogRead, String> {
    let fail = |error: String| format!("session cannot be loaded: {error}");
    let mut require = |method: u32, payload: &[u8]| {
        link.require(session_persistence::SERVICE_NAME, method, payload)
    };
    let live = match types {
        Some(types) => {
            fr_wire::session_read::read_live_log_filtered(session_id, types, &mut require)
        }
        None => fr_wire::session_read::read_live_log(session_id, &mut require),
    }
    .map_err(fail)?;
    let log = if let Some(log) = live {
        log
    } else {
        let cold = match types {
            Some(types) => {
                fr_wire::session_read::read_cold_log_filtered(session_id, types, &mut require)
            }
            None => fr_wire::session_read::read_cold_log(session_id, &mut require),
        }
        .map_err(fail)?;
        cold.ok_or_else(|| fail("the read reply carries no events".to_owned()))?
    };
    let inherited_event_count = usize::try_from(log.inherited_event_count).unwrap_or(usize::MAX);
    let header_cwd = log
        .header
        .as_ref()
        .and_then(|header| header.get("cwd"))
        .and_then(serde_json::Value::as_str)
        .filter(|cwd| !cwd.trim().is_empty())
        .map(str::to_owned);
    let events = log
        .events
        .into_iter()
        .map(|event| serde_json::from_value(event).map_err(|error| fail(error.to_string())))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(SessionLogRead {
        events,
        inherited_event_count,
        header_cwd,
    })
}
