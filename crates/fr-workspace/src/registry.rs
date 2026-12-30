// Rust guideline compliant 2026-11-26
//! The workspace registry (dsh `WorkspaceRegistry`, method for
//! method): the durable workspace records over the fr-storage domain,
//! the stable display order, and the header-validated session
//! membership.
//!
//! Every mutating operation serializes on one write chain (the dsh
//! `enqueueOperation` shape: a `Mutex` guard held across the whole
//! operation, so a scripted in-crate caller cannot interleave), and
//! every accepted record write funnels through `mutate_record` (the
//! `updatedAt` stamp and the filtered-candidate prune happen exactly
//! once; a no-op neither rewrites the medium nor emits a frame — the
//! dsh unchanged-sentinel judgment). The follow frames derive from the
//! durable writes the same way the dsh `WorkspaceFeed.changed` fold
//! does: an order-table put fans into upsert/order/archived/pinned
//! frames; a record put or delete fans into upsert/remove.
//!
//! The bootstrap mirrors dsh `bootstrap`: stored headers grouped by
//! canonical cwd, newest group first (path as the tiebreak), each
//! group becoming one workspace that accounts its not-yet-accounted
//! sessions.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::MutexGuard;

use serde_json::{Value, json};

use crate::domain::{EnvironmentRecord, PendingMutation, WorkspaceDomainState, WorkspaceRecord};
use crate::instant::canonical_instant;
use crate::seams::{ChangePublisher, Clock, PathResolver, SessionHeaders, WorkspaceStorage};

mod environments;
pub use environments::EnvironmentView;

/// The standard error the registry answers with (the dsh plain
/// `Error` messages; the adapter maps them onto the Remote error
/// codes).
pub type RegistryError = String;

/// The follow queue's frame bound (a follower that stops polling cannot
/// pin unbounded memory; the next baseline resync replaces dropped
/// frames).
const FEED_QUEUE_CAP: usize = 1_024;

/// One queued follow frame with its watermark (the adapter-poll cursor
/// space; watermarks are process-local and monotonically increasing).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedFrame {
    /// The frame's watermark.
    pub watermark: u64,
    /// The frame document (the dsh increment shape).
    pub frame: Value,
}

/// The workspace registry over the seams.
pub struct WorkspaceRegistry {
    storage: Box<dyn WorkspaceStorage>,
    paths: Box<dyn PathResolver>,
    headers: Box<dyn SessionHeaders>,
    changes: Box<dyn ChangePublisher>,
    clock: Box<dyn Clock>,
    /// The serializing write chain (the dsh `operationTail`; the
    /// dougong instance lock already serializes wire calls, so this
    /// guard only has to cover the scripted in-crate callers).
    chain: Mutex<()>,
    /// The cached canonical-cwd index (`session id → canonical path`),
    /// rebuilt at activation and extended on validated reads.
    session_paths: Mutex<std::collections::BTreeMap<String, String>>,
    /// The follow frame queue (watermark-ordered; drained by the
    /// `follow_poll` face).
    feed: Mutex<VecDeque<QueuedFrame>>,
    /// The next feed watermark.
    feed_watermark: Mutex<u64>,
}

impl std::fmt::Debug for WorkspaceRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkspaceRegistry").finish_non_exhaustive()
    }
}

/// One workspace projection (the dsh `WorkspaceView`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceView {
    /// The stable workspace id.
    pub workspace_id: String,
    /// The canonical host directory path (the default environment's main directory).
    pub path: String,
    /// The default environment identity.
    pub default_environment_id: String,
    /// The user-visible title.
    pub title: String,
    /// The filtered session account (display order).
    pub session_ids: Vec<String>,
    /// ISO-8601 creation instant.
    pub created_at: String,
    /// ISO-8601 last-mutation instant.
    pub updated_at: String,
}

/// The complete reconnect baseline (the dsh `WorkspaceBaseline`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceBaseline {
    /// All active workspaces in registry order.
    pub items: Vec<WorkspaceView>,
    /// The registry-global archive set (archive order).
    pub archived_session_ids: Vec<String>,
    /// The registry-global pin set (most recently pinned first).
    pub pinned_session_ids: Vec<String>,
}

impl WorkspaceRegistry {
    /// Assembles the registry over the seams.
    #[must_use]
    pub fn new(
        storage: Box<dyn WorkspaceStorage>,
        paths: Box<dyn PathResolver>,
        headers: Box<dyn SessionHeaders>,
        changes: Box<dyn ChangePublisher>,
        clock: Box<dyn Clock>,
    ) -> Self {
        Self {
            storage,
            paths,
            headers,
            changes,
            clock,
            chain: Mutex::new(()),
            session_paths: Mutex::new(std::collections::BTreeMap::new()),
            feed: Mutex::new(VecDeque::new()),
            feed_watermark: Mutex::new(0),
        }
    }

    /// Runs the startup sequence (the dsh `[Service.init]`): the
    /// pending-mutation recovery, the stored-state validation, the
    /// one-time history bootstrap, the header index rebuild, and the
    /// one-time upgrade backfill.
    ///
    /// # Errors
    ///
    /// An inconsistent stored domain (the open refuses fail-closed), or
    /// a failed one-time history backfill (flagged for retry on the next
    /// activation).
    pub fn start(&self) -> Result<(), RegistryError> {
        let mut state = self.state()?;
        self.recover_pending_mutation(&mut state)?;
        self.rewrite_directory_records()?;
        self.remove_unowned_environments()?;
        self.validate_stored_state(&state)?;
        if !state.initialized {
            self.bootstrap()?;
            state = self.state()?;
        }
        self.validate_stored_state(&state)?;
        self.rebuild_session_index()?;
        // The one-time upgrade backfill (the WEB-02 remediation; PRD
        // 19.2 条 155): the dsh bootstrap merge runs exactly once, so a
        // post-backfill detach or candidate prune must stay stable — the
        // durable flag makes this a single upgrade write, not an
        // every-boot rewrite. A failed run leaves the flag unset, so the
        // next activation retries; the stage-labeled error is the
        // operator's escape hatch for the fail-closed refusal.
        if !state.history_backfill_done {
            self.backfill_membership()
                .map_err(|error| format!("workspace history backfill failed: {error}"))?;
            let mut state = self.state()?;
            state.history_backfill_done = true;
            self.storage.global_set(&state)?;
        }
        // The one-time auto-create backfill (the user-requested follow-up
        // to PRD 19.2 条 155): an initialized registry whose sessions live
        // in directories with no workspace row gets one row per
        // unaccounted canonical cwd. The durable flag keeps a later
        // workspace delete from resurrecting on the next boot.
        if !state.history_auto_create_done {
            // Merge unaccounted headers into existing rows first (sessions
            // created after the first backfill but before this upgrade),
            // then create rows for the remaining unmatched cwds.
            self.backfill_membership()
                .map_err(|error| format!("workspace history backfill failed: {error}"))?;
            self.backfill_create_workspaces()
                .map_err(|error| format!("workspace history auto-create failed: {error}"))?;
            let mut state = self.state()?;
            state.history_auto_create_done = true;
            self.storage.global_set(&state)?;
        }
        // The one-time membership reconcile (the `session/created`
        // auto-attach listener landed after the auto-create upgrade): attach
        // any ordinary session created before that listener to its existing
        // same-path row. Rows are never created here, so a deleted
        // registration stays deleted; the durable flag keeps a later
        // explicit detach from resurrecting.
        let state = self.state()?;
        if !state.history_reconcile_done {
            self.backfill_membership()
                .map_err(|error| format!("workspace history reconcile failed: {error}"))?;
            let mut state = self.state()?;
            state.history_reconcile_done = true;
            self.storage.global_set(&state)?;
        }
        Ok(())
    }

