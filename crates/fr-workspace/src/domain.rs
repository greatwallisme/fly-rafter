// Rust guideline compliant 2026-11-26
//! The workspace domain (dsh `@deepseek-ai/dsh-workspace`, module for
//! module; the fr-tools-builtin schedule judgment shape).
//!
//! One fr-storage domain (`workspace`, version 2) carries the durable
//! registry state: the global singleton (`initialized`, the optional
//! `defaultWorkspaceId`, the display order, the archive and pin sets,
//! and the two-write recovery marker) plus one `workspaces` table of
//! `WorkspaceRecord` rows keyed by the generated workspace id. The
//! record shape mirrors dsh `workspaceRecord` field for field; the
//! canonical path is the one uniqueness canon (a `fs#resolve` display
//! path in the fr wire world), and timestamps are ISO-8601 strings.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The fr-storage domain name (the dsh `workspaceDomainSpec.name`).
pub const DOMAIN_NAME: &str = "workspace";

/// The fr-storage domain version (the dsh `workspaceDomainSpec.version`).
pub const DOMAIN_VERSION: u32 = 3;

/// Predecessor versions the storage domain accepts (dsh `compatibleVersions: [2]`).
pub const COMPATIBLE_VERSIONS: &[u32] = &[2];

/// The durable workspaces table name.
pub const DOMAIN_TABLE: &str = "workspaces";

/// The durable environments table name (dsh `environments`).
pub const ENVIRONMENTS_TABLE: &str = "environments";

/// One stored workspace record (the dsh version 3 `WorkspaceRecord`).
///
/// It holds the title, default environment identity, ordered session
/// account, and ISO-8601 timestamps; the main directory is read from the
/// default environment, not stored on the row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceRecord {
    /// The in-memory main directory (derived from the default environment;
    /// never serialized on the version 3 row).
    #[serde(skip)]
    pub path: String,
    /// The display title.
    pub title: String,
    /// The default environment identity.
    #[serde(rename = "defaultEnvironmentId")]
    pub default_environment_id: String,
    /// The ordered session account (array order is display order).
    pub session_ids: Vec<String>,
    /// ISO-8601 creation instant.
    #[serde(rename = "createdAt")]
    pub created_at: String,
    /// ISO-8601 last-mutation instant.
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
}

impl WorkspaceRecord {
    /// The wire document (the dsh version 3 record shape; camelCase keys).
    #[must_use]
    pub fn to_value(&self) -> Value {
        serde_json::json!({
            "title": self.title,
            "defaultEnvironmentId": self.default_environment_id,
            "sessionIds": self.session_ids,
            "createdAt": self.created_at,
            "updatedAt": self.updated_at,
        })
    }

    /// Decodes one stored version 3 row. The in-memory `path` stays empty;
    /// the registry fills it from the environment table.
    ///
    /// # Errors
    ///
    /// Any missing or mistyped field.
    pub fn from_value(value: &Value) -> Result<Self, String> {
        let object = value
            .as_object()
            .ok_or_else(|| "workspace record is not an object".to_owned())?;
        let title = object
            .get("title")
            .and_then(Value::as_str)
            .ok_or_else(|| "workspace record carries no title".to_owned())?;
        let default_environment_id = object
            .get("defaultEnvironmentId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| "workspace record carries no defaultEnvironmentId".to_owned())?;
        let session_ids = object
            .get("sessionIds")
            .and_then(Value::as_array)
            .ok_or_else(|| "workspace record carries no sessionIds array".to_owned())?;
        let mut sessions = Vec::with_capacity(session_ids.len());
        for session in session_ids {
            sessions.push(
                session
                    .as_str()
                    .ok_or_else(|| "workspace sessionIds entry is not a string".to_owned())?
                    .to_owned(),
            );
        }
        let created_at = object
            .get("createdAt")
            .and_then(Value::as_str)
            .ok_or_else(|| "workspace record carries no createdAt".to_owned())?;
        let updated_at = object
            .get("updatedAt")
            .and_then(Value::as_str)
            .ok_or_else(|| "workspace record carries no updatedAt".to_owned())?;
        Ok(Self {
            path: String::new(),
            title: title.to_owned(),
            default_environment_id: default_environment_id.to_owned(),
            session_ids: sessions,
            created_at: created_at.to_owned(),
            updated_at: updated_at.to_owned(),
        })
    }
}

/// One stored version 2 workspace record (the directory-owned form the
/// startup rewrite converts to a version 3 row plus a default environment).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectoryWorkspaceRecord {
    /// The canonical directory path.
    pub path: String,
    /// The display title.
    pub title: String,
    /// The ordered session account.
    pub session_ids: Vec<String>,
    /// ISO-8601 creation instant.
    pub created_at: String,
    /// ISO-8601 last-mutation instant.
    pub updated_at: String,
}

