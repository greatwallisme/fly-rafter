// Rust guideline compliant 2026-11-05
//! The fr-working-directory wire vocabulary.
//!
//! The service-face constants (name, method selectors, fold and context
//! selectors) are single-sourced in [`fr_wire::services::working_directory`]
//! (the cross-plugin contract file): consumers use `fr-wire` instead of
//! linking this plugin's rlib, whose dylib export table can collide with a
//! consumer cdylib's own export in release links (the 2026-11-14 duplicate
//! `DOUGONG_PLUGIN_EXPORTS` finding). Only the artifact-local constants stay
//! here.

pub use fr_wire::services::working_directory::*;

/// The durable directory-change event type.
///
/// dsh `workspace-root/change` (`packages/session/working-directory/src/index.ts:84-97`)
/// records a Host move of a Session's directory. `cwd` is always the
/// Session's local directory; the optional `host` names the non-local
/// execution host the Agent's following tool calls target and the directory
/// in it (absent = the local host).
pub const ROOT_CHANGE_EVENT: &str = "workspace-root/change";

/// The retired change event type.
///
/// dsh `working-directory/change` keeps its payload and has no writer; new
/// readers ignore it when folding the Session directory, so a directory the
/// model chose with `cd` never becomes the write boundary.
pub const CHANGE_EVENT: &str = "working-directory/change";

/// The access waterfall event type (dsh `working-directory/access`).
pub const ACCESS_EVENT: &str = "working-directory/access";

/// The `workspace-root/change` payload.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceRootChange {
    /// The Session's local working directory after the move.
    pub cwd: String,
    /// The non-local execution host the following tool calls target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<ExecutionHost>,
}

impl WorkspaceRootChange {
    /// A local-host move to `cwd`.
    #[must_use]
    pub const fn local(cwd: String) -> Self {
        Self { cwd, host: None }
    }
}

/// A non-local execution host and the directory in it (dsh `{ id, cwd }`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionHost {
    /// The execution host's id.
    pub id: String,
    /// The directory inside that host.
    pub cwd: String,
}

#[cfg(test)]
mod tests;

/// The dylib artifact name (the descriptor's `name`; the manifest row
/// resolves the artifact by the same stem).
pub const PLUGIN_NAME: &str = "fr-working-directory";
