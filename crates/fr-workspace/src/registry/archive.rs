// Rust guideline compliant 2026-12-30
//! The workspace archive admission/stop writes (dsh `archiveSession`,
//! `archiveAllSessions`, `unarchiveSession`): the provider waterfall
//! (`workspace/session-activity`) refuses an active Session before any
//! write, `stopActivity` writes first and then dispatches
//! `workspace/session-stop`, every durable archive admits
//! `workspace/session-archived` follow-up work, and unarchiving runs
//! `workspace/session-unarchiving` before the archive set changes.

use serde_json::{Value, json};

use crate::registry::{RegistryError, WorkspaceRegistry};

impl WorkspaceRegistry {
    /// The registry-global archive set (archive order).
    ///
    /// # Errors
    ///
    /// A storage refusal.
    pub fn archived_session_ids(&self) -> Result<Vec<String>, RegistryError> {
        Ok(self.state()?.archived_session_ids)
    }

    /// Archives one known session (the dsh `archiveSession`). Without
    /// `stopActivity` the activity waterfall is asked once and any
    /// reported activity refuses before a write; with it the archive is
    /// written first and the stop providers are asked afterwards.
    /// Archiving drops the pin in the same write. An already-archived id
    /// resolves without writing, asking, or stopping.
    ///
    /// # Errors
    ///
    /// An unknown session, an active session (the structured
    /// `workspace/session-active` refusal), or a storage refusal.
    pub fn archive_session(
        &self,
        session_id: &str,
        stop_activity: bool,
    ) -> Result<Vec<String>, RegistryError> {
        let _chain = self.lock_chain();
        let mut state = self.state()?;
        if state.archived_session_ids.iter().any(|id| id == session_id) {
            return Ok(state.archived_session_ids);
        }
        if !self.session_known(session_id)? {
            return Err(format!(
                "cannot archive session '{session_id}': live sessions and session persistence hold no such session"
            ));
        }
        if !stop_activity {
            let activity = self.admission.activity(session_id)?;
            if !activity.is_empty() {
                return Err(active_error(session_id, &activity));
            }
        }
        let pinned_before = state.pinned_session_ids.clone();
        state.archived_session_ids.push(session_id.to_owned());
        state.pinned_session_ids.retain(|id| id != session_id);
        self.storage.global_set(&state)?;
        self.publish_archived_frame(&state.archived_session_ids);
        if state.pinned_session_ids != pinned_before {
            self.publish_pinned_frame(&state.pinned_session_ids);
        }
        if stop_activity {
            let session_ids = vec![session_id.to_owned()];
            if let Err(error) = self.admission.stop(&session_ids) {
                eprintln!(
                    "fr-workspace: stopping session '{session_id}' for archive failed: {error}"
                );
            }
        }
        self.admit_archive_follow_up(session_id, &state.archived_session_ids);
        Ok(state.archived_session_ids)
    }

    /// Archives every unarchived Session one Workspace accounts in one
    /// durable write that also drops their pins. The activity waterfall
    /// is asked once per candidate; any active candidate refuses with
    /// the structured `workspace/sessions-active` error and writes
    /// nothing. An unknown Workspace answers `None`.
    ///
    /// # Errors
    ///
    /// Active candidates, an activity dispatch failure, or a storage
    /// refusal.
    pub fn archive_all_sessions(
        &self,
        workspace_id: &str,
    ) -> Result<Option<Vec<String>>, RegistryError> {
        let _chain = self.lock_chain();
        let Some(record) = self.record_of(workspace_id)? else {
            return Ok(None);
        };
        let mut state = self.state()?;
        let path = self
            .environment_record(&record.default_environment_id)?
            .main_directory()
            .to_owned();
        let candidates: Vec<String> = self
            .filter_candidates(&record.session_ids, &path)
            .into_iter()
            .filter(|id| {
                !state
                    .archived_session_ids
                    .iter()
                    .any(|archived| archived == id)
            })
            .collect();
        if candidates.is_empty() {
            return Ok(Some(Vec::new()));
        }
        let mut active: Vec<(String, Vec<Value>)> = Vec::new();
        for session_id in &candidates {
            let activity = self.admission.activity(session_id)?;
            if !activity.is_empty() {
                active.push((session_id.clone(), activity));
            }
        }
        if !active.is_empty() {
            return Err(active_sessions_error(workspace_id, &active));
        }
        let pinned_before = state.pinned_session_ids.clone();
        state
            .archived_session_ids
            .extend(candidates.iter().cloned());
        state
            .pinned_session_ids
            .retain(|id| !candidates.contains(id));
        self.storage.global_set(&state)?;
        self.publish_archived_frame(&state.archived_session_ids);
        if state.pinned_session_ids != pinned_before {
            self.publish_pinned_frame(&state.pinned_session_ids);
        }
        for session_id in &candidates {
            self.admit_archive_follow_up(session_id, &state.archived_session_ids);
        }
        Ok(Some(candidates))
    }

    /// Drops one session from the archive set (the dsh
    /// `unarchiveSession`; idempotent, no existence check). The
    /// unarchiving providers run before the write; their refusal
    /// retains the archived state.
    ///
    /// # Errors
    ///
    /// The unarchiving dispatch refusal or a storage refusal.
    pub fn unarchive_session(&self, session_id: &str) -> Result<Vec<String>, RegistryError> {
        let _chain = self.lock_chain();
        let mut state = self.state()?;
        if !state.archived_session_ids.iter().any(|id| id == session_id) {
            return Ok(state.archived_session_ids);
        }
        self.admission.unarchiving(session_id)?;
        state.archived_session_ids.retain(|id| id != session_id);
        self.storage.global_set(&state)?;
        self.publish_archived_frame(&state.archived_session_ids);
        Ok(state.archived_session_ids)
    }

    /// Admits optional follow-up work after durable archival; a
    /// provider failure is logged without undoing the archive.
    fn admit_archive_follow_up(&self, session_id: &str, archived_session_ids: &[String]) {
        if let Err(error) = self.admission.archived(session_id, archived_session_ids) {
            eprintln!(
                "fr-workspace: Session archived, but archive follow-up admission failed: {error}"
            );
        }
    }
}

/// Encodes one structured registry refusal as a JSON error string (the
/// adapter decodes the `code`/`message`/`details` triple).
fn structured_error(code: &str, message: String, details: &Value) -> RegistryError {
    serde_json::to_string(&json!({
        "code": code,
        "message": message,
        "details": details,
    }))
    .unwrap_or(message)
}

/// The dsh `WorkspaceActiveSessionError` refusal.
fn active_error(session_id: &str, activity: &[Value]) -> RegistryError {
    let kinds = activity
        .iter()
        .filter_map(|entry| entry.get("kind").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join(", ");
    structured_error(
        "workspace/session-active",
        format!("cannot archive session '{session_id}': the session is active ({kinds})"),
        &json!({ "sessionId": session_id, "activity": activity }),
    )
}

/// The dsh `WorkspaceActiveSessionsError` refusal.
fn active_sessions_error(workspace_id: &str, active: &[(String, Vec<Value>)]) -> RegistryError {
    let sessions: Vec<Value> = active
        .iter()
        .map(|(session_id, activity)| json!({ "sessionId": session_id, "activity": activity }))
        .collect();
    let ids = active
        .iter()
        .map(|(session_id, _)| session_id.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    structured_error(
        "workspace/sessions-active",
        format!(
            "cannot archive the sessions of workspace '{workspace_id}': {} session(s) are active ({ids})",
            active.len()
        ),
        &json!({ "workspaceId": workspace_id, "sessions": sessions }),
    )
}
