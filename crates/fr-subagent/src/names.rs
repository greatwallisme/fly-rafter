// Rust guideline compliant 2026-12-30
//! Model-facing agent name helpers (dsh `subagent/src/names.ts` 1:1).
//!
//! Each child's name is unique among its creator's children and is
//! recorded in the creator's catalog; a member's full name is the
//! slash-separated path of names from the root, whose own name is
//! `lead`.

use crate::tool_texts_v4::ROOT_AGENT_NAME;

/// Append a child's name to its creator's path (dsh `joinAgentPath`).
/// The root's path is the empty string.
#[must_use]
pub fn join_path(parent_path: &str, name: &str) -> String {
    if parent_path.is_empty() {
        name.to_owned()
    } else {
        format!("{parent_path}/{name}")
    }
}

/// Select the model-facing name of one tree member (dsh `agentAddress`).
/// `path` is `Some("")` for the root and `None` for unnamed history.
#[must_use]
pub fn address(path: Option<&str>, id: &str) -> String {
    match path {
        Some("") => ROOT_AGENT_NAME.to_owned(),
        Some(path) => path.to_owned(),
        None => id.to_owned(),
    }
}

/// Remove the last name from a descendant path (dsh `parentAgentPath`).
#[must_use]
pub fn parent_agent_path(path: &str) -> Option<&str> {
    path.rfind('/')
        .map(|separator| &path[..separator])
        .or(Some(""))
}
