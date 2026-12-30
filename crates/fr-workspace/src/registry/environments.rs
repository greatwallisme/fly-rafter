// Rust guideline compliant 2026-12-30
//! The workspace environment store (dsh `workspace/src/environments.ts`):
//! every read and write of the `environments` table plus the startup
//! version-2 rewrite and unowned-environment cleanup.

use crate::domain::{
    EnvironmentRecord, EnvironmentResource, StoredWorkspaceRecord, WorkspaceRecord,
};
use crate::instant::canonical_instant;
use crate::registry::{RegistryError, WorkspaceRegistry, WorkspaceView};
use serde_json::json;

/// One saved environment projection (the dsh `EnvironmentView`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvironmentView {
    /// The environment identity.
    pub environment_id: String,
    /// The ordered resource list; the first entry is the main directory.
    pub resources: Vec<EnvironmentResource>,
    /// ISO-8601 creation instant.
    pub created_at: String,
    /// ISO-8601 last-mutation instant.
    pub updated_at: String,
}

impl WorkspaceRegistry {
    pub(super) fn environment_record(&self, id: &str) -> Result<EnvironmentRecord, RegistryError> {
        for (key, value) in self.storage.environment_entries()? {
            if key == id {
                return EnvironmentRecord::from_value(&value).map_err(|error| {
                    format!("workspace domain is inconsistent: environment '{id}' record is malformed: {error}")
                });
            }
        }
        Err(format!("no environment has the id '{id}'"))
    }

    pub(super) fn main_directory(&self, record: &WorkspaceRecord) -> Result<String, RegistryError> {
        Ok(self
            .environment_record(&record.default_environment_id)?
            .main_directory()
            .to_owned())
    }

    pub(super) fn decode_record(
        &self,
        value: &serde_json::Value,
    ) -> Result<WorkspaceRecord, RegistryError> {
        match StoredWorkspaceRecord::from_value(value)? {
            StoredWorkspaceRecord::Current(mut record) => {
                record.path = self.main_directory(&record)?;
                Ok(record)
            }
            StoredWorkspaceRecord::Directory(_) => {
                Err("workspace record is version 2 and has not been rewritten".to_owned())
            }
        }
    }

    pub(super) fn create_environment(
        &self,
        id: &str,
        directory: &str,
        created_at: &str,
        updated_at: &str,
    ) -> Result<(), RegistryError> {
        let record = EnvironmentRecord {
            resources: vec![EnvironmentResource::directory(directory)],
            created_at: created_at.to_owned(),
            updated_at: updated_at.to_owned(),
        };
        self.storage.put_environment(id, &record.to_value())
    }

    /// Reads one saved environment (the dsh `environments.get`).
    ///
    /// # Errors
    ///
    /// A storage refusal or a malformed stored row.
    pub fn environment_get(&self, id: &str) -> Result<Option<EnvironmentView>, RegistryError> {
        for (key, value) in self.storage.environment_entries()? {
            if key == id {
                let record = EnvironmentRecord::from_value(&value).map_err(|error| {
                    format!("workspace domain is inconsistent: environment '{id}' record is malformed: {error}")
                })?;
                return Ok(Some(EnvironmentView {
                    environment_id: id.to_owned(),
                    resources: record.resources,
                    created_at: record.created_at,
                    updated_at: record.updated_at,
                }));
            }
        }
        Ok(None)
    }

    /// Replaces one saved environment's complete resource list (the dsh
    /// `environments.setResources`).
    ///
    /// # Errors
    ///
    /// An unknown environment, an empty/repeated/non-directory resource
    /// list, or a storage refusal.
    pub fn environment_set_resources(
        &self,
        id: &str,
        resources: Vec<EnvironmentResource>,
    ) -> Result<EnvironmentView, RegistryError> {
        let _chain = self.lock_chain();
        let current = self.environment_record(id)?;
        let stored: std::collections::BTreeSet<String> = current
            .resources
            .iter()
            .map(|resource| resource.path.clone())
            .collect();
        let mut physical: Vec<EnvironmentResource> = Vec::with_capacity(resources.len());
        for resource in resources {
            if resource.kind != "dir" {
                return Err(format!(
                    "environment resource kind '{}' is not dir",
                    resource.kind
                ));
            }
            let path = if stored.contains(&resource.path) {
                resource.path
            } else {
                let canonical = self.paths.canonicalize(&resource.path).map_err(|_error| {
                    format!(
                        "environment directory '{}' does not resolve to a directory",
                        resource.path
                    )
                })?;
                if !self.paths.is_directory(&canonical)? {
                    return Err(format!(
                        "environment directory '{}' is not a directory",
                        resource.path
                    ));
                }
                canonical
            };
            physical.push(EnvironmentResource::directory(path));
        }
        if physical.is_empty() {
            return Err("an environment needs at least one directory".to_owned());
        }
        let mut seen = std::collections::BTreeSet::new();
        for resource in &physical {
            if !seen.insert(resource.path.clone()) {
                return Err(format!(
                    "environment directory '{}' is listed twice",
                    resource.path
                ));
            }
        }
        let next = EnvironmentRecord {
            resources: physical,
            created_at: current.created_at,
            updated_at: canonical_instant(self.clock.now_ms()),
        };
        self.storage.put_environment(id, &next.to_value())?;
        Ok(EnvironmentView {
            environment_id: id.to_owned(),
            resources: next.resources,
            created_at: next.created_at,
            updated_at: next.updated_at,
        })
    }