impl DirectoryWorkspaceRecord {
    /// Decodes one stored version 2 row.
    ///
    /// # Errors
    ///
    /// Any missing or mistyped field.
    pub fn from_value(value: &Value) -> Result<Self, String> {
        let object = value
            .as_object()
            .ok_or_else(|| "workspace record is not an object".to_owned())?;
        let path = object
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| "workspace record carries no path".to_owned())?;
        let title = object
            .get("title")
            .and_then(Value::as_str)
            .ok_or_else(|| "workspace record carries no title".to_owned())?;
        let session_ids = object
            .get("sessionIds")
            .and_then(Value::as_array)
            .ok_or_else(|| "workspace record carries no sessionIds array".to_owned())?;
        let mut sessions = Vec::with_capacity(session_ids.len());
        for session in session_ids {
            sessions.push(
                session
                    .as_str()
                    .ok_or_else(|| "workspace sessionIds entry is not a string".to_owned())?
                    .to_owned(),
            );
        }
        let created_at = object
            .get("createdAt")
            .and_then(Value::as_str)
            .ok_or_else(|| "workspace record carries no createdAt".to_owned())?;
        let updated_at = object
            .get("updatedAt")
            .and_then(Value::as_str)
            .ok_or_else(|| "workspace record carries no updatedAt".to_owned())?;
        Ok(Self {
            path: path.to_owned(),
            title: title.to_owned(),
            session_ids: sessions,
            created_at: created_at.to_owned(),
            updated_at: updated_at.to_owned(),
        })
    }
}

/// One stored workspace row: the current version 3 form or a version 2
/// row awaiting the startup rewrite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoredWorkspaceRecord {
    /// Current version 3 row.
    Current(WorkspaceRecord),
    /// Version 2 directory-owned row.
    Directory(DirectoryWorkspaceRecord),
}

impl StoredWorkspaceRecord {
    /// Decodes one stored row, trying the current form first.
    ///
    /// # Errors
    ///
    /// Neither form matches.
    pub fn from_value(value: &Value) -> Result<Self, String> {
        if value
            .as_object()
            .is_some_and(|object| object.contains_key("defaultEnvironmentId"))
        {
            return WorkspaceRecord::from_value(value).map(Self::Current);
        }
        DirectoryWorkspaceRecord::from_value(value).map(Self::Directory)
    }
}

/// One resource of an environment (the dsh `DirectoryResource`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvironmentResource {
    /// Resource kind (`dir` is the only kind).
    pub kind: String,
    /// Absolute directory path.
    pub path: String,
}

impl EnvironmentResource {
    /// Builds one directory resource.
    #[must_use]
    pub fn directory(path: impl Into<String>) -> Self {
        Self {
            kind: "dir".to_owned(),
            path: path.into(),
        }
    }

    /// The wire document.
    #[must_use]
    pub fn to_value(&self) -> Value {
        serde_json::json!({ "kind": self.kind, "path": self.path })
    }

    /// Decodes one stored resource; only `dir` is valid.
    ///
    /// # Errors
    ///
    /// A missing or mistyped field, or another kind.
    pub fn from_value(value: &Value) -> Result<Self, String> {
        let object = value
            .as_object()
            .ok_or_else(|| "environment resource is not an object".to_owned())?;
        let kind = object
            .get("kind")
            .and_then(Value::as_str)
            .ok_or_else(|| "environment resource carries no kind".to_owned())?;
        if kind != "dir" {
            return Err(format!("environment resource kind '{kind}' is not dir"));
        }
        let path = object
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| "environment resource carries no path".to_owned())?;
        Ok(Self {
            kind: kind.to_owned(),
            path: path.to_owned(),
        })
    }
}

/// One stored environment record (the dsh `EnvironmentRecord`): an ordered
/// resource tuple whose first entry is the main directory, plus timestamps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvironmentRecord {
    /// The resource list; never empty.
    pub resources: Vec<EnvironmentResource>,
    /// ISO-8601 creation instant.
    #[serde(rename = "createdAt")]
    pub created_at: String,
    /// ISO-8601 last-mutation instant.
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
}

