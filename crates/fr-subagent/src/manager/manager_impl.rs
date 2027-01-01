use super::{
    Activation, ActivationPool, ChildRoute, Config, Delivery, Provider, Resource, Seams,
    current_provider, is_terminal,
};
use crate::domain::SubagentError;
use crate::names::{address, join_path, parent_agent_path};
use serde_json::Value;
use std::sync::Arc;
use std::sync::Mutex;

/// Marks one settlement delivery as in flight for its parent session for
/// the guard's whole lifetime (RAII; a panicking delivery also clears the
/// mark on unwind).
pub(super) struct DeliveryInFlight<'a>(&'a Manager, String);

impl<'a> DeliveryInFlight<'a> {
    pub(super) fn new(manager: &'a Manager, parent_id: String) -> Self {
        manager
            .in_flight_deliveries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(parent_id.clone());
        Self(manager, parent_id)
    }
}

impl Drop for DeliveryInFlight<'_> {
    fn drop(&mut self) {
        self.0
            .in_flight_deliveries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.1);
    }
}

/// The per-session catalog cache cap: bounded so a long-lived host that
/// lists many sessions cannot retain every catalog state forever.
pub const CATALOG_CACHE_CAP: usize = 256;

/// One cached catalog fold cut for a session: the number of events
/// already folded, the inherited boundary, and the folded projection
/// state. The cache advances from `total` on every listing instead of
/// re-reading and re-folding the whole transcript.
#[derive(Debug, Clone)]
pub(super) struct CatalogCacheEntry {
    /// The fork-inherited event count paired with the header.
    pub(super) inherited_event_count: u64,
    /// The number of events already folded into `state`.
    pub(super) total: u64,
    /// The immutable session header paired with the fold.
    pub(super) header: Value,
    /// The stored artifact revision paired with the fold, when the source
    /// reported one.
    pub(super) revision: Option<String>,
    /// The folded catalog projection state.
    pub(super) state: Value,
    /// The last tail-probe failure already reported for this cached cut, so
    /// a persistent fallback logs once rather than on every poll.
    pub(super) last_tail_error: Option<String>,
}

/// The bounded per-session catalog fold cache: entries by session id plus
/// insertion order for FIFO eviction (a refreshed entry moves to the back).
#[derive(Default)]
pub(super) struct CatalogCache {
    pub(super) entries: std::collections::BTreeMap<String, CatalogCacheEntry>,
    pub(super) order: std::collections::VecDeque<String>,
}

impl CatalogCache {
    /// Returns one cached fold cut.
    pub(super) fn get(&self, id: &str) -> Option<&CatalogCacheEntry> {
        self.entries.get(id)
    }

    /// Inserts or refreshes one cached fold cut, evicting the oldest entry
    /// when the cap is exceeded.
    pub(super) fn insert(&mut self, id: String, entry: CatalogCacheEntry) {
        self.order.retain(|existing| existing != &id);
        self.order.push_back(id.clone());
        self.entries.insert(id, entry);
        while self.entries.len() > CATALOG_CACHE_CAP {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.entries.remove(&oldest);
        }
    }

    /// Drops one session's cached fold cut.
    pub(super) fn remove(&mut self, id: &str) {
        self.entries.remove(id);
        self.order.retain(|existing| existing != id);
    }
}

/// The continuation manager.
pub struct Manager {
    pub(super) seams: Arc<dyn Seams>,
    pub(super) config: Config,
    /// The registered providers by name (insertion order kept for
    /// deterministic listing).
    pub(super) providers: Mutex<Vec<Provider>>,
    /// The resident activations by durable child id.
    pub(super) resident: Mutex<std::collections::BTreeMap<String, Activation>>,
    /// Settlements that arrived before their run registered (drained by
    /// `start_external` under the same lock handshake).
    pub(super) pending_external:
        Mutex<std::collections::BTreeMap<String, crate::domain::SubagentResult>>,
    /// The per-child operation serializer (dsh `ChildLock`).
    pub(super) locks: Mutex<std::collections::BTreeMap<String, Arc<Mutex<()>>>>,
    /// The managed session ids by their root, for the join probe.
    pub(super) roots: Mutex<std::collections::BTreeMap<String, Arc<ActivationPool>>>,
    /// Parent session ids with a settlement delivery still in flight: the
    /// result cell turns the descendant probe terminal before the
    /// delivery's inbox splice lands, and a `waitForChildren` probe inside
    /// that window must keep reporting progressing — otherwise the runner
    /// exits mid-delivery and the teardown wave reclaims live grants under
    /// the followup turn (the 2026-11-11 delegate exit race).
    pub(super) in_flight_deliveries: Mutex<std::collections::BTreeSet<String>>,
    /// Caller-owned activation result cells by child id (the dsh
    /// `SubagentActivation.result` promise face; retained until the
    /// caller disposes the activation).
    pub(super) caller_results: Mutex<
        std::collections::BTreeMap<String, Arc<Mutex<Option<crate::domain::SubagentResult>>>>,
    >,
    /// Per-session incremental catalog folds: a listing refreshes only
    /// the events appended since the last refresh instead of re-reading
    /// the whole transcript (the TUI polls `listDescendants` while any
    /// delegation runs). Bounded so many listed sessions cannot grow the
    /// map without limit.
    pub(super) catalog_cache: Mutex<CatalogCache>,
    /// Sibling-unique child names per creator (dsh `SiblingNameReservations`):
    /// the committed catalog names merged with in-flight reservations, so
    /// two concurrent creations never reserve the same default `agent-N`.
    /// Names are permanent and append-only like the catalog itself.
    pub(super) catalog_names:
        Mutex<std::collections::HashMap<String, std::collections::BTreeSet<String>>>,
    /// Immutable session headers read by the depth/delegation context
    /// providers; caching avoids two persistence probes per child step.
    pub(super) header_cache: Mutex<std::collections::HashMap<String, Value>>,
}