    /// Creates or idempotently resolves one workspace over an existing
    /// directory (the dsh `create`; the adapter wraps the refusals).
    ///
    /// # Errors
    ///
    /// A non-directory or unresolvable path, or a storage refusal.
    pub fn create(&self, path: &str) -> Result<(WorkspaceView, bool), RegistryError> {
        let canonical = self
            .paths
            .canonicalize(path)
            .map_err(|error| format!("cannot create a Workspace at \"{path}\": {error}"))?;
        let is_directory = self
            .paths
            .is_directory(&canonical)
            .map_err(|error| format!("cannot create a Workspace at \"{canonical}\": {error}"))?;
        if !is_directory {
            return Err(format!(
                "cannot create a Workspace at \"{canonical}\": path is not a directory"
            ));
        }
        let _chain = self.lock_chain();
        if let Some(view) = self.resolve_by_canonical(&canonical)? {
            return Ok((view, false));
        }
        let id = uuid::Uuid::new_v4().to_string();
        let environment_id = uuid::Uuid::new_v4().to_string();
        let now = canonical_instant(self.clock.now_ms());
        self.create_environment(&environment_id, &canonical, &now, &now)?;
        let record = WorkspaceRecord {
            path: canonical.clone(),
            title: self.paths.default_title(&canonical),
            default_environment_id: environment_id,
            session_ids: Vec::new(),
            created_at: now.clone(),
            updated_at: now,
        };
        let mut state = self.state()?;
        state.pending_mutation = Some(PendingMutation {
            operation: "create".to_owned(),
            workspace_id: id.clone(),
        });
        self.storage.global_set(&state)?;
        self.storage.put_record(&id, &record.to_value())?;
        state.pending_mutation = None;
        state.initialized = true;
        state.workspace_ids.insert(0, id.clone());
        self.storage.global_set(&state)?;
        // The create write fans into the row frame plus the order
        // change (the dsh fold: a new id upserts, then the order table
        // put publishes the order delta).
        self.publish_row_upsert(&id, &record);
        self.publish_order_frame(&state.workspace_ids);
        Ok((self.record_view(&id, record)?, true))
    }

    /// Initializes or reuses the default Workspace (the dsh
    /// `initializeDefault`): eligible only while the registry and the
    /// session history are both empty; the directory is created
    /// recursively before registration and the initial title is the
    /// requested directory's own final segment (not the canonical one,
    /// so a symlink at that path does not retitle the workspace).
    ///
    /// # Errors
    ///
    /// A storage refusal, or a directory that cannot resolve.
    pub fn initialize_default(
        &self,
        documents_directory: Option<&str>,
        home: &str,
        product: &str,
        leaf: &str,
    ) -> Result<Option<WorkspaceView>, RegistryError> {
        let _chain = self.lock_chain();
        let state = self.state()?;
        if let Some(default) = &state.default_workspace_id {
            // A retained default identity whose registration was deleted
            // permanently disables automatic creation (the dsh judgment:
            // "deleting that registration permanently disables automatic
            // creation") — eligibility ends here either way.
            return self
                .record_of(default)?
                .map(|record| self.record_view(default, record))
                .transpose();
        }
        if !state.workspace_ids.is_empty()
            || !state.archived_session_ids.is_empty()
            || !self.headers.list()?.is_empty()
        {
            return Ok(None);
        }
        let directory =
            Self::resolve_documents_directory(documents_directory, home, product, leaf)?;
        // mkdir -p (the dsh `mkdir(path, {recursive: true})`).
        std::fs::create_dir_all(&directory)
            .map_err(|error| format!("default workspace directory create failed: {error}"))?;
        let title = self.paths.default_title(&directory);
        let canonical = self
            .paths
            .canonicalize(&directory)
            .map_err(|error| format!("Workspace path is not fully qualified: {error}"))?;
        // A session can start outside the chain while directory
        // preparation awaited I/O: the eligibility re-check runs after
        // preparation (the dsh judgment verbatim).
        if !self.headers.list()?.is_empty() {
            return Ok(None);
        }
        let id = uuid::Uuid::new_v4().to_string();
        let environment_id = uuid::Uuid::new_v4().to_string();
        let now = canonical_instant(self.clock.now_ms());
        self.create_environment(&environment_id, &canonical, &now, &now)?;
        let record = WorkspaceRecord {
            path: canonical,
            title,
            default_environment_id: environment_id,
            session_ids: Vec::new(),
            created_at: now.clone(),
            updated_at: now,
        };
        let mut state = state;
        state.pending_mutation = Some(PendingMutation {
            operation: "create".to_owned(),
            workspace_id: id.clone(),
        });
        self.storage.global_set(&state)?;
        self.storage.put_record(&id, &record.to_value())?;
        state.pending_mutation = None;
        state.initialized = true;
        state.default_workspace_id = Some(id.clone());
        state.workspace_ids.insert(0, id.clone());
        self.storage.global_set(&state)?;
        self.publish_row_upsert(&id, &record);
        self.publish_order_frame(&state.workspace_ids);
        Ok(Some(self.record_view(&id, record)?))
    }