impl EnvironmentRecord {
    /// The wire document.
    #[must_use]
    pub fn to_value(&self) -> Value {
        serde_json::json!({
            "resources": self.resources.iter().map(EnvironmentResource::to_value).collect::<Vec<_>>(),
            "createdAt": self.created_at,
            "updatedAt": self.updated_at,
        })
    }

    /// Decodes one stored environment row; the resource tuple must hold at
    /// least one directory.
    ///
    /// # Errors
    ///
    /// A missing or mistyped field, an empty list, or a bad resource.
    pub fn from_value(value: &Value) -> Result<Self, String> {
        let object = value
            .as_object()
            .ok_or_else(|| "environment record is not an object".to_owned())?;
        let resources = object
            .get("resources")
            .and_then(Value::as_array)
            .ok_or_else(|| "environment record carries no resources array".to_owned())?;
        if resources.is_empty() {
            return Err("environment record needs at least one resource".to_owned());
        }
        let mut parsed = Vec::with_capacity(resources.len());
        for resource in resources {
            parsed.push(EnvironmentResource::from_value(resource)?);
        }
        let created_at = object
            .get("createdAt")
            .and_then(Value::as_str)
            .ok_or_else(|| "environment record carries no createdAt".to_owned())?;
        let updated_at = object
            .get("updatedAt")
            .and_then(Value::as_str)
            .ok_or_else(|| "environment record carries no updatedAt".to_owned())?;
        Ok(Self {
            resources: parsed,
            created_at: created_at.to_owned(),
            updated_at: updated_at.to_owned(),
        })
    }

    /// The main directory (the first resource's path).
    #[must_use]
    pub fn main_directory(&self) -> &str {
        &self.resources[0].path
    }
}

/// The durable registry state (the dsh `workspaceDomainState`).
///
/// The initialized marker, the optional first-use identity, the
/// display order, the two registry-global session sets, and the
/// recovery marker. The archived and pinned sets default to empty so
/// rows written before the fields existed parse unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the booleans are independent durable upgrade markers (initialized + three one-time history passes); each is its own wire key and folding them into an enum would change the stored shape"
)]
pub struct WorkspaceDomainState {
    /// The bootstrap completion marker.
    pub initialized: bool,
    /// The first-use Workspace identity, retained after deletion.
    #[serde(rename = "defaultWorkspaceId", skip_serializing_if = "Option::is_none")]
    pub default_workspace_id: Option<String>,
    /// The authoritative display order.
    #[serde(rename = "workspaceIds")]
    pub workspace_ids: Vec<String>,
    /// The registry-global archive set (archive order).
    #[serde(rename = "archivedSessionIds", default)]
    pub archived_session_ids: Vec<String>,
    /// The registry-global pin set (most recently pinned first).
    #[serde(rename = "pinnedSessionIds", default)]
    pub pinned_session_ids: Vec<String>,
    /// The interrupted two-write mutation marker.
    #[serde(rename = "pendingMutation", skip_serializing_if = "Option::is_none")]
    pub pending_mutation: Option<PendingMutation>,
    /// The one-time upgrade backfill marker (PRD 19.2 条 155): the
    /// initialized-registry history merge runs exactly once, the dsh
    /// one-time bootstrap semantics, so a post-backfill detach or
    /// candidate prune stays stable across restarts. Absent decodes to
    /// false (pre-flag stores upgrade on the next activation); the key
    /// serializes only when true so untouched stores keep their bytes.
    #[serde(rename = "historyBackfillDone", default)]
    pub history_backfill_done: bool,
    /// The one-time auto-create backfill marker (the user-requested
    /// follow-up to PRD 19.2 条 155): an initialized registry whose
    /// sessions live in directories with no workspace row gets one row
    /// per unaccounted canonical cwd, once. The durable flag keeps a
    /// later workspace delete from resurrecting on the next boot.
    #[serde(rename = "historyAutoCreateDone", default)]
    pub history_auto_create_done: bool,
    /// The one-time membership reconcile marker: an initialized registry
    /// whose sessions were created before the `session/created` auto-attach
    /// listener existed gets one final merge into same-path rows (rows are
    /// never created here, so a deleted registration stays deleted). The
    /// durable flag keeps a later explicit detach from resurrecting.
    #[serde(rename = "historyReconcileDone", default)]
    pub history_reconcile_done: bool,
}

/// The recoverable two-write mutation marker (the dsh
/// `workspacePendingMutation` discriminated union).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingMutation {
    /// Which two-write operation was interrupted.
    pub operation: String,
    /// The workspace identity the marker covers.
    #[serde(rename = "workspaceId")]
    pub workspace_id: String,
}