    /// Reads which resources do not resolve to existing directories (the
    /// dsh `environments.unavailable`).
    ///
    /// # Errors
    ///
    /// The path resolver transport refusal.
    pub fn environment_unavailable(
        &self,
        resources: &[EnvironmentResource],
    ) -> Result<Vec<EnvironmentResource>, RegistryError> {
        let mut unavailable = Vec::new();
        for resource in resources {
            let available = self
                .paths
                .canonicalize(&resource.path)
                .is_ok_and(|canonical| self.paths.is_directory(&canonical).unwrap_or(false));
            if !available {
                unavailable.push(resource.clone());
            }
        }
        Ok(unavailable)
    }

    /// Resolves the Workspace accounting one Session (the dsh
    /// `resolveBySession`).
    ///
    /// # Errors
    ///
    /// A storage refusal or a malformed stored row.
    pub fn resolve_by_session(
        &self,
        session_id: &str,
    ) -> Result<Option<WorkspaceView>, RegistryError> {
        for (id, value) in self.storage.table_entries()? {
            let Ok(record) = self.decode_record(&value) else {
                continue;
            };
            if record
                .session_ids
                .iter()
                .any(|session| session == session_id)
            {
                return self.record_view(&id, record).map(Some);
            }
        }
        Ok(None)
    }

    pub(super) fn rewrite_directory_records(&self) -> Result<(), RegistryError> {
        for (id, value) in self.storage.table_entries()? {
            let StoredWorkspaceRecord::Directory(record) =
                StoredWorkspaceRecord::from_value(&value)?
            else {
                continue;
            };
            let environment_id = uuid::Uuid::new_v4().to_string();
            self.create_environment(
                &environment_id,
                &record.path,
                &record.created_at,
                &record.created_at,
            )?;
            let current = WorkspaceRecord {
                path: record.path,
                title: record.title,
                default_environment_id: environment_id,
                session_ids: record.session_ids,
                created_at: record.created_at,
                updated_at: record.updated_at,
            };
            self.storage.put_record(&id, &current.to_value())?;
        }
        Ok(())
    }

    pub(super) fn remove_unowned_environments(&self) -> Result<(), RegistryError> {
        let mut owned = std::collections::BTreeSet::new();
        for (_, value) in self.storage.table_entries()? {
            if let StoredWorkspaceRecord::Current(record) =
                StoredWorkspaceRecord::from_value(&value)?
            {
                owned.insert(record.default_environment_id);
            }
        }
        for (id, _) in self.storage.environment_entries()? {
            if !owned.contains(&id) {
                self.storage.delete_environment(&id)?;
            }
        }
        Ok(())
    }
    /// Projects one record into its view (the filtered `sessionIds`
    /// getter).
    pub(super) fn record_view(
        &self,
        id: &str,
        record: WorkspaceRecord,
    ) -> Result<WorkspaceView, RegistryError> {
        let environment = self.environment_record(&record.default_environment_id)?;
        let path = environment.main_directory().to_owned();
        let session_ids = self.filter_candidates(&record.session_ids, &path);
        let updated_at = if environment.updated_at > record.updated_at {
            environment.updated_at
        } else {
            record.updated_at.clone()
        };
        Ok(WorkspaceView {
            workspace_id: id.to_owned(),
            path,
            default_environment_id: record.default_environment_id,
            title: record.title,
            session_ids,
            created_at: record.created_at,
            updated_at,
        })
    }

    /// Publishes one record upsert frame (the dsh changedWorkspaceView
    /// shape): the session account rides the filtered view projection
    /// (the dsh entity's `sessionIds` getter verbatim), so the frame
    /// never disagrees with the baseline a follower reads next — the
    /// stored row may carry members whose headers stopped resolving,
    /// the wire view never shows them.
    pub(super) fn publish_row_upsert(&self, id: &str, record: &WorkspaceRecord) {
        let environment = self.environment_record(&record.default_environment_id).ok();
        let path = environment.as_ref().map_or_else(
            || record.path.clone(),
            |env| env.main_directory().to_owned(),
        );
        let updated_at = environment
            .as_ref()
            .filter(|env| env.updated_at > record.updated_at)
            .map_or_else(|| record.updated_at.clone(), |env| env.updated_at.clone());
        let session_ids = self.filter_candidates(&record.session_ids, &path);
        self.publish_frame(&json!({
            "type": "upsert",
            "workspace": {
                "workspaceId": id,
                "path": path,
                "defaultEnvironmentId": record.default_environment_id,
                "title": record.title,
                "sessionIds": session_ids,
                "createdAt": record.created_at,
                "updatedAt": updated_at,
            },
        }));
    }
}