impl std::fmt::Debug for Manager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Manager")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl Manager {
    /// One manager over the consumed seams and the host configuration.
    #[must_use]
    pub fn new(seams: Arc<dyn Seams>, config: Config) -> Self {
        Self {
            seams,
            config,
            providers: Mutex::new(Vec::new()),
            resident: Mutex::new(std::collections::BTreeMap::new()),
            pending_external: Mutex::new(std::collections::BTreeMap::new()),
            locks: Mutex::new(std::collections::BTreeMap::new()),
            roots: Mutex::new(std::collections::BTreeMap::new()),
            in_flight_deliveries: Mutex::new(std::collections::BTreeSet::new()),
            caller_results: Mutex::new(std::collections::BTreeMap::new()),
            catalog_cache: Mutex::new(CatalogCache::default()),
            catalog_names: Mutex::new(std::collections::HashMap::new()),
            header_cache: Mutex::new(std::collections::HashMap::new()),
        }
    }
    /// The per-child operation mutex (dsh `ChildLock.run`).
    ///
    /// # Panics
    ///
    /// Panics when the child-lock registry's lock is poisoned; a prior
    /// holder panicked mid-operation.
    pub(super) fn child_lock(&self, child_id: &str) -> Arc<Mutex<()>> {
        Arc::clone(
            self.locks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entry(child_id.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }
    /// The host configuration snapshot (the runtime face's resolver).
    #[must_use]
    pub const fn config(&self) -> &Config {
        &self.config
    }
    /// The persisted delegation depth of one session (the depth-context
    /// provider's read).
    ///
    /// # Errors
    ///
    /// The observation refusal.
    pub fn header_depth(&self, session_id: &str) -> Result<u64, String> {
        let header = self.cached_header(session_id)?;
        crate::depth::delegation_depth_of(
            header
                .get("delegationDepth")
                .and_then(serde_json::Value::as_u64),
            None,
        )
    }

    fn cached_header(&self, session_id: &str) -> Result<Value, String> {
        let cached = self
            .header_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session_id)
            .cloned();
        if let Some(header) = cached {
            return Ok(header);
        }
        let header = self.seams.session_header(session_id)?;
        let mut cache = self
            .header_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if cache.len() >= CATALOG_CACHE_CAP
            && let Some(oldest) = cache.keys().next().cloned()
        {
            cache.remove(&oldest);
        }
        cache.insert(session_id.to_owned(), header.clone());
        drop(cache);
        Ok(header)
    }
    /// Whether one session is a delegated child (the delegation-context
    /// provider's filter).
    ///
    /// dsh registers `subagent:delegation` on the child realm's own
    /// creation context, so the statement belongs to every session the
    /// persisted header marks `origin: "subagent"` — not to the subset
    /// currently resident. Reading residency alone lost the statement on
    /// every cold resume (`session/resume`, `--session-id`): the child is
    /// still a delegated child, but the resident map no longer holds it,
    /// so the model ran as a top-level agent without the fixed-scope
    /// instruction. The observation read is the authoritative source; a
    /// refused read knows nothing and answers false.
    ///
    /// # Panics
    ///
    /// Panics when the resident map's lock is poisoned; a prior holder
    /// panicked mid-operation.
    #[must_use]
    pub fn is_delegated_child(&self, session_id: &str) -> bool {
        if let Ok(header) = self.cached_header(session_id)
            && header.get("origin").and_then(Value::as_str) == Some("subagent")
        {
            return true;
        }
        let resident = self
            .resident
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        resident
            .values()
            .any(|activation| activation.child_id == session_id)
    }
    /// The live structured runtime of one session (the scoped provider
    /// and section endpoints' read).
    ///
    /// # Panics
    ///
    /// Panics when the resident map's lock is poisoned; a prior holder
    /// panicked mid-operation.
    #[must_use]
    pub fn structured_runtime(
        &self,
        session_id: &str,
    ) -> Option<Arc<Mutex<crate::structured::StructuredRuntime>>> {
        self.resident
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .find_map(|activation| {
                if activation.child_id == session_id
                    && let Resource::Local { structured, .. } = &activation.resource
                {
                    return structured.clone();
                }
                None
            })
    }
    /// Whether one session's loop is currently running (the listing
    /// status projection).
    #[must_use]
    pub fn is_running(&self, session_id: &str) -> bool {
        self.seams.agent_status(session_id).unwrap_or("idle") == "running"
    }
    /// Steers one model-authored message to the sender's direct parent
    /// or direct continuable child (dsh `sendMessage`).
    ///
    /// # Errors
    ///
    /// The adjacency, authorization, or admission refusal.
    ///
    /// # Panics
    ///
    /// Panics when the resident map's lock is poisoned; a prior holder
    /// panicked mid-operation.
    pub fn send_message(
        &self,
        sender: &str,
        target_id: &str,
        content: &[serde_json::Value],
    ) -> Result<String, SubagentError> {
        self.send_message_with_delivery(sender, target_id, content, Delivery::Steer)
    }

    /// Sends one model-authored message with an explicit delivery mode
    /// (`Steer` default, `Queue` for follow-up input).
    ///
    /// # Errors
    ///
    /// The adjacency, authorization, or admission refusal.
    ///
    /// # Panics
    ///
    /// Panics when the resident map's lock is poisoned; a prior holder
    /// panicked mid-operation.
    pub fn send_message_with_delivery(
        &self,
        sender: &str,
        target_id: &str,
        content: &[serde_json::Value],
        delivery: Delivery,
    ) -> Result<String, SubagentError> {
        if !self.seams.agent_live(sender).unwrap_or(false) {
            return Err(SubagentError::unauthorized(
                "message delivery requires the exact live sender agent",
            ));
        }
        let sender_activation = {
            let resident = self
                .resident
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            resident.get(sender).cloned()
        };
        if let Some(activation) = sender_activation
            && activation.parent_id == target_id
        {
            return self.send_to_parent(&activation, sender, content, delivery);
        }
        let parent_of_sender = self
            .parent_of(sender)
            .map_err(|detail| SubagentError::new("PARENT_UNAVAILABLE", detail))?;
        if parent_of_sender.as_deref() == Some(target_id) {
            return Err(SubagentError::unauthorized(format!(
                "agent \"{sender}\" is not a resident continuable child and cannot send to parent \"{target_id}\""
            )));
        }
        self.deliver_to_child(sender, target_id, content, delivery)
    }
    /// The non-blocking tree-work probe (the dsh `waitForTreeWork`
    /// reduced to the wire probe): reports whether the tree rooted at
    /// `session_id` still has work to join. An ordinary member (a
    /// resident child whose ancestry names a root) answers false, as dsh
    /// returns false for non-roots. Work is every resident descendant
    /// whose residency epoch has not settled yet (a running child, an
    /// idle child awaiting its settlement delivery, a failed child whose
    /// error settlement is still pending, or an external run whose result
    /// is unsettled) plus a settlement delivery still in flight for the
    /// root — the closing/failed cleanup wait dsh's `item.result.promise`
    /// covers. Idle settled caller-delivery epochs stay resident but are
    /// not work.
    ///
    /// # Panics
    ///
    /// Panics when the resident map's lock is poisoned; a prior holder
    /// panicked mid-operation.
    #[must_use]
    pub fn descendants_progressing(&self, session_id: &str) -> bool {
        let resident = self
            .resident
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if resident
            .get(session_id)
            .is_some_and(|activation| !activation.ancestry.is_empty())
        {
            return false;
        }
        let resident_progressing = resident.values().any(|activation| {
            activation.child_id != session_id
                && activation.ancestry.iter().any(|id| id == session_id)
                && (!activation.settled
                    || match &activation.resource {
                        Resource::Local { .. } => {
                            self.seams
                                .agent_status(&activation.child_id)
                                .unwrap_or("idle")
                                != "idle"
                        }
                        Resource::External { run, .. } => !is_terminal(run),
                    })
        });
        drop(resident);
        resident_progressing
            || self
                .in_flight_deliveries
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .contains(session_id)
    }
    /// Disposes every descendant of the given roots child-first (the M3
    /// ACP `session/close` drain): local children cancel and dispose their
    /// session scope, external children are stopped.
    ///
    /// # Errors
    ///
    /// Returns the aggregate dispose failure text after every victim was
    /// attempted.
    ///
    /// # Panics
    ///
    /// Panics when the resident map's lock is poisoned; a prior holder
    /// panicked mid-operation.
    pub fn drain_descendants(&self, roots: &[String]) -> Result<(), SubagentError> {
        let victims: Vec<String> = {
            let resident = self
                .resident
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut victims: Vec<(usize, String)> = resident
                .iter()
                .filter(|(_, activation)| {
                    roots
                        .iter()
                        .any(|root| activation.ancestry.iter().any(|id| id == root))
                })
                .map(|(child_id, activation)| (activation.ancestry.len(), child_id.clone()))
                .collect();
            drop(resident);
            victims.sort_by_key(|entry| std::cmp::Reverse(entry.0));
            victims.into_iter().map(|(_, child_id)| child_id).collect()
        };
        let mut failures = Vec::new();
        for child_id in victims {
            let activation = {
                let resident = self
                    .resident
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                resident.get(&child_id).cloned()
            };
            let Some(activation) = activation else {
                continue;
            };
            match &activation.resource {
                Resource::Local { .. } => {
                    let cause = serde_json::json!({ "kind": "parent" });
                    let _ = self.seams.agent_cancel(&child_id, &cause, true);
                    if let Err(error) = self.seams.agent_dispose(&child_id) {
                        failures.push(error);
                    }
                }
                Resource::External { run, .. } => {
                    (run.stop)(&serde_json::json!({ "kind": "parent" }));
                }
            }
            let mut resident = self
                .resident
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            resident.remove(&child_id);
            drop(resident);
            if matches!(
                &activation.resource,
                Resource::Local {
                    structured: Some(_),
                    ..
                }
            ) && let Err(error) = self.seams.unregister_structured_tool(&child_id)
            {
                failures.push(format!(
                    "structured tool unregister for {child_id}: {error}"
                ));
            }
        }
        self.release_unused_root_pools();
        if failures.is_empty() {
            Ok(())
        } else {
            Err(SubagentError::new("DRAIN_FAILED", failures.join("; ")))
        }
    }
    /// Reads the direct-child catalog rows from the parent's durable
    /// log (dsh `listChildren`): the projection fold over the observed
    /// events, excluding fork-inherited facts.
    ///
    /// The fold is cached per session and advanced from the previously
    /// observed tail, so repeated polling reads only newly appended
    /// events. A truncated log (lower total), a changed session header or
    /// stored revision, a changed inherited boundary, or a non-contiguous
    /// tail falls back to a fresh read from zero; cold reads without a
    /// revision token (legacy peers) always refresh from zero.
    ///
    /// # Errors
    ///
    /// The observation refusal or the catalog row shape refusal.
    ///
    /// # Panics
    ///
    /// Panics when the catalog cache lock is poisoned; a prior holder
    /// panicked mid-listing.
    pub fn list_children(
        &self,
        parent_session_id: &str,
    ) -> Result<Vec<crate::catalog::CatalogEntry>, SubagentError> {
        let cached = self
            .catalog_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(parent_session_id)
            .cloned();
        let previous_tail_error = cached
            .as_ref()
            .and_then(|entry| entry.last_tail_error.clone());
        let mut tail_start = cached.as_ref().map_or(0, |entry| entry.total);
        let mut tail_error: Option<String> = None;
        let (observation, state, inherited) = match cached {
            Some(entry) => match self
                .seams
                .observe_catalog_from(parent_session_id, entry.total)
            {
                Ok(observation) => {
                    let appended = u64::try_from(observation.events.len()).unwrap_or(u64::MAX);
                    let source_live =
                        observation.source == "live" || observation.source == "live-filtered";
                    let span_complete = if observation.source.ends_with("-filtered") {
                        observation.total >= entry.total
                    } else {
                        observation.total >= entry.total
                            && observation.total - entry.total == appended
                    };
                    if observation.total >= entry.total
                        && observation.inherited_event_count == entry.inherited_event_count
                        && observation.header == entry.header
                        && observation.revision == entry.revision
                        && (source_live || observation.revision.is_some())
                        && span_complete
                    {
                        let mut state = entry.state;
                        for event in &observation.events {
                            state = crate::catalog::fold(
                                Some(state),
                                event,
                                entry.inherited_event_count,
                            );
                        }
                        (observation, state, entry.inherited_event_count)
                    } else {
                        tail_start = 0;
                        self.catalog_snapshot(parent_session_id)?
                    }
                }
                Err(error) => {
                    tail_error = Some(error.clone());
                    tail_start = 0;
                    self.catalog_snapshot(parent_session_id)
                        .map_err(|snapshot_error| {
                            SubagentError::new(
                                snapshot_error.code,
                                format!(
                                    "{} (tail observation failed: {error})",
                                    snapshot_error.message
                                ),
                            )
                        })?
                }
            },
            None => self.catalog_snapshot(parent_session_id)?,
        };
        let entries = crate::catalog::entries(Some(&state)).map_err(|detail| {
            SubagentError::new("SUBAGENT_CONTROL_PROJECTIONS_UNAVAILABLE", detail)
        })?;
        let total = observation.total;
        if let Some(error) = tail_error.as_deref()
            && previous_tail_error.as_deref() != Some(error)
        {
            eprintln!(
                "fr: subagent: catalog tail observation for \"{parent_session_id}\" failed: {error}; refreshing from zero"
            );
        }
        {
            let mut cache = self
                .catalog_cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let replace = cache
                .get(parent_session_id)
                .is_none_or(|existing| tail_start == 0 || total >= existing.total);
            if replace {
                cache.insert(
                    parent_session_id.to_owned(),
                    CatalogCacheEntry {
                        inherited_event_count: inherited,
                        total,
                        header: observation.header,
                        revision: observation.revision,
                        state,
                        last_tail_error: tail_error,
                    },
                );
            }
        }
        Ok(entries)
    }
    /// Recursively lists reachable catalogs in stable pre-order (dsh
    /// `listDescendants`): external entries are leaves, unknown modes
    /// produce unsupported diagnostics, and unreadable catalogs stop
    /// only their branch.
    ///
    /// # Errors
    ///
    /// The root catalog observation refusal.
    pub fn list_descendants(
        &self,
        root_session_id: &str,
    ) -> Result<Vec<crate::control::Row>, SubagentError> {
        let mut rows = Vec::new();
        let mut visited = std::collections::BTreeSet::new();
        let mut stack: Vec<(crate::catalog::CatalogEntry, String, u64, Option<String>)> = self
            .list_children(root_session_id)?
            .into_iter()
            .rev()
            .map(|entry| (entry, root_session_id.to_owned(), 1, Some(String::new())))
            .collect();
        visited.insert(root_session_id.to_owned());
        while let Some((entry, parent_id, depth, parent_path)) = stack.pop() {
            if visited.contains(&entry.id) {
                continue;
            }
            visited.insert(entry.id.clone());
            let path = parent_path.as_deref().and_then(|parent_path| {
                entry
                    .name
                    .as_deref()
                    .map(|name| crate::names::join_path(parent_path, name))
            });
            let children: Vec<crate::catalog::CatalogEntry> = if entry.mode == "external" {
                Vec::new()
            } else {
                match self.list_children(&entry.id) {
                    Ok(children) => children,
                    Err(error) => {
                        let reason: &'static str =
                            if error.code == "SUBAGENT_CONTROL_QUERY_UNAVAILABLE" {
                                "unavailable"
                            } else {
                                "corrupt"
                            };
                        rows.push(crate::control::Row::Diagnostic(
                            crate::control::DiagnosticRow {
                                id: entry.id.clone(),
                                path,
                                reason,
                                parent: Some(parent_id),
                                depth: Some(depth),
                            },
                        ));
                        continue;
                    }
                }
            };
            if entry.mode == "unknown" {
                rows.push(crate::control::Row::Diagnostic(
                    crate::control::DiagnosticRow {
                        id: entry.id.clone(),
                        path: path.clone(),
                        reason: "unsupported",
                        parent: Some(parent_id),
                        depth: Some(depth),
                    },
                ));
            } else {
                let status = if self.seams.agent_live(&entry.id).unwrap_or(false)
                    && self.seams.agent_status(&entry.id).unwrap_or("idle") == "running"
                {
                    "running"
                } else {
                    "inactive"
                };
                rows.extend(crate::control::project_child(
                    &entry,
                    status,
                    Some((&parent_id, depth, parent_path.as_deref())),
                ));
            }
            for child in children.into_iter().rev() {
                stack.push((child, entry.id.clone(), depth + 1, path.clone()));
            }
        }
        Ok(rows)
    }
    /// Delivers one message to a resident child or cold-resumes the
    /// persisted direct child (dsh `deliverFollowup` + `coldResume`).
    pub(super) fn deliver_to_child(
        &self,
        parent_id: &str,
        child_id: &str,
        content: &[serde_json::Value],
        delivery: Delivery,
    ) -> Result<String, SubagentError> {
        let activation = {
            let resident = self
                .resident
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            resident.get(child_id).cloned()
        };
        match activation {
            Some(activation) => {
                if activation.parent_id != parent_id {
                    return Err(SubagentError::unauthorized(format!(
                        "subagent \"{child_id}\" belongs to another parent session"
                    )));
                }
                self.admit(&activation, parent_id, child_id, content, delivery, None)
            }
            None => self.cold_resume(parent_id, child_id, content, delivery),
        }
    }
    /// Delivers one resident continuable child's message to its live
    /// direct parent (dsh `sendToParent`).
    pub(super) fn send_to_parent(
        &self,
        activation: &Activation,
        sender: &str,
        content: &[serde_json::Value],
        delivery: Delivery,
    ) -> Result<String, SubagentError> {
        if !self
            .seams
            .agent_live(&activation.parent_id)
            .unwrap_or(false)
        {
            return Err(SubagentError::new(
                "PARENT_UNAVAILABLE",
                "direct parent is not live; the message was not delivered",
            ));
        }
        let sender_name = address(activation.path.as_deref(), sender);
        let (blocks, source) = crate::domain::agent_message_blocks(sender, &sender_name, content);
        let message = serde_json::json!({
            "role": "user",
            "id": uuid::Uuid::new_v4().to_string(),
            "content": blocks,
            "source": source,
        });
        let delivered = match delivery {
            Delivery::Steer => self.seams.agent_steer(&activation.parent_id, &message),
            Delivery::Queue => self.seams.agent_followup(&activation.parent_id, &message),
        };
        delivered.map_err(|detail| {
            SubagentError::new(
                "PARENT_UNAVAILABLE",
                format!("direct parent is not live or refused the message: {detail}"),
            )
        })?;
        Ok(message
            .get("id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned())
    }
    /// Applies the cancel signal (dsh `interrupt`'s tail: local children
    /// keep their inbox; external executions stop permanently).
    pub(super) fn interrupt_activation(&self, activation: &Activation, kind: &serde_json::Value) {
        match &activation.resource {
            Resource::Local { .. } => {
                let _ = self.seams.agent_cancel(&activation.child_id, kind, true);
            }
            Resource::External { run, stopped } => {
                (run.stop)(kind);
                let _ = stopped;
            }
        }
    }
    /// The initial prompt delivery (dsh `submitMaterialized`): the task
    /// is recorded as an `agent-message` from the parent; a
    /// parent-delivered child receives the automatic result-delivery
    /// guidance appended.
    pub(super) fn submit_initial(
        &self,
        child_id: &str,
        parent_id: &str,
        prompt: &[serde_json::Value],
        caller_delivery: bool,
    ) -> Result<String, SubagentError> {
        let parent_name = self.agent_name(parent_id);
        let (blocks, source) = crate::domain::agent_message_blocks(parent_id, &parent_name, prompt);
        let content = if caller_delivery {
            blocks
        } else {
            crate::domain::with_result_delivery_guidance(&blocks)
        };
        let message = serde_json::json!({
            "role": "user",
            "id": uuid::Uuid::new_v4().to_string(),
            "content": content,
            "source": source,
        });
        // The creation edge precedes the initial input enqueue (the dsh
        // announce-then-submit order): the SDK entry derives
        // `subagent.started` from this edge, so a child's first session
        // event must never outrun it. A failed followup leaves the edge
        // emitted (the dsh created-then-failed-activation shape).
        self.seams.emit_lifecycle(
            crate::wire::EVENT_START,
            &serde_json::json!({
                "runId": uuid::Uuid::new_v4().to_string(),
                "provider": current_provider(self, child_id),
                "id": child_id,
                "local": true,
                "parent": parent_id,
            }),
        );
        self.seams
            .agent_followup(child_id, &message)
            .map_err(|detail| SubagentError::new("PARENT_UNAVAILABLE", detail))?;
        if let Some(current) = self
            .resident
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_mut(child_id)
        {
            current.announced = true;
        }
        Ok(message
            .get("id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned())
    }
    /// Rejects one child identity already owned by a live activation,
    /// agent, or session (dsh `assertChildIdAvailable`).
    ///
    /// # Panics
    ///
    /// Panics when the resident map's lock is poisoned; a prior holder
    /// panicked mid-operation.
    pub(super) fn assert_child_id_available(&self, child_id: &str) -> Result<(), SubagentError> {
        let resident_duplicate = self
            .resident
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(child_id);
        if resident_duplicate
            || self.seams.agent_live(child_id).unwrap_or(false)
            || self.seams.observe(child_id).is_ok()
        {
            return Err(SubagentError::duplicate_child(child_id));
        }
        Ok(())
    }
    /// Resolves the explicit or inherited directory (dsh
    /// `resolveDirectory`).
    pub(super) fn resolve_directory(
        &self,
        parent_id: &str,
        requested: Option<&str>,
    ) -> Result<String, SubagentError> {
        match requested {
            Some(path) if std::path::Path::new(path).is_absolute() => Ok(path.to_owned()),
            Some(path) => {
                let base = self
                    .seams
                    .working_directory_ensure(parent_id)
                    .map_err(|detail| {
                        SubagentError::new("WORKING_DIRECTORY_UNAVAILABLE", detail)
                    })?;
                Ok(std::path::Path::new(&base)
                    .join(path)
                    .to_string_lossy()
                    .into_owned())
            }
            None => self
                .seams
                .working_directory_ensure(parent_id)
                .map_err(|detail| SubagentError::new("WORKING_DIRECTORY_UNAVAILABLE", detail)),
        }
    }
    /// Captures the delegation policy synchronously before the first
    /// await (dsh `captureDelegatedPolicyOverrides`).
    pub(super) fn capture_delegated_policies(
        &self,
        parent_id: &str,
    ) -> crate::domain::DelegatedPolicyOverrides {
        // The dsh capture reads the parent's CURRENT preset identity and
        // its EXPLICIT sandbox override — never deployment defaults. The
        // parent's own log folds both exactly (the permission/preset and
        // sandbox/mode vocabulary the owners declare), so the capture
        // observes the durable facts without a projection-state coupling.
        let mut preset: Option<String> = None;
        let mut sandbox_mode: Option<String> = None;
        if let Ok(observation) = self.seams.observe(parent_id) {
            for event in &observation.events {
                let event_type = event.get("type").and_then(serde_json::Value::as_str);
                let data = event
                    .get("data")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                if event_type == Some("permission/preset") {
                    preset = data
                        .get("preset")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned);
                } else if event_type == Some("sandbox/mode") {
                    sandbox_mode = data
                        .get("mode")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned);
                }
            }
        }
        crate::domain::DelegatedPolicyOverrides {
            permission_preset: preset.filter(|name| name == "auto" || name == "danger-full-access"),
            sandbox_mode,
            approval_policy: self
                .seams
                .approval_available()
                .unwrap_or(false)
                .then_some("never"),
        }
    }
    /// The exact ancestry from one agent upward (dsh `liveLineage`):
    /// the durable parent chain, nearest first, each link live.
    pub(super) fn lineage_of(&self, session_id: &str) -> Vec<String> {
        let mut lineage = vec![session_id.to_owned()];
        let mut current = session_id.to_owned();
        for _ in 0..64 {
            let Some(parent) = self.parent_of(&current).ok().flatten() else {
                break;
            };
            if lineage.contains(&parent) {
                break;
            }
            lineage.push(parent.clone());
            current = parent;
        }
        lineage
    }
    /// The live subagent tree root of one caller (dsh `rootOf`): a resident
    /// child resolves to its activation's root, a delegated session without
    /// an active runtime owner refuses `UNAUTHORIZED`, and a top-level
    /// caller is its own root.
    ///
    /// # Errors
    ///
    /// The dsh `UNAUTHORIZED` refusals verbatim.
    pub fn root_of(&self, caller: &str) -> Result<String, SubagentError> {
        let live = self
            .seams
            .agent_live(caller)
            .map_err(|detail| SubagentError::new("UNAUTHORIZED", detail))?;
        if !live {
            return Err(SubagentError::new(
                "UNAUTHORIZED",
                "subagent tree access requires the exact live caller",
            ));
        }
        let resident_root = self
            .resident
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(caller)
            .map(|activation| {
                activation
                    .ancestry
                    .last()
                    .cloned()
                    .unwrap_or_else(|| activation.parent_id.clone())
            });
        if let Some(root) = resident_root {
            // The root must still be live (dsh `ctx.agents.get(root.id) ===
            // root`); a resident child whose root vanished has no active
            // runtime owner.
            if self.seams.agent_live(&root).unwrap_or(false) {
                return Ok(root);
            }
            return Err(SubagentError::new(
                "UNAUTHORIZED",
                "agent has no active runtime owner",
            ));
        }
        let observation = self
            .seams
            .observe(caller)
            .map_err(|detail| SubagentError::new("UNAUTHORIZED", detail))?;
        let delegated = observation
            .header
            .get("origin")
            .and_then(serde_json::Value::as_str)
            == Some("subagent")
            || observation.header.get("parentSession").is_some();
        if delegated {
            return Err(SubagentError::new(
                "UNAUTHORIZED",
                "agent has no active runtime owner",
            ));
        }
        Ok(caller.to_owned())
    }
    /// The durable direct parent of one live or stored session.
    pub(super) fn parent_of(&self, session_id: &str) -> Result<Option<String>, String> {
        let observation = self.seams.observe(session_id)?;
        Ok(observation
            .header
            .get("parentSession")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned))
    }
    /// The slash-separated name path of one live tree member (dsh
    /// `pathOf`): `Some("")` for the root, the activation's stored path
    /// for a resident descendant, `None` when unnamed or not resident.
    #[must_use]
    pub(super) fn path_of(&self, member: &str, root: &str) -> Option<String> {
        if member == root {
            return Some(String::new());
        }
        self.resident
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(member)
            .and_then(|activation| activation.path.clone())
    }
    /// The slash-separated path of one session's direct child from the
    /// tree root, read from the creator's catalog (dsh `resolveCreationAncestry`
    /// path assembly).
    pub(super) fn child_path_for(&self, parent_id: &str, child_id: &str) -> Option<String> {
        let root = self
            .lineage_of(parent_id)
            .last()
            .cloned()
            .unwrap_or_else(|| parent_id.to_owned());
        let parent_path = self.path_of(parent_id, &root)?;
        let name = self
            .list_children(parent_id)
            .ok()?
            .into_iter()
            .find(|entry| entry.id == child_id)?
            .name?;
        Some(join_path(&parent_path, &name))
    }
    /// The full path a new child of `parent_id` with sibling `name` gets
    /// (dsh `joinAgentPath(this.pathOf(parent, root), reservation.name)`).
    #[must_use]
    pub(super) fn path_for_new_child(&self, parent_id: &str, name: &str) -> Option<String> {
        let root = self
            .lineage_of(parent_id)
            .last()
            .cloned()
            .unwrap_or_else(|| parent_id.to_owned());
        let parent_path = self.path_of(parent_id, &root)?;
        Some(join_path(&parent_path, name))
    }
    /// The model-facing names of one live tree member and its direct
    /// creator (dsh `namesOf`).
    ///
    /// # Errors
    ///
    /// `UNAUTHORIZED` when the caller or its runtime owner is unavailable.
    pub fn names_of(&self, agent: &str) -> Result<crate::manager::MemberNames, SubagentError> {
        let root = self.root_of(agent)?;
        if root == agent {
            return Ok(crate::manager::MemberNames {
                self_name: crate::tool_texts_v4::ROOT_AGENT_NAME.to_owned(),
                parent: None,
            });
        }
        let activation = {
            let resident = self
                .resident
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            resident.get(agent).cloned()
        };
        let Some(activation) = activation else {
            return Err(SubagentError::new(
                "UNAUTHORIZED",
                "agent has no active runtime owner",
            ));
        };
        let self_name = address(activation.path.as_deref(), agent);
        let parent_id = activation.parent_id.clone();
        let parent_path = activation
            .path
            .as_deref()
            .and_then(parent_agent_path)
            .map(str::to_owned)
            .or_else(|| self.path_of(&parent_id, &root));
        let parent = address(parent_path.as_deref(), &parent_id);
        Ok(crate::manager::MemberNames {
            self_name,
            parent: Some(parent),
        })
    }
    /// The model-facing name of one agent in its tree (dsh
    /// `agentAddress(pathOf(agent), agent.id)`): `lead` for the root,
    /// the slash path for a named resident descendant, else the Session id.
    #[must_use]
    pub(super) fn agent_name(&self, agent: &str) -> String {
        let root = self
            .lineage_of(agent)
            .last()
            .cloned()
            .unwrap_or_else(|| agent.to_owned());
        let path = self.path_of(agent, &root);
        address(path.as_deref(), agent)
    }
    /// The shared concurrency capacity of the caller's subagent tree
    /// (dsh `capacityOf`).
    ///
    /// # Errors
    ///
    /// `UNAUTHORIZED` when the caller has no active runtime owner.
    pub fn capacity_of(&self, caller: &str) -> Result<crate::manager::Capacity, SubagentError> {
        let root = self.root_of(caller)?;
        let resident_pool = {
            let resident = self
                .resident
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            resident
                .get(caller)
                .map(|activation| Arc::clone(&activation.pool))
        };
        let running = resident_pool.map_or_else(
            || {
                self.roots
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .get(&root)
                    .map_or(0, |pool| pool.live_slots())
            },
            |pool| pool.live_slots(),
        );
        Ok(crate::manager::Capacity {
            running,
            limit: self.config.max_active,
        })
    }
    /// Resolve a model-supplied agent reference within the caller's tree
    /// (dsh `resolveName`): `lead`, a slash-separated name path from the
    /// root, or a Session id.
    ///
    /// # Errors
    ///
    /// `AGENT_NAME_NOT_FOUND` when a slash-separated address names no
    /// member; the caller's root or a catalog read refusal.
    pub fn resolve_name(&self, caller: &str, name: &str) -> Result<String, SubagentError> {
        let root = self.root_of(caller)?;
        if name == crate::tool_texts_v4::ROOT_AGENT_NAME {
            return Ok(root);
        }
        if let Some(found) = self.resolve_agent_path(&root, name)? {
            return Ok(found);
        }
        if name.contains('/') {
            return Err(SubagentError::new(
                "AGENT_NAME_NOT_FOUND",
                format!(
                    "agent name {} was not found in this subagent tree; use list_agents to see the names",
                    serde_json::to_string(name).unwrap_or_default()
                ),
            ));
        }
        Ok(name.to_owned())
    }
    /// Walk the catalog chain along one name path (dsh
    /// `resolveAgentPath`).
    fn resolve_agent_path(&self, root: &str, name: &str) -> Result<Option<String>, SubagentError> {
        let segments: Vec<&str> = name.split('/').collect();
        if segments.is_empty()
            || !segments
                .iter()
                .all(|segment| crate::catalog::is_agent_name(segment))
        {
            return Ok(None);
        }
        let mut current = root.to_owned();
        for (index, segment) in segments.iter().enumerate() {
            let children = self.list_children(&current)?;
            let Some(child) = children
                .into_iter()
                .find(|entry| entry.name.as_deref() == Some(*segment))
            else {
                return Ok(None);
            };
            if index + 1 < segments.len() && child.mode != "continuable" && child.mode != "one-shot"
            {
                return Ok(None);
            }
            current = child.id;
        }
        Ok(Some(current))
    }
    /// The parent's persisted delegation depth (dsh
    /// `delegationDepthOf` over the live header).
    pub(super) fn parent_depth(&self, parent_id: &str) -> Result<u64, SubagentError> {
        let observation = self
            .seams
            .observe(parent_id)
            .map_err(|detail| SubagentError::new("PARENT_UNAVAILABLE", detail))?;
        crate::depth::delegation_depth_of(
            observation
                .header
                .get("delegationDepth")
                .and_then(serde_json::Value::as_u64),
            None,
        )
        .map_err(|detail| SubagentError::new("PARENT_UNAVAILABLE", detail))
    }
    /// The parent's current route and output limit (dsh
    /// `resolveChildAgentOptions`: `parent.model.current()` — the pending
    /// pick else the last logged route — plus `parent.options.maxTokens`).
    pub(super) fn parent_route(&self, parent_id: &str) -> Result<ChildRoute, SubagentError> {
        let max_tokens = self
            .seams
            .agent_max_tokens(parent_id)
            .map_err(|detail| SubagentError::new("PARENT_UNAVAILABLE", detail))?;
        let selection = self
            .seams
            .model_selection(parent_id)
            .map_err(|detail| SubagentError::new("PARENT_UNAVAILABLE", detail))?;
        let current = selection.as_ref().and_then(|state| {
            state
                .get("pending")
                .filter(|value| !value.is_null())
                .or_else(|| state.get("lastUsed").filter(|value| !value.is_null()))
        });
        if let Some(current) = current {
            return Ok(ChildRoute {
                provider: current
                    .get("provider")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned),
                model: current
                    .get("model")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned),
                reasoning_effort: current
                    .get("reasoningEffort")
                    .filter(|value| !value.is_null())
                    .cloned(),
                max_tokens,
            });
        }
        let header = self
            .seams
            .request_header(parent_id)
            .map_err(|detail| SubagentError::new("PARENT_UNAVAILABLE", detail))?;
        let Some(header) = header else {
            return Ok(ChildRoute {
                max_tokens,
                ..ChildRoute::default()
            });
        };
        let config = header
            .get("config")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        Ok(ChildRoute {
            provider: config
                .get("provider")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            model: config
                .get("model")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            reasoning_effort: config.get("reasoningEffort").cloned(),
            max_tokens,
        })
    }
    /// The capacity pool one child shares, with one slot reserved (dsh
    /// `rootPool` + `reserve`).
    ///
    /// The lookup and the reservation are one critical section: a root
    /// entry is reclaimed once its reservations drop to zero, so a slot
    /// reserved outside the map's lock could be swept between the lookup
    /// and the reservation.
    ///
    /// # Errors
    ///
    /// The verbatim activation-limit refusal at capacity.
    pub(super) fn reserve_slot(
        &self,
        parent_id: &str,
    ) -> Result<Arc<ActivationPool>, SubagentError> {
        let resident_pool = {
            let resident = self
                .resident
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            resident
                .values()
                .find(|activation| activation.child_id == parent_id)
                .map(|activation| Arc::clone(&activation.pool))
        };
        if let Some(pool) = resident_pool {
            pool.reserve(self.config.max_active)?;
            return Ok(pool);
        }
        // Children of a non-resident root share the root's pool while any
        // of them holds a reservation; the last settlement releases the
        // entry (the dsh `WeakMap` — a dead root retains nothing).
        let (pool, refusal) = {
            let mut roots = self
                .roots
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let pool = Arc::clone(roots.entry(parent_id.to_owned()).or_default());
            let refusal = pool.reserve(self.config.max_active);
            drop(roots);
            (pool, refusal)
        };
        refusal?;
        Ok(pool)
    }
    /// The number of retained root pools (the reclamation probe).
    ///
    /// # Panics
    ///
    /// Panics when the roots lock is poisoned (a prior holder panicked).
    #[must_use]
    pub fn retained_root_count(&self) -> usize {
        self.roots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }
    /// Drops every retained root pool that no live activation shares.
    ///
    /// A pool is retained exactly while it carries reservations or a
    /// resident child points at it, which is the fr carrier for the dsh
    /// `rootPools` `WeakMap`: the entry dies with the last root child
    /// instead of accumulating one pool per top-level session id.
    pub(super) fn release_unused_root_pools(&self) {
        let shared: Vec<Arc<ActivationPool>> = {
            let resident = self
                .resident
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            resident
                .values()
                .map(|activation| Arc::clone(&activation.pool))
                .collect()
        };
        let mut roots = self
            .roots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        roots.retain(|_, pool| {
            pool.live_slots() > 0 || shared.iter().any(|candidate| Arc::ptr_eq(candidate, pool))
        });
    }
}