impl WorkspaceDomainState {
    /// The empty pre-bootstrap state (the dsh domain `initial`).
    #[must_use]
    pub const fn initial() -> Self {
        Self {
            initialized: false,
            default_workspace_id: None,
            workspace_ids: Vec::new(),
            archived_session_ids: Vec::new(),
            pinned_session_ids: Vec::new(),
            pending_mutation: None,
            history_backfill_done: false,
            history_auto_create_done: false,
            history_reconcile_done: false,
        }
    }

    /// Decodes one stored global document (the open gate; the defaults
    /// mirror the dsh schema's `.default([])` arms).
    ///
    /// # Errors
    ///
    /// A missing required field or a wrong shape.
    pub fn from_value(value: &Value) -> Result<Self, String> {
        let object = value
            .as_object()
            .ok_or_else(|| "workspace domain state is not an object".to_owned())?;
        let initialized = object
            .get("initialized")
            .and_then(Value::as_bool)
            .ok_or_else(|| "workspace domain state carries no initialized flag".to_owned())?;
        let workspace_ids = object
            .get("workspaceIds")
            .and_then(Value::as_array)
            .ok_or_else(|| "workspace domain state carries no workspaceIds array".to_owned())?;
        let mut ids = Vec::with_capacity(workspace_ids.len());
        for id in workspace_ids {
            ids.push(
                id.as_str()
                    .ok_or_else(|| "workspaceIds entry is not a string".to_owned())?
                    .to_owned(),
            );
        }
        let archived = string_list(object.get("archivedSessionIds"), "archivedSessionIds")?;
        let pinned = string_list(object.get("pinnedSessionIds"), "pinnedSessionIds")?;
        let pending = match object.get("pendingMutation") {
            None | Some(Value::Null) => None,
            Some(marker) => {
                let inner = marker
                    .as_object()
                    .ok_or_else(|| "pendingMutation is not an object".to_owned())?;
                let operation = inner
                    .get("operation")
                    .and_then(Value::as_str)
                    .filter(|word| *word == "create" || *word == "delete")
                    .ok_or_else(|| "pendingMutation.operation is not create|delete".to_owned())?
                    .to_owned();
                let workspace_id = inner
                    .get("workspaceId")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "pendingMutation carries no workspaceId".to_owned())?
                    .to_owned();
                Some(PendingMutation {
                    operation,
                    workspace_id,
                })
            }
        };
        Ok(Self {
            initialized,
            default_workspace_id: object
                .get("defaultWorkspaceId")
                .and_then(Value::as_str)
                .map(str::to_owned),
            workspace_ids: ids,
            archived_session_ids: archived,
            pinned_session_ids: pinned,
            pending_mutation: pending,
            history_backfill_done: object
                .get("historyBackfillDone")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            history_auto_create_done: object
                .get("historyAutoCreateDone")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            history_reconcile_done: object
                .get("historyReconcileDone")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }

    /// The wire document (the dsh state shape; camelCase keys).
    #[must_use]
    pub fn to_value(&self) -> Value {
        let mut object = serde_json::Map::new();
        object.insert(
            "initialized".to_owned(),
            serde_json::json!(self.initialized),
        );
        if let Some(default) = &self.default_workspace_id {
            object.insert("defaultWorkspaceId".to_owned(), serde_json::json!(default));
        }
        object.insert(
            "workspaceIds".to_owned(),
            serde_json::json!(self.workspace_ids),
        );
        object.insert(
            "archivedSessionIds".to_owned(),
            serde_json::json!(self.archived_session_ids),
        );
        object.insert(
            "pinnedSessionIds".to_owned(),
            serde_json::json!(self.pinned_session_ids),
        );
        if let Some(pending) = &self.pending_mutation {
            object.insert(
                "pendingMutation".to_owned(),
                serde_json::json!({
                    "operation": pending.operation,
                    "workspaceId": pending.workspace_id,
                }),
            );
        }
        // The upgrade flag serializes only when set (absent ≡ false), so
        // stores written before the field existed keep their bytes until
        // the one-time backfill actually runs.
        if self.history_backfill_done {
            object.insert("historyBackfillDone".to_owned(), serde_json::json!(true));
        }
        if self.history_auto_create_done {
            object.insert("historyAutoCreateDone".to_owned(), serde_json::json!(true));
        }
        if self.history_reconcile_done {
            object.insert("historyReconcileDone".to_owned(), serde_json::json!(true));
        }
        Value::Object(object)
    }
}

/// Reads one optional string-array field (the dsh `.default([])` arm).
fn string_list(value: Option<&Value>, name: &str) -> Result<Vec<String>, String> {
    match value {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(rows)) => {
            let mut out = Vec::with_capacity(rows.len());
            for row in rows {
                out.push(
                    row.as_str()
                        .ok_or_else(|| format!("{name} entry is not a string"))?
                        .to_owned(),
                );
            }
            Ok(out)
        }
        Some(_) => Err(format!("{name} is not an array")),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        EnvironmentRecord, EnvironmentResource, PendingMutation, StoredWorkspaceRecord,
        WorkspaceDomainState, WorkspaceRecord,
    };
    use serde_json::json;

