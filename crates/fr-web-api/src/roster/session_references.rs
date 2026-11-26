// Rust guideline compliant 2026-11-26
//! The `sessionReferenceResolver` roster face (appendix v3 §8.5 row
//! 10; the dsh session-reference `@Remote candidates`).
//!
//! No new domain service rides it: the face reads the fr
//! session-persistence listing (the appendix row annotation). The dsh
//! face ranks the query-filtered sessions and stamps each row with the
//! canonical mention the host inserts into a prompt draft; the fr face
//! reads the same listing the session list composes (the ordinary
//! sessions; a subagent child is a read-only descendant) and formats
//! the mention with the same grammar.

use serde_json::{Value, json};

use fr_wire::services::session_persistence;
use fr_wire::web_rpc::{RpcError, RpcResult};

use crate::services::Services;

/// Dispatches one `sessionReferenceResolver/*` call, answering `Some`
/// when this namespace owns it and `None` otherwise.
#[must_use]
pub fn session_references_dispatch(
    services: &dyn Services,
    method: &str,
    args: &Value,
) -> Option<RpcResult> {
    match method {
        "remoteExportCandidates" => Some(candidates(services, args)),
        _ => None,
    }
}

/// The candidate limit (the dsh `Config.candidateLimit`).
const CANDIDATE_LIMIT: usize = 25;

/// The `remoteExportCandidates` arm: the case-insensitive
/// session-id/cwd/title substring filter in rank order (updatedAt
/// descending, the session list's own order), each row carrying the
/// canonical mention.
fn candidates(services: &dyn Services, args: &Value) -> RpcResult {
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let listing = match services.call(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_PERSISTED_LIST,
        &json!({}),
    ) {
        Ok(reply) => reply,
        Err(error) => {
            return RpcResult::failure(RpcError::new(
                fr_wire::web_rpc::CODE_INTERNAL,
                error,
                json!({}),
            ));
        }
    };
    let lowered = query.to_lowercase();
    let mut candidates: Vec<Value> = listing
        .get("sessions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|row| {
            let header = row.get("header")?;
            let session_id = header.get("id").and_then(Value::as_str)?;
            // The list surface carries ordinary sessions; a subagent
            // child is a read-only descendant (the session list's own
            // judgment).
            if header.get("origin").and_then(Value::as_str) == Some("subagent") {
                return None;
            }
            let title = header.get("title").and_then(Value::as_str).unwrap_or("");
            let cwd = header.get("cwd").and_then(Value::as_str).unwrap_or("");
            let matched = lowered.is_empty()
                || session_id.to_lowercase().contains(&lowered)
                || cwd.to_lowercase().contains(&lowered)
                || title.to_lowercase().contains(&lowered);
            if !matched {
                return None;
            }
            let label = if title.is_empty() { cwd } else { title };
            Some(json!({
                "sessionId": session_id,
                "label": label,
                "cwd": cwd,
                "mention": format!("@{}", session_id),
            }))
        })
        .take(CANDIDATE_LIMIT)
        .collect();
    candidates.sort_by(|left, right| {
        let left_at = left
            .get("updatedAt")
            .and_then(Value::as_i64)
            .unwrap_or_default();
        let right_at = right
            .get("updatedAt")
            .and_then(Value::as_i64)
            .unwrap_or_default();
        right_at.cmp(&left_at)
    });
    RpcResult::value(json!({ "candidates": candidates }))
}
