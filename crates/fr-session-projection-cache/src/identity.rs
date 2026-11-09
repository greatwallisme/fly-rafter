//! The stored-log identity a checkpoint record is bound to (dsh
//! `CheckpointIdentity`): the immutable header fields that distinguish
//! one session lifecycle from another under the same id, plus the exact
//! inherited cut. Reads validate this before accepting any record.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The identity witness a record carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointIdentity {
    /// The Session format generation the fold ran under.
    pub format_version: u64,
    /// Creation time (the lifecycle discriminator).
    pub created_at: i64,
    /// Working directory the session was created in, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Whether the session carries a fork-inherited prefix.
    #[serde(default)]
    pub is_seeded: bool,
    /// The exact inherited event cut.
    pub inherited_event_count: u64,
}

impl CheckpointIdentity {
    /// Projects one session header and its inherited cut onto the stored
    /// identity.
    ///
    /// # Errors
    ///
    /// Rejects a malformed header and a nonzero cut on an unseeded
    /// session (the dsh identity guard).
    pub fn from_header(header: &Value, inherited_event_count: u64) -> Result<Self, String> {
        let format_version = header
            .get("version")
            .and_then(Value::as_u64)
            .ok_or_else(|| "session header version must be an integer".to_owned())?;
        let created_at = header
            .get("createdAt")
            .and_then(Value::as_i64)
            .ok_or_else(|| "session header createdAt must be an integer".to_owned())?;
        let cwd = header.get("cwd").and_then(Value::as_str).map(str::to_owned);
        let is_seeded = header
            .get("isSeeded")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !is_seeded && inherited_event_count != 0 {
            return Err(
                "unseeded projection-cache identity inherited event count must be 0".to_owned(),
            );
        }
        Ok(Self {
            format_version,
            created_at,
            cwd,
            is_seeded,
            inherited_event_count,
        })
    }

    /// The session id a header names.
    ///
    /// # Errors
    ///
    /// Rejects a header without a string `id`.
    pub fn id_of(header: &Value) -> Result<&str, String> {
        header
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| "session header id must be a string".to_owned())
    }

    /// Whether a record was folded from the caller's lifecycle at the
    /// same format generation (the header-only listing match).
    #[must_use]
    pub fn lifecycle_matches(&self, other: &Self) -> bool {
        self.format_version == other.format_version
            && self.created_at == other.created_at
            && self.cwd == other.cwd
            && self.is_seeded == other.is_seeded
    }

    /// Whether a record may seed the caller's fold: the lifecycle match
    /// plus the exact inherited cut.
    #[must_use]
    pub fn matches(&self, other: &Self) -> bool {
        self.lifecycle_matches(other) && self.inherited_event_count == other.inherited_event_count
    }

    /// Whether this record predates the caller's format generation (the
    /// predecessor title hint face).
    #[must_use]
    pub fn is_predecessor_of(&self, other: &Self) -> bool {
        self.format_version < other.format_version
            && self.created_at == other.created_at
            && self.cwd == other.cwd
            && self.is_seeded == other.is_seeded
    }
}

#[cfg(test)]
mod tests {
    use super::CheckpointIdentity;
    use serde_json::json;

    fn header() -> serde_json::Value {
        json!({
            "version": 4,
            "id": "s1",
            "createdAt": 1700,
            "cwd": "/repo",
            "isSeeded": true,
        })
    }

    #[test]
    fn identity_projects_the_header_and_refuses_a_nonzero_unseeded_cut() {
        let identity = CheckpointIdentity::from_header(&header(), 7).expect("the seeded identity");
        assert_eq!(identity.format_version, 4);
        assert_eq!(identity.created_at, 1700);
        assert_eq!(identity.cwd.as_deref(), Some("/repo"));
        assert!(identity.is_seeded);
        assert_eq!(identity.inherited_event_count, 7);
        let unseeded = json!({ "version": 4, "id": "s2", "createdAt": 1 });
        let error = CheckpointIdentity::from_header(&unseeded, 2).expect_err("unseeded cut");
        assert_eq!(
            error,
            "unseeded projection-cache identity inherited event count must be 0"
        );
        assert_eq!(CheckpointIdentity::id_of(&header()).expect("id"), "s1");
    }

    #[test]
    fn lifecycle_match_ignores_the_cut_while_the_fold_match_requires_it() {
        let base = CheckpointIdentity::from_header(&header(), 7).expect("identity");
        let other_cut = CheckpointIdentity::from_header(&header(), 9).expect("identity");
        assert!(base.lifecycle_matches(&other_cut));
        assert!(!base.matches(&other_cut));
        let moved = json!({
            "version": 4, "id": "s1", "createdAt": 1700, "cwd": "/elsewhere", "isSeeded": true,
        });
        let moved = CheckpointIdentity::from_header(&moved, 7).expect("identity");
        assert!(!base.lifecycle_matches(&moved));
        let older = json!({
            "version": 3, "id": "s1", "createdAt": 1700, "cwd": "/repo", "isSeeded": true,
        });
        let older = CheckpointIdentity::from_header(&older, 7).expect("identity");
        assert!(older.is_predecessor_of(&base));
        assert!(!base.is_predecessor_of(&older));
    }
}