    #[test]
    fn the_record_round_trips_the_dsh_field_set() {
        let record = WorkspaceRecord {
            path: "/tmp/ws-a".to_owned(),
            title: "ws-a".to_owned(),
            default_environment_id: "env-1".to_owned(),
            session_ids: vec!["s1".to_owned()],
            created_at: "2026-11-26T00:00:00.000Z".to_owned(),
            updated_at: "2026-11-26T00:00:00.000Z".to_owned(),
        };
        let value = record.to_value();
        assert_eq!(value["defaultEnvironmentId"], "env-1");
        assert!(value.get("path").is_none());
        assert_eq!(value["sessionIds"], json!(["s1"]));
        let decoded = WorkspaceRecord::from_value(&value).expect("decodes");
        let mut expected = record;
        expected.path = String::new();
        assert_eq!(decoded, expected);
        let stored = StoredWorkspaceRecord::from_value(&value).expect("stored");
        assert!(matches!(stored, StoredWorkspaceRecord::Current(_)));
        let old = StoredWorkspaceRecord::from_value(&json!({
            "path": "/tmp/ws-a",
            "title": "ws-a",
            "sessionIds": ["s1"],
            "createdAt": "2026-11-26T00:00:00.000Z",
            "updatedAt": "2026-11-26T00:00:00.000Z",
        }))
        .expect("version 2");
        assert!(matches!(old, StoredWorkspaceRecord::Directory(_)));
        let environment = EnvironmentRecord {
            resources: vec![EnvironmentResource::directory("/tmp/ws-a")],
            created_at: "2026-11-26T00:00:00.000Z".to_owned(),
            updated_at: "2026-11-26T00:00:00.000Z".to_owned(),
        };
        let decoded_env =
            EnvironmentRecord::from_value(&environment.to_value()).expect("environment");
        assert_eq!(decoded_env, environment);
        EnvironmentRecord::from_value(&json!({
            "resources": [],
            "createdAt": "t",
            "updatedAt": "t",
        }))
        .unwrap_err();
    }

    #[test]
    fn the_record_decode_refuses_missing_fields() {
        let error = WorkspaceRecord::from_value(&json!({ "path": "/tmp" }))
            .expect_err("a path-only row refuses");
        assert!(error.contains("title"), "{error}");
    }

    #[test]
    fn the_state_defaults_the_session_sets_and_decodes_the_marker() {
        let state = WorkspaceDomainState::from_value(&json!({
            "initialized": true,
            "workspaceIds": ["w1"],
        }))
        .expect("the minimal state decodes");
        assert_eq!(state.archived_session_ids, Vec::<String>::new());
        assert_eq!(state.pinned_session_ids, Vec::<String>::new());
        assert_eq!(state.pending_mutation, None);
        let state = WorkspaceDomainState::from_value(&json!({
            "initialized": false,
            "workspaceIds": [],
            "pendingMutation": { "operation": "delete", "workspaceId": "w9" },
        }))
        .expect("the marker state decodes");
        assert_eq!(
            state.pending_mutation,
            Some(PendingMutation {
                operation: "delete".to_owned(),
                workspace_id: "w9".to_owned(),
            })
        );
    }

    #[test]
    fn the_state_refuses_an_unknown_marker_operation() {
        let error = WorkspaceDomainState::from_value(&json!({
            "initialized": false,
            "workspaceIds": [],
            "pendingMutation": { "operation": "rename", "workspaceId": "w1" },
        }))
        .expect_err("an unknown marker operation refuses");
        assert!(error.contains("create|delete"), "{error}");
    }

    #[test]
    fn the_initial_state_serializes_without_optional_keys() {
        let value = WorkspaceDomainState::initial().to_value();
        assert!(value.get("defaultWorkspaceId").is_none());
        assert!(value.get("pendingMutation").is_none());
        assert_eq!(value["initialized"], false);
    }
}