    /// Renames one workspace after serializing the title ownership
    /// check (the dsh `rename`; the adapter owns the blank-title and
    /// conflict texts, so the registry returns the plain facts).
    ///
    /// # Errors
    ///
    /// An unknown workspace or a conflicting title, or a storage
    /// refusal.
    pub fn rename(&self, workspace_id: &str, title: &str) -> Result<WorkspaceView, RegistryError> {
        let trimmed = title.trim().to_owned();
        let _chain = self.lock_chain();
        let record = self.require_record(workspace_id)?;
        if trimmed != record.title {
            for (other_id, other) in self.storage.table_entries()? {
                if other_id != workspace_id
                    && self
                        .decode_record(&other)
                        .is_ok_and(|row| row.title == trimmed)
                {
                    return Err(format!("Workspace name '{trimmed}' is already in use"));
                }
            }
            let updated = self.mutate_record(workspace_id, record, |record| {
                record.title = trimmed;
            })?;
            return self.record_view(workspace_id, updated);
        }
        self.record_view(workspace_id, record)
    }

    /// Deletes one registration (the dsh `deleteKnown`): order first,
    /// marker, record, cleanup; `false` when unknown.
    ///
    /// # Errors
    ///
    /// A storage refusal.
    pub fn delete(&self, workspace_id: &str) -> Result<bool, RegistryError> {
        let _chain = self.lock_chain();
        let Some(record) = self.record_of(workspace_id)? else {
            return Ok(false);
        };
        let state = self.state()?;
        let next_state = WorkspaceDomainState {
            pending_mutation: None,
            initialized: true,
            workspace_ids: state
                .workspace_ids
                .iter()
                .filter(|id| *id != workspace_id)
                .cloned()
                .collect(),
            ..state.clone()
        };
        let mut marked = next_state.clone();
        marked.pending_mutation = Some(PendingMutation {
            operation: "delete".to_owned(),
            workspace_id: workspace_id.to_owned(),
        });
        self.storage.global_set(&marked)?;
        self.storage.delete_record(workspace_id)?;
        self.storage
            .delete_environment(&record.default_environment_id)?;
        self.storage.global_set(&next_state)?;
        self.publish_remove_frame(workspace_id);
        if next_state.workspace_ids != state.workspace_ids {
            self.publish_order_frame(&next_state.workspace_ids);
        }
        Ok(true)
    }

    /// Moves one workspace within the display order (the dsh
    /// `insertBefore`; with an anchor it lands before it, without one
    /// it appends). Answers the complete committed order.
    ///
    /// # Errors
    ///
    /// An unknown source or anchor id.
    pub fn insert_before(
        &self,
        workspace_id: &str,
        before_workspace_id: Option<&str>,
    ) -> Result<Vec<String>, RegistryError> {
        let _chain = self.lock_chain();
        let mut state = self.state()?;
        if !state.workspace_ids.iter().any(|id| id == workspace_id) {
            return Err(format!("cannot reorder unknown workspace '{workspace_id}'"));
        }
        if let Some(before) = before_workspace_id
            && !state.workspace_ids.iter().any(|id| id == before)
        {
            return Err(format!("cannot reorder unknown workspace '{before}'"));
        }
        if before_workspace_id == Some(workspace_id) {
            return Ok(state.workspace_ids);
        }
        let without: Vec<String> = state
            .workspace_ids
            .iter()
            .filter(|id| *id != workspace_id)
            .cloned()
            .collect();
        let at = before_workspace_id.map_or(without.len(), |before| {
            without
                .iter()
                .position(|id| id == before)
                .unwrap_or(without.len())
        });
        let mut workspace_ids = without;
        workspace_ids.insert(at, workspace_id.to_owned());
        if workspace_ids == state.workspace_ids {
            return Ok(state.workspace_ids);
        }
        state.workspace_ids.clone_from(&workspace_ids);
        self.storage.global_set(&state)?;
        self.publish_order_frame(&workspace_ids);
        Ok(workspace_ids)
    }

    /// Prepends one session to this workspace's account (the dsh
    /// `entity.attachSession` registry face the session-create chain
    /// drives): an already-accounted id resolves without writing; a new
    /// id's stored header cwd must resolve to an existing directory
    /// equal to the workspace path — unknown ids, missing or invalid
    /// cwd values, and mismatches reject without writing. The
    /// validated canonical cwd publishes into the membership index.
    ///
    /// # Errors
    ///
    /// An unknown workspace, a header that carries no cwd or whose cwd
    /// fails the membership chain, or a storage refusal.
    pub fn attach_session(
        &self,
        workspace_id: &str,
        session_id: &str,
    ) -> Result<WorkspaceView, RegistryError> {
        let _chain = self.lock_chain();
        let record = self.require_record(workspace_id)?;
        if !record.session_ids.iter().any(|id| id == session_id) {
            let rows = self.headers.list()?;
            let header = rows
                .iter()
                .find(|row| row.id == session_id)
                .ok_or_else(|| {
                    format!(
                        "cannot attach session '{session_id}' to workspace '{}': session persistence holds no such session",
                        record.path
                    )
                })?;
            let Some(cwd) = &header.cwd else {
                return Err(format!(
                    "cannot attach session '{session_id}' to workspace '{}': its stored header carries no cwd to validate against",
                    record.path
                ));
            };
            let canonical = self.paths.canonicalize(cwd).map_err(|error| {
                format!(
                    "cannot attach session '{session_id}' to workspace '{}': its cwd '{cwd}' does not resolve, so it cannot be validated: {error}",
                    record.path
                )
            })?;
            if !self.paths.is_directory(&canonical).unwrap_or(false) {
                return Err(format!(
                    "cannot attach session '{session_id}' to workspace '{}': its cwd '{cwd}' is not a directory",
                    record.path
                ));
            }
            if canonical != record.path {
                return Err(format!(
                    "cannot attach session '{session_id}' to workspace '{}': its cwd resolves to '{canonical}'",
                    record.path
                ));
            }
            self.session_paths
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(session_id.to_owned(), canonical);
        }
        let updated = self.mutate_record(workspace_id, record, |record| {
            if !record.session_ids.iter().any(|id| id == session_id) {
                record.session_ids.insert(0, session_id.to_owned());
            }
        })?;
        self.record_view(workspace_id, updated)
    }