/// The parent-owned catalog writers (dsh `establishCatalogChild` and the
/// `SiblingNameReservations` default-name registry).
impl Manager {
    /// Reserves a sibling-unique child name for `parent_id` (dsh
    /// `SiblingNameReservations.reserve`): the parent's committed catalog
    /// names merged with this manager's in-flight reservations pick the
    /// requested name or the first free default `agent-N`.
    ///
    /// # Errors
    ///
    /// `CATALOG_UNAVAILABLE` when the parent's committed catalog cannot be
    /// read (a blind reservation could duplicate a committed name);
    /// `INVALID_AGENT_NAME` / `DUPLICATE_AGENT_NAME` for a requested name.
    /// Crate visible so the restart arm (an empty in-flight registry seeding
    /// from the committed catalog) is testable without a provider registry.
    #[expect(
        clippy::significant_drop_tightening,
        reason = "the committed catalog names merge under the registry lock so a concurrent creation cannot reserve the same default name between the read and the pick"
    )]
    pub(crate) fn reserve_child_name(
        &self,
        parent_id: &str,
        requested: Option<&str>,
    ) -> Result<String, SubagentError> {
        // Read the committed catalog before taking the registry lock: the
        // two locks never nest.
        let committed = self
            .list_children(parent_id)
            .map_err(|error| SubagentError::new("CATALOG_UNAVAILABLE", error.to_string()))?;
        let name = {
            let mut names = self
                .catalog_names
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let used = names.entry(parent_id.to_owned()).or_default();
            for entry in &committed {
                if let Some(name) = &entry.name {
                    used.insert(name.clone());
                }
            }
            let name = match requested {
                Some(requested) => {
                    if !crate::catalog::is_agent_name(requested) {
                        return Err(SubagentError::new(
                            "INVALID_AGENT_NAME",
                            format!(
                                "agent name {} is invalid; use 1-32 lower-case letters, digits, or hyphens starting with a letter, other than \"lead\"",
                                serde_json::to_string(requested).unwrap_or_default()
                            ),
                        ));
                    }
                    if used.contains(requested) {
                        return Err(SubagentError::new(
                            "DUPLICATE_AGENT_NAME",
                            format!(
                                "agent name {} is already used by another subagent you created; choose another name",
                                serde_json::to_string(requested).unwrap_or_default()
                            ),
                        ));
                    }
                    requested.to_owned()
                }
                None => crate::catalog::next_default_name(used.iter().map(String::as_str)),
            };
            used.insert(name.clone());
            name
        };
        Ok(name)
    }
    /// Returns a reserved name to the pool after a failed start (dsh
    /// `SiblingNameReservation.release`).
    pub(crate) fn release_child_name(&self, parent_id: &str, name: &str) {
        let mut names = self
            .catalog_names
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(used) = names.get_mut(parent_id) {
            used.remove(name);
        }
    }
    /// Appends the durable direct-child fact to the parent log (dsh
    /// `establishCatalogChild`): a version-3 row carrying the reserved name.
    pub(super) fn establish_catalog(
        &self,
        parent_id: &str,
        child_id: &str,
        label: &str,
        name: &str,
    ) -> Result<(), SubagentError> {
        let created_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_millis());
        let row = crate::catalog::local_row(
            child_id,
            u64::try_from(created_at).unwrap_or(0),
            label,
            name,
        );
        self.seams
            .session_append(parent_id, crate::wire::CATALOG_EVENT, &row)
            .map_err(|detail| SubagentError::new("CATALOG_UNAVAILABLE", detail))
    }
}