    /// Attaches one newly created session to the workspace whose path
    /// matches its canonical cwd, creating that workspace row when none
    /// exists (the fr extension for TUI/CLI sessions, which have no
    /// workspaceId-bearing create face). Subagent children are skipped
    /// (the dsh session.create only attaches ordinary sessions). A
    /// session whose cwd cannot resolve or is not a directory is skipped
    /// without writing.
    ///
    /// # Errors
    ///
    /// A storage refusal.
    pub fn attach_or_create_for_session(&self, session_id: &str) -> Result<(), RegistryError> {
        let _chain = self.lock_chain();
        let rows = self.headers.list()?;
        let Some(header) = rows.iter().find(|row| row.id == session_id) else {
            return Ok(());
        };
        if header.origin.as_deref() == Some("subagent") {
            return Ok(());
        }
        let Some(cwd) = &header.cwd else {
            return Ok(());
        };
        let Ok(canonical) = self.paths.canonicalize(cwd) else {
            return Ok(());
        };
        if !self.paths.is_directory(&canonical).unwrap_or(false) {
            return Ok(());
        }
        self.session_paths
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(session_id.to_owned(), canonical.clone());
        let records: Vec<(String, WorkspaceRecord)> = self
            .storage
            .table_entries()?
            .into_iter()
            .filter_map(|(id, value)| self.decode_record(&value).ok().map(|row| (id, row)))
            .collect();
        if let Some((workspace_id, record)) = records
            .iter()
            .find(|(_, record)| record.path == canonical)
            .cloned()
        {
            if record.session_ids.iter().any(|id| id == session_id) {
                return Ok(());
            }
            self.mutate_record(&workspace_id, record, |record| {
                record.session_ids.insert(0, session_id.to_owned());
            })?;
            return Ok(());
        }
        let id = uuid::Uuid::new_v4().to_string();
        let environment_id = uuid::Uuid::new_v4().to_string();
        let created_at = canonical_instant(header.created_at);
        let now = canonical_instant(self.clock.now_ms());
        self.create_environment(&environment_id, &canonical, &created_at, &now)?;
        let record = WorkspaceRecord {
            path: canonical.clone(),
            title: self.paths.default_title(&canonical),
            default_environment_id: environment_id,
            session_ids: vec![session_id.to_owned()],
            created_at,
            updated_at: now,
        };
        self.storage.put_record(&id, &record.to_value())?;
        self.publish_row_upsert(&id, &record);
        let mut state = self.state()?;
        state.workspace_ids.insert(0, id);
        self.storage.global_set(&state)?;
        self.publish_order_frame(&state.workspace_ids);
        Ok(())
    }

    /// Removes one session from a workspace's account (the dsh
    /// `detachSession` rollback face). Idempotent: an unaccounted session
    /// leaves the record unchanged and does not rewrite storage or publish.
    ///
    /// # Errors
    ///
    /// An unknown workspace or a storage refusal.
    pub fn detach_session(
        &self,
        workspace_id: &str,
        session_id: &str,
    ) -> Result<WorkspaceView, RegistryError> {
        let _chain = self.lock_chain();
        let record = self.require_record(workspace_id)?;
        let updated = self.mutate_record(workspace_id, record, |record| {
            record.session_ids.retain(|id| id != session_id);
        })?;
        self.record_view(workspace_id, updated)
    }

    /// Moves one accounted session within a workspace's manual order
    /// (the dsh `insertSessionBefore`).
    ///
    /// # Errors
    ///
    /// An unknown workspace, an unaccounted session or anchor, or a
    /// storage refusal.
    pub fn insert_session_before(
        &self,
        workspace_id: &str,
        session_id: &str,
        before_session_id: Option<&str>,
    ) -> Result<WorkspaceView, RegistryError> {
        let _chain = self.lock_chain();
        let record = self.require_record(workspace_id)?;
        if !record.session_ids.iter().any(|id| id == session_id) {
            return Err(format!(
                "cannot move session '{session_id}' in workspace '{}': the session is not accounted",
                record.path
            ));
        }
        if let Some(before) = before_session_id
            && !record.session_ids.iter().any(|id| id == before)
        {
            return Err(format!(
                "cannot move session '{session_id}' before '{before}' in workspace '{}': the anchor session is not accounted",
                record.path
            ));
        }
        let updated = self.mutate_record(workspace_id, record, |record| {
            if before_session_id == Some(session_id) {
                return;
            }
            let without: Vec<String> = record
                .session_ids
                .iter()
                .filter(|id| *id != session_id)
                .cloned()
                .collect();
            let mut without = without;
            let at = before_session_id.map_or(without.len(), |before| {
                without
                    .iter()
                    .position(|id| id == before)
                    .unwrap_or(without.len())
            });
            without.insert(at, session_id.to_owned());
            record.session_ids = without;
        })?;
        self.record_view(workspace_id, updated)
    }

    /// Archives one known session (the dsh `archiveSession`): the
    /// activity/stop arms stay provider-composition facts — a
    /// composition without providers archives freely, so fr's absent
    /// provider set never refuses and stopActivity has no providers to
    /// ask. Archiving drops the pin in the same write. An
    /// already-archived id resolves without writing.
    ///
    /// # Errors
    ///
    /// An unknown session (live and persistence both miss), or a
    /// storage refusal.
    pub fn archive_session(&self, session_id: &str) -> Result<Vec<String>, RegistryError> {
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
        let pinned_before = state.pinned_session_ids.clone();
        state.archived_session_ids.push(session_id.to_owned());
        state.pinned_session_ids.retain(|id| id != session_id);
        self.storage.global_set(&state)?;
        self.publish_archived_frame(&state.archived_session_ids);
        if state.pinned_session_ids != pinned_before {
            self.publish_pinned_frame(&state.pinned_session_ids);
        }
        Ok(state.archived_session_ids)
    }

    /// Drops one session from the archive set (the dsh
    /// `unarchiveSession`; idempotent, no existence check).
    ///
    /// # Errors
    ///
    /// A storage refusal.
    pub fn unarchive_session(&self, session_id: &str) -> Result<Vec<String>, RegistryError> {
        let _chain = self.lock_chain();
        let mut state = self.state()?;
        if !state.archived_session_ids.iter().any(|id| id == session_id) {
            return Ok(state.archived_session_ids);
        }
        state.archived_session_ids.retain(|id| id != session_id);
        self.storage.global_set(&state)?;
        self.publish_archived_frame(&state.archived_session_ids);
        Ok(state.archived_session_ids)
    }

    /// Pins one known unarchived session (the dsh `pinSession`,
    /// prepending to the pin set).
    ///
    /// # Errors
    ///
    /// An archived or unknown session, or a storage refusal.
    pub fn pin_session(&self, session_id: &str) -> Result<Vec<String>, RegistryError> {
        let _chain = self.lock_chain();
        let mut state = self.state()?;
        if state.pinned_session_ids.iter().any(|id| id == session_id) {
            return Ok(state.pinned_session_ids);
        }
        if state.archived_session_ids.iter().any(|id| id == session_id) {
            return Err(format!(
                "cannot pin session '{session_id}': the session is archived"
            ));
        }
        if !self.session_known(session_id)? {
            return Err(format!(
                "cannot pin session '{session_id}': live sessions and session persistence hold no such session"
            ));
        }
        state.pinned_session_ids.insert(0, session_id.to_owned());
        self.storage.global_set(&state)?;
        self.publish_pinned_frame(&state.pinned_session_ids);
        Ok(state.pinned_session_ids)
    }

    /// Drops one session's pin (the dsh `unpinSession`; idempotent).
    ///
    /// # Errors
    ///
    /// A storage refusal.
    pub fn unpin_session(&self, session_id: &str) -> Result<Vec<String>, RegistryError> {
        let _chain = self.lock_chain();
        let mut state = self.state()?;
        if !state.pinned_session_ids.iter().any(|id| id == session_id) {
            return Ok(state.pinned_session_ids);
        }
        state.pinned_session_ids.retain(|id| id != session_id);
        self.storage.global_set(&state)?;
        self.publish_pinned_frame(&state.pinned_session_ids);
        Ok(state.pinned_session_ids)
    }

    /// The complete synchronous projection (the dsh `feed.baseline`).
    ///
    /// # Errors
    ///
    /// A storage refusal, or an order referencing a missing row.
    pub fn baseline(&self) -> Result<WorkspaceBaseline, RegistryError> {
        let state = self.state()?;
        let mut items = Vec::with_capacity(state.workspace_ids.len());
        for id in &state.workspace_ids {
            let Some(record) = self.record_of(id)? else {
                return Err(format!(
                    "workspace registry order references missing workspace '{id}'"
                ));
            };
            items.push(self.record_view(id, record)?);
        }
        Ok(WorkspaceBaseline {
            items,
            archived_session_ids: state.archived_session_ids,
            pinned_session_ids: state.pinned_session_ids,
        })
    }

    /// The follow queue's current watermark WITHOUT draining (a new
    /// follow generation opens here: it never steals the frames another
    /// live stream has not polled yet — the dsh per-generation feed
    /// semantics over one process-local queue).
    ///
    /// # Errors
    ///
    /// Never in practice (the queue is memory); the shape keeps the wire
    /// face uniform.
    pub fn follow_watermark(&self) -> Result<u64, RegistryError> {
        Ok(*self
            .feed_watermark
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner))
    }

    /// The follow increment poll: drains the queued frames since
    /// `cursor` and answers the new watermark (the adapter-poll tail's
    /// domain half).
    ///
    /// # Errors
    ///
    /// Never in practice (the queue is memory); the shape keeps the
    /// wire face uniform.
    pub fn follow_poll(&self, cursor: u64) -> Result<(Vec<Value>, u64), RegistryError> {
        let mut feed = self
            .feed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut frames = Vec::new();
        let mut current = cursor;
        while let Some(queued) = feed.front() {
            if queued.watermark <= cursor {
                break;
            }
            current = queued.watermark;
            frames.push(queued.frame.clone());
            feed.pop_front();
        }
        drop(feed);
        Ok((frames, current))
    }

    // ---- internals -------------------------------------------------

    /// Locks and returns the write-chain guard.
    fn lock_chain(&self) -> MutexGuard<'_, ()> {
        self.chain
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Reads the global state (decoding the stored document; the
    /// pre-commit value is the prepared snapshot's).
    fn state(&self) -> Result<WorkspaceDomainState, RegistryError> {
        let value = self.storage.global_get()?;
        if value.is_null() {
            return Ok(WorkspaceDomainState::initial());
        }
        WorkspaceDomainState::from_value(&value)
            .map_err(|error| format!("workspace domain is inconsistent: {error}"))
    }

    /// Reads one stored row.
    fn record_of(&self, id: &str) -> Result<Option<WorkspaceRecord>, RegistryError> {
        let entries = self.storage.table_entries()?;
        for (key, value) in entries {
            if key == id {
                return self
                    .decode_record(&value)
                    .map(Some)
                    .map_err(|error| format!("workspace '{id}' record is malformed: {error}"));
            }
        }
        Ok(None)
    }

    /// Reads one stored row or fails (the dsh `requireWorkspace`).
    fn require_record(&self, id: &str) -> Result<WorkspaceRecord, RegistryError> {
        self.record_of(id)?
            .ok_or_else(|| format!("Workspace \"{id}\" not found"))
    }

    /// Whether a session is header-indexed or present in a fresh
    /// persistence listing (the dsh `sessionKnown`; storage faults
    /// propagate — they never masquerade as unknown).
    fn session_known(&self, session_id: &str) -> Result<bool, RegistryError> {
        if self
            .session_paths
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(session_id)
        {
            return Ok(true);
        }
        self.rebuild_session_index()?;
        Ok(self
            .session_paths
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(session_id))
    }

    /// Rebuilds the canonical-cwd header index (the dsh
    /// `replaceHeaderIndex`; a cwd that fails to resolve or is not a
    /// directory stays out of the index — the filtered-candidate
    /// semantics).
    fn rebuild_session_index(&self) -> Result<(), RegistryError> {
        let rows = self.headers.list()?;
        let mut index = self
            .session_paths
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        index.clear();
        for row in rows {
            let Some(cwd) = row.cwd else { continue };
            let Ok(canonical) = self.paths.canonicalize(&cwd) else {
                continue;
            };
            if !self.paths.is_directory(&canonical).unwrap_or(false) {
                continue;
            }
            index.insert(row.id, canonical);
        }
        drop(index);
        Ok(())
    }

    /// Backfills historical headers into same-path workspaces exactly
    /// once (the WEB-02 remediation; the fr upgrade over the dsh
    /// one-time bootstrap — PRD 19.2 条 155, gated by the durable
    /// `historyBackfillDone` flag `start()` checks): an initialized
    /// registry predating its sessions (or sessions created outside the
    /// attach chain) would otherwise never account them. Every indexed
    /// header whose canonical cwd equals an existing workspace's path
    /// joins that row's account when nothing accounts it yet, reusing
    /// the dsh bootstrap's historical merge arm verbatim: the historical
    /// ids sort newest-first with the id tiebreak and sit ahead of the
    /// stored order, the row writes directly (never `mutate_record`, so
    /// the candidate prune cannot drop a stored member during the boot
    /// write), one upsert frame per changed row, zero writes and frames
    /// when nothing changed, and the registry order stays untouched. A
    /// header whose cwd matches no workspace stays unaccounted — rows
    /// are never created here, so a deleted registration stays deleted
    /// (the dsh delete semantics: its sessions appear under Ungrouped).
    fn backfill_membership(&self) -> Result<(), RegistryError> {
        let _chain = self.lock_chain();
        let index = self
            .session_paths
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let mut records: Vec<(String, WorkspaceRecord)> = self
            .storage
            .table_entries()?
            .into_iter()
            .filter_map(|(id, value)| self.decode_record(&value).ok().map(|row| (id, row)))
            .collect();
        let mut accounted: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for (_, record) in &records {
            for session in &record.session_ids {
                accounted.insert(session.clone());
            }
        }
        // The unaccounted headers grouped by the workspace path they
        // canonical-cwd match (rows only — a path with no row stays out).
        let mut by_path: std::collections::BTreeMap<String, Vec<(String, i64)>> =
            std::collections::BTreeMap::new();
        for row in self.headers.list()? {
            if row.origin.as_deref() == Some("subagent") {
                continue;
            }
            let Some(canonical) = index.get(&row.id) else {
                continue;
            };
            if accounted.contains(&row.id)
                || !records.iter().any(|(_, record)| &record.path == canonical)
            {
                continue;
            }
            by_path
                .entry(canonical.clone())
                .or_default()
                .push((row.id.clone(), row.created_at));
        }
        for (path, mut historical) in by_path {
            // The dsh `compareHeaders`: newest first, id as the tiebreak.
            historical
                .sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
            let Some((id, record)) = records.iter_mut().find(|(_, record)| record.path == path)
            else {
                continue; // unreachable: by_path keys come from `records` matches
            };
            // The dsh bootstrap's sessionIds expression verbatim:
            // [...historical, ...current not in historical].
            let mut merged: Vec<String> = historical
                .iter()
                .map(|(session, _)| session.clone())
                .collect();
            for session in &record.session_ids {
                if !merged.contains(session) {
                    merged.push(session.clone());
                }
            }
            if merged == record.session_ids {
                continue;
            }
            record.session_ids = merged;
            record.updated_at = canonical_instant(self.clock.now_ms());
            self.storage.put_record(id, &record.to_value())?;
            self.publish_row_upsert(id, record);
        }
        Ok(())
    }

    /// Creates one workspace row per unaccounted canonical cwd exactly
    /// once (the user-requested follow-up to PRD 19.2 条 155): the
    /// initialized registry's sessions created outside the attach chain
    /// (TUI/CLI) live in directories with no row, so the sidebar shows
    /// them under Ungrouped forever. This one-time upgrade groups the
    /// unaccounted headers by canonical cwd, creates a row per group
    /// (newest-first members, the dsh bootstrap shape), publishes one
    /// upsert per row, and re-orders the registry by newest header time
    /// (the dsh bootstrap order). The durable `historyAutoCreateDone`
    /// flag keeps a later workspace delete from resurrecting.
    #[expect(
        clippy::too_many_lines,
        reason = "the one-time auto-create backfill is one transaction (group, create, publish, reorder); splitting it would obscure the atomic flag semantics"
    )]
    fn backfill_create_workspaces(&self) -> Result<(), RegistryError> {
        let _chain = self.lock_chain();
        let index = self
            .session_paths
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let rows = self.headers.list()?;
        let mut records: Vec<(String, WorkspaceRecord)> = self
            .storage
            .table_entries()?
            .into_iter()
            .filter_map(|(id, value)| self.decode_record(&value).ok().map(|row| (id, row)))
            .collect();
        let mut by_path: std::collections::BTreeMap<String, String> = records
            .iter()
            .map(|(id, record)| (record.path.clone(), id.clone()))
            .collect();
        let mut accounted: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for (_, record) in &records {
            for session in &record.session_ids {
                accounted.insert(session.clone());
            }
        }
        let mut newest_by_path: std::collections::BTreeMap<String, i64> =
            std::collections::BTreeMap::new();
        let mut groups: std::collections::BTreeMap<String, Vec<(String, i64)>> =
            std::collections::BTreeMap::new();
        for row in &rows {
            if row.origin.as_deref() == Some("subagent") {
                continue;
            }
            let Some(canonical) = index.get(&row.id) else {
                continue;
            };
            newest_by_path
                .entry(canonical.clone())
                .and_modify(|newest| *newest = (*newest).max(row.created_at))
                .or_insert(row.created_at);
            if accounted.contains(&row.id) || by_path.contains_key(canonical) {
                continue;
            }
            groups
                .entry(canonical.clone())
                .or_default()
                .push((row.id.clone(), row.created_at));
        }
        let mut created = false;
        for (path, mut headers) in groups {
            headers.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
            let session_ids: Vec<String> = headers.iter().map(|(id, _)| id.clone()).collect();
            if session_ids.is_empty() {
                continue;
            }
            let newest = headers
                .iter()
                .map(|(_, created_at)| *created_at)
                .max()
                .unwrap_or(0);
            let created_at = canonical_instant(newest);
            let id = uuid::Uuid::new_v4().to_string();
            let environment_id = uuid::Uuid::new_v4().to_string();
            self.create_environment(&environment_id, &path, &created_at, &created_at)?;
            let record = WorkspaceRecord {
                path: path.clone(),
                title: self.paths.default_title(&path),
                default_environment_id: environment_id,
                session_ids,
                created_at: created_at.clone(),
                updated_at: created_at,
            };
            self.storage.put_record(&id, &record.to_value())?;
            self.publish_row_upsert(&id, &record);
            by_path.insert(path, id);
            created = true;
        }
        if !created {
            return Ok(());
        }
        // Re-order by newest header time (the dsh bootstrap order), with
        // the prior registry order as the tiebreak for rows with no
        // headers (e.g. an explicitly created empty workspace).
        let mut state = self.state()?;
        let prior: std::collections::BTreeMap<String, usize> = state
            .workspace_ids
            .iter()
            .enumerate()
            .map(|(index, id)| (id.clone(), index))
            .collect();
        records = self
            .storage
            .table_entries()?
            .into_iter()
            .filter_map(|(id, value)| self.decode_record(&value).ok().map(|row| (id, row)))
            .collect();
        let mut order: Vec<(String, i64, usize)> = records
            .into_iter()
            .map(|(id, record)| {
                let rank = newest_by_path
                    .get(&record.path)
                    .copied()
                    .unwrap_or(i64::MIN);
                let prior_rank = prior.get(&id).copied().unwrap_or(usize::MAX);
                (id, rank, prior_rank)
            })
            .collect();
        order.sort_by(|left, right| {
            right
                .1
                .cmp(&left.1)
                .then_with(|| left.2.cmp(&right.2))
                .then_with(|| left.0.cmp(&right.0))
        });
        let workspace_ids: Vec<String> = order.into_iter().map(|(id, _, _)| id).collect();
        if workspace_ids != state.workspace_ids {
            state.workspace_ids.clone_from(&workspace_ids);
            self.storage.global_set(&state)?;
            self.publish_order_frame(&state.workspace_ids);
        }
        Ok(())
    }

    /// The single record write path (the dsh `entity.mutate`): run the
    /// change, stamp `updatedAt`, prune the filtered candidates, write
    /// the row, and republish the upsert frame. A change that touches
    /// nothing (same title, same order) writes nothing and emits
    /// nothing.
    fn mutate_record(
        &self,
        id: &str,
        current: WorkspaceRecord,
        change: impl FnOnce(&mut WorkspaceRecord),
    ) -> Result<WorkspaceRecord, RegistryError> {
        let mut next = current;
        change(&mut next);
        next.session_ids = self.filter_candidates(&next.session_ids, &next.path);
        if next == self.require_record(id)? {
            return Ok(next);
        }
        next.updated_at = canonical_instant(self.clock.now_ms());
        self.storage.put_record(id, &next.to_value())?;
        self.publish_row_upsert(id, &next);
        Ok(next)
    }

    /// Filters the candidate account by the canonical-cwd membership
    /// check (the dsh `candidateMatches`: the indexed canonical path
    /// equals the workspace path; a session whose cwd once validated
    /// stays accounted until its header changes — the dsh
    /// missing-session preservation arm rides the same index).
    fn filter_candidates(&self, session_ids: &[String], path: &str) -> Vec<String> {
        let index = self
            .session_paths
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        session_ids
            .iter()
            .filter(|id| index.get(*id).is_some_and(|canonical| canonical == path))
            .cloned()
            .collect()
    }

    /// Resolves by canonical path without creating (the dsh
    /// `resolveByPath`).
    fn resolve_by_canonical(
        &self,
        canonical: &str,
    ) -> Result<Option<WorkspaceView>, RegistryError> {
        let entries = self.storage.table_entries()?;
        for (id, value) in entries {
            if let Ok(record) = self.decode_record(&value)
                && record.path == canonical
            {
                return Ok(Some(self.record_view(&id, record)?));
            }
        }
        Ok(None)
    }

    /// Completes the one mutation explicitly named by durable state
    /// (the dsh `recoverPendingMutation`; this path never guesses which
    /// operation created a row from its shape alone).
    fn recover_pending_mutation(
        &self,
        state: &mut WorkspaceDomainState,
    ) -> Result<(), RegistryError> {
        let Some(pending) = state.pending_mutation.clone() else {
            return Ok(());
        };
        if state.workspace_ids.contains(&pending.workspace_id) {
            return Err(format!(
                "workspace domain is inconsistent: pending {} workspace '{}' is still present in registry order",
                pending.operation, pending.workspace_id
            ));
        }
        self.storage.delete_record(&pending.workspace_id)?;
        state.pending_mutation = None;
        self.storage.global_set(state)?;
        Ok(())
    }

    /// Validates the stored state (the dsh `validateStoredState`):
    /// order/row coherence, unique paths, one account per session.
    fn validate_stored_state(&self, state: &WorkspaceDomainState) -> Result<(), RegistryError> {
        let rows = self.storage.table_entries()?;
        // The duplicate scan completes before the missing-row scan (the
        // dsh validateStoredState order: order coherence first, then
        // row coherence).
        let mut order = std::collections::BTreeSet::new();
        for id in &state.workspace_ids {
            if !order.insert(id.clone()) {
                return Err(format!(
                    "workspace domain is inconsistent: registry order repeats workspace '{id}'"
                ));
            }
        }
        for id in &state.workspace_ids {
            if !rows.iter().any(|(key, _)| key == id) {
                return Err(format!(
                    "workspace domain is inconsistent: registry order references missing workspace '{id}'"
                ));
            }
        }
        if state.initialized && order.len() != rows.len() {
            let orphan = rows
                .iter()
                .find(|(key, _)| !order.contains(key))
                .map(|(key, _)| key.clone())
                .unwrap_or_default();
            return Err(format!(
                "workspace domain is inconsistent: workspace '{orphan}' is absent from registry order"
            ));
        }
        let mut environments = std::collections::BTreeSet::new();
        for (id, value) in self.storage.environment_entries()? {
            EnvironmentRecord::from_value(&value).map_err(|error| {
                format!(
                    "workspace domain is inconsistent: environment '{id}' record is malformed: {error}"
                )
            })?;
            environments.insert(id);
        }
        let mut owners = std::collections::BTreeMap::new();
        let mut paths = std::collections::BTreeMap::new();
        let mut accounted = std::collections::BTreeMap::new();
        for (id, value) in &rows {
            let record = self.decode_record(value).map_err(|error| {
                format!(
                    "workspace domain is inconsistent: workspace '{id}' record is malformed: {error}"
                )
            })?;
            if !environments.contains(&record.default_environment_id) {
                return Err(format!(
                    "workspace domain is inconsistent: workspace '{id}' names the missing environment '{}'",
                    record.default_environment_id
                ));
            }
            if let Some(holder) = owners.get(&record.default_environment_id) {
                return Err(format!(
                    "workspace domain is inconsistent: environment '{}' is named by both workspace '{holder}' and workspace '{id}'",
                    record.default_environment_id
                ));
            }
            owners.insert(record.default_environment_id.clone(), id.clone());
            if let Some(holder) = paths.get(&record.path) {
                return Err(format!(
                    "workspace domain is inconsistent: path '{}' is claimed by both workspace '{holder}' and workspace '{id}'",
                    record.path
                ));
            }
            paths.insert(record.path.clone(), id.clone());
            for session in &record.session_ids {
                if let Some(holder) = accounted.get(session) {
                    return Err(format!(
                        "workspace domain is inconsistent: session '{session}' is accounted by both workspace '{holder}' and workspace '{id}'"
                    ));
                }
                accounted.insert(session.clone(), id.clone());
            }
        }
        Ok(())
    }

    /// The one-time history bootstrap (the dsh `bootstrap`): group the
    /// stored headers by canonical cwd, newest group first (path as the
    /// tiebreak), create one workspace per unaccounted group, and
    /// commit the initialized order. Within one group the headers sort
    /// newest-first with the id as the tiebreak (the dsh
    /// `compareHeaders`).
    #[expect(
        clippy::too_many_lines,
        reason = "the bootstrap mirrors the dsh algorithm one arm per stage; splitting it would hide the correspondence"
    )]
    fn bootstrap(&self) -> Result<(), RegistryError> {
        struct Group {
            path: String,
            headers: Vec<(String, i64)>,
            newest_at: i64,
        }
        let rows = self.headers.list()?;
        let mut groups: Vec<Group> = Vec::new();
        {
            let mut index = self
                .session_paths
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for row in &rows {
                let Some(cwd) = row.cwd.clone() else { continue };
                let Ok(canonical) = self.paths.canonicalize(&cwd) else {
                    continue;
                };
                if !self.paths.is_directory(&canonical).unwrap_or(false) {
                    continue;
                }
                index.insert(row.id.clone(), canonical.clone());
                if let Some(group) = groups
                    .iter_mut()
                    .find(|group: &&mut Group| group.path == canonical)
                {
                    group.headers.push((row.id.clone(), row.created_at));
                    if row.created_at > group.newest_at {
                        group.newest_at = row.created_at;
                    }
                } else {
                    groups.push(Group {
                        path: canonical,
                        headers: vec![(row.id.clone(), row.created_at)],
                        newest_at: row.created_at,
                    });
                }
            }
            drop(index);
        }
        // Newest group first, then path order as the tiebreak (the dsh
        // sort: `right.newestAt - left.newestAt || path localeCompare`).
        groups.sort_by(|left, right| {
            right
                .newest_at
                .cmp(&left.newest_at)
                .then_with(|| left.path.cmp(&right.path))
        });
        // The per-group header order: newest first, id as the tiebreak
        // (the dsh `compareHeaders`: `right.createdAt - left.createdAt
        // || id.localeCompare`).
        for group in &mut groups {
            group
                .headers
                .sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
        }
        let mut state = self.state()?;
        let existing: Vec<(String, WorkspaceRecord)> = self
            .storage
            .table_entries()?
            .into_iter()
            .filter_map(|(id, value)| self.decode_record(&value).ok().map(|row| (id, row)))
            .collect();
        let mut accounted: std::collections::BTreeMap<String, String> =
            std::collections::BTreeMap::new();
        for (id, record) in &existing {
            for session in &record.session_ids {
                accounted.insert(session.clone(), id.clone());
            }
        }
        let mut workspace_ids = state.workspace_ids.clone();
        for group in &groups {
            let session_ids: Vec<String> = group
                .headers
                .iter()
                .map(|(id, _)| id.clone())
                .filter(|id| !accounted.contains_key(id))
                .collect();
            if session_ids.is_empty() {
                continue;
            }
            if let Some((existing_id, existing_record)) = existing
                .iter()
                .find(|(_, record)| record.path == group.path)
                .cloned()
            {
                // The dsh merge arm: the historical headers join the
                // existing row's account AHEAD of its stored order
                // ([...historical, ...current not in historical], the dsh
                // bootstrap's sessionIds expression verbatim).
                let mut merged = session_ids.clone();
                for session in &existing_record.session_ids {
                    if !merged.contains(session) {
                        merged.push(session.clone());
                    }
                }
                for session in &merged {
                    accounted.insert(session.clone(), existing_id.clone());
                }
                if merged != existing_record.session_ids {
                    let mut updated = existing_record.clone();
                    updated.session_ids = merged;
                    updated.updated_at = canonical_instant(self.clock.now_ms());
                    self.storage.put_record(&existing_id, &updated.to_value())?;
                    self.publish_row_upsert(&existing_id, &updated);
                }
                continue;
            }
            let id = uuid::Uuid::new_v4().to_string();
            let environment_id = uuid::Uuid::new_v4().to_string();
            let created_at = canonical_instant(group.newest_at);
            self.create_environment(&environment_id, &group.path, &created_at, &created_at)?;
            let record = WorkspaceRecord {
                path: group.path.clone(),
                title: self.paths.default_title(&group.path),
                default_environment_id: environment_id,
                session_ids: session_ids.clone(),
                created_at: created_at.clone(),
                updated_at: created_at,
            };
            for session in &session_ids {
                accounted.insert(session.clone(), id.clone());
            }
            self.storage.put_record(&id, &record.to_value())?;
            workspace_ids.push(id.clone());
            self.publish_row_upsert(&id, &record);
        }
        state.initialized = true;
        let order_changed = state.workspace_ids != workspace_ids;
        if order_changed {
            state.workspace_ids = workspace_ids;
        }
        self.storage.global_set(&state)?;
        if order_changed {
            self.publish_order_frame(&state.workspace_ids);
        }
        Ok(())
    }

    /// Queues one follow frame with the next watermark.
    fn publish_frame(&self, frame: &Value) {
        let mut watermark = self
            .feed_watermark
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *watermark += 1;
        let watermark_value = *watermark;
        drop(watermark);
        let queued = QueuedFrame {
            watermark: watermark_value,
            frame: frame.clone(),
        };
        {
            let mut feed = self
                .feed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            feed.push_back(queued);
            // The bounded queue: a follower that never polls cannot pin the
            // whole mutation history in memory; a dropped frame is one the
            // next baseline resync replaces (the dsh reconnect contract:
            // every generation opens with a complete baseline).
            while feed.len() > FEED_QUEUE_CAP {
                feed.pop_front();
            }
            drop(feed);
        }
        // The bus emit stays advisory (the dsh emit-and-continue); the
        // frames are the delivery channel.
        self.changes.changed(frame);
    }

    /// Publishes one remove frame.
    fn publish_remove_frame(&self, id: &str) {
        self.publish_frame(&json!({ "type": "remove", "workspaceId": id }));
    }

    /// Publishes one order frame.
    fn publish_order_frame(&self, workspace_ids: &[String]) {
        self.publish_frame(&json!({ "type": "order", "workspaceIds": workspace_ids }));
    }

    /// Publishes one archived frame.
    fn publish_archived_frame(&self, archived: &[String]) {
        self.publish_frame(&json!({ "type": "archived", "archivedSessionIds": archived }));
    }

    /// Publishes one pinned frame.
    fn publish_pinned_frame(&self, pinned: &[String]) {
        self.publish_frame(&json!({ "type": "pinned", "pinnedSessionIds": pinned }));
    }

    /// Resolves the documents directory for the default workspace (the
    /// dsh `defaultWorkspaceDirectory` linux arm + the configured
    /// override; XDG reports the home directory when this user
    /// directory is disabled, which refuses like the empty arm).
    fn resolve_documents_directory(
        override_directory: Option<&str>,
        home: &str,
        product: &str,
        leaf: &str,
    ) -> Result<String, RegistryError> {
        let directory = if let Some(configured) = override_directory {
            configured.to_owned()
        } else {
            let output = std::process::Command::new("xdg-user-dir")
                .arg("DOCUMENTS")
                .stdin(std::process::Stdio::null())
                .output()
                .map_err(|error| format!("system Documents directory is unavailable: {error}"))?;
            let text = String::from_utf8_lossy(&output.stdout)
                .trim_end_matches(['\r', '\n'])
                .to_owned();
            if text.is_empty() || std::path::Path::new(&text) == std::path::Path::new(home) {
                return Err("system Documents directory is unavailable".to_owned());
            }
            text
        };
        Ok(std::path::Path::new(&directory)
            .join(product)
            .join(leaf)
            .display()
            .to_string())
    }
}
