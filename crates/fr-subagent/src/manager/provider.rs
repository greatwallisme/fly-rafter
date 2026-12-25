use super::{
    Activation, Capabilities, ChildCreate, ChildRoute, Delivery, DeliveryInFlight, DeliveryMode,
    ExternalRun, InterruptAuthority, Manager, Observation, PENDING_SETTLEMENTS_CAP, Provider,
    ProviderKind, Resource, StartFn, StartReceipt, StartRequest, child_meta, epoch_stop_reason,
    resolve_child_route,
};
use crate::domain::SubagentError;
use serde_json::Value;
use std::sync::Arc;
use std::sync::Mutex;

impl Provider {
    /// One external provider registration (dsh `SubagentProvider` with
    /// `start` only; the M3 ACP bridge registers through this face).
    #[must_use]
    pub fn external(
        name: impl Into<String>,
        capabilities: Capabilities,
        inherits_parent_context: bool,
        start: StartFn,
    ) -> Self {
        Self {
            name: name.into(),
            capabilities,
            inherits_parent_context,
            kind: ProviderKind::External { start },
        }
    }

    /// External providers may advertise a static route default (dsh
    /// `agentRouteDefaults`); the in-process providers omit it.
    #[must_use]
    pub const fn agent_route_defaults(&self) -> Option<()> {
        None
    }
}

/// Whether an external run result is already terminal (the join probe's
/// external arm).
pub(super) fn is_terminal(run: &ExternalRun) -> bool {
    run.result
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .is_some()
}

/// The resident provider name for the lifecycle edge.
pub(super) fn current_provider(manager: &Manager, child_id: &str) -> String {
    manager
        .resident
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(child_id)
        .map_or_else(
            || "spawn".to_owned(),
            |activation| activation.provider.clone(),
        )
}

impl Manager {
    /// Registers one provider (dsh `registerProvider`): the name is
    /// unique, and a provider without either execution method refuses
    /// before registration.
    ///
    /// # Errors
    ///
    /// The duplicate-name or missing-method refusal.
    ///
    /// # Panics
    ///
    /// Panics when the provider registry's lock is poisoned; a prior
    /// holder panicked mid-registration.
    pub fn register_provider(&self, provider: Provider) -> Result<(), SubagentError> {
        {
            let mut providers = self
                .providers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if providers
                .iter()
                .any(|existing| existing.name == provider.name)
            {
                return Err(SubagentError::new(
                    "DUPLICATE_PROVIDER",
                    format!(
                        "a subagent provider named \"{}\" is already registered",
                        provider.name
                    ),
                ));
            }
            providers.push(provider);
        }
        Ok(())
    }
    /// Lists the registered provider names in insertion order (dsh
    /// `list`).
    ///
    /// # Panics
    ///
    /// Panics when the provider registry's lock is poisoned; a prior
    /// holder panicked mid-registration.
    #[must_use]
    pub fn provider_names(&self) -> Vec<String> {
        self.providers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|provider| provider.name.clone())
            .collect()
    }
    /// Whether one registered provider executes out of process (dsh
    /// `startActivation`'s `provider.prepareContinuable === undefined`
    /// dispatch).
    ///
    /// # Errors
    ///
    /// The verbatim no-provider refusal.
    ///
    /// # Panics
    ///
    /// Panics when the provider registry's lock is poisoned; a prior
    /// holder panicked mid-registration.
    pub fn provider_is_external(&self, name: &str) -> Result<bool, SubagentError> {
        Ok(matches!(
            self.provider(name)?.kind,
            ProviderKind::External { .. }
        ))
    }
    /// Resolves one provider by name (dsh `expectProvider`).
    ///
    /// # Errors
    ///
    /// The verbatim no-provider refusal.
    ///
    /// # Panics
    ///
    /// Panics when the provider registry's lock is poisoned; a prior
    /// holder panicked mid-registration.
    pub(super) fn provider(&self, name: &str) -> Result<Provider, SubagentError> {
        self.providers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .find(|provider| provider.name == name)
            .cloned()
            .ok_or_else(|| {
                SubagentError::new(
                    "NO_PROVIDER",
                    format!("no subagent provider registered for \"{name}\""),
                )
            })
    }
    /// Starts one continuable local child and resolves at initial inbox
    /// acceptance (dsh `startLocal`): every earlier failure leaves no
    /// activation, no catalog row, and no owned id.
    ///
    /// # Errors
    ///
    /// The coded refusal (duplicate, capacity, depth, capability,
    /// persistence, or transport).
    ///
    /// # Panics
    ///
    /// Panics when the per-child operation lock or the resident map's
    /// lock is poisoned; a prior holder panicked mid-operation.
    #[expect(
        clippy::too_many_lines,
        reason = "the dsh startLocal admission/acceptance/rollback sequence reads as one flow"
    )]
    pub fn start_local(&self, request: &StartRequest) -> Result<StartReceipt, SubagentError> {
        let provider = self.provider(&request.provider)?;
        let ProviderKind::Local { seed } = &provider.kind else {
            return Err(SubagentError::new(
                "UNSUPPORTED_CAPABILITY",
                "reserved child ids require a local backend".to_owned(),
            ));
        };
        let (child_id, child_depth, route) = self.resolve_start_admission(&provider, request)?;
        let descriptor = crate::descriptor::snapshot(&crate::descriptor::ContinuableDescriptor {
            provider: provider.name.clone(),
            label: request.label.clone(),
            agent_provider: route.provider.clone(),
            agent_model: route.model.clone(),
            agent_reasoning_effort: route
                .reasoning_effort
                .as_ref()
                .and_then(|effort| effort.as_str())
                .map(str::to_owned),
            persona: None,
            tool_filter: None,
        });
        let delegated = self.capture_delegated_policies(&request.parent_id);
        let cwd = self.resolve_directory(&request.parent_id, request.cwd.as_deref())?;
        let seeded = seed(self.seams.as_ref(), &request.parent_id, &cwd)?;
        let inherited_event_count = seeded.as_ref().map_or(0, Vec::len);
        let structured = request.output_schema.as_ref().map(|schema| {
            Arc::new(Mutex::new(crate::structured::StructuredRuntime::new(
                schema.clone(),
            )))
        });

        let child_mutex = self.child_lock(&child_id);
        let _guard = child_mutex
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Re-check under the per-child serialization (dsh re-checks
        // admission and availability inside `locks.run`).
        self.assert_child_id_available(&child_id)?;
        if request.child_id.is_some() && self.seams.persisted_exists(&child_id).unwrap_or(false) {
            return Err(SubagentError::duplicate_child(&child_id));
        }
        let pool = self.reserve_slot(&request.parent_id)?;
        let activation = Activation {
            child_id: child_id.clone(),
            provider: provider.name.clone(),
            parent_id: request.parent_id.clone(),
            ancestry: self.lineage_of(&request.parent_id),
            pool,
            resource: Resource::Local {
                output_start: inherited_event_count as u64,
                structured,
                failed: false,
            },
            announced: false,
            settled: false,
            owned_children: std::collections::BTreeSet::new(),
            delivery: request.delivery,
        };
        self.materialize_local(
            &activation,
            &ChildCreate {
                session_id: child_id.clone(),
                cwd,
                seed: seeded,
                inherited_event_count: u64::try_from(inherited_event_count).unwrap_or(u64::MAX),
                meta: child_meta(
                    &request.parent_id,
                    child_depth,
                    inherited_event_count > 0,
                    request.agent_preset.as_deref(),
                ),
                route,
            },
            &descriptor,
            &delegated,
            request.agent_preset.as_deref(),
        )?;
        self.resident
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(child_id.clone(), activation.clone());
        if request.delivery == DeliveryMode::Caller {
            self.caller_results
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(child_id.clone(), Arc::new(Mutex::new(None)));
        }
        if let Some(schema) = &request.output_schema
            && let Err(detail) = self.seams.register_structured_tool(&child_id, schema)
        {
            self.rollback_unpublished(&activation);
            return Err(SubagentError::new(
                "TOOLS_UNAVAILABLE",
                format!("structured output tool registration failed: {detail}"),
            ));
        }
        let message_id = match self.submit_initial(
            &child_id,
            &request.parent_id,
            &request.prompt,
            provider.inherits_parent_context,
            request.delivery == DeliveryMode::Caller,
        ) {
            Ok(message_id) => message_id,
            Err(error) => {
                self.rollback_unpublished(&activation);
                return Err(error);
            }
        };
        // The catalog row commits after the initial acceptance (dsh
        // `establishCatalogChild` inside the materialized commit).
        if let Err(error) = self.establish_catalog(&request.parent_id, &child_id, &request.label) {
            self.rollback_unpublished(&activation);
            return Err(error);
        }
        Ok(StartReceipt {
            child_id,
            message_id: Some(message_id),
        })
    }
    /// The pre-serialization admission checks (dsh `startLocal`'s
    /// head): capabilities, parent liveness, the output schema, the
    /// child id reservation, and the depth/route resolution.
    ///
    /// # Errors
    ///
    /// The coded capability, unauthorized, schema, duplicate, or depth
    /// refusal.
    pub(super) fn resolve_start_admission(
        &self,
        provider: &Provider,
        request: &StartRequest,
    ) -> Result<(String, u64, ChildRoute), SubagentError> {
        Self::assert_capabilities(provider, request)?;
        if !self.seams.agent_live(&request.parent_id).unwrap_or(false) {
            return Err(SubagentError::unauthorized(
                "subagent creation requires the exact live parent agent",
            ));
        }
        if let Some(schema) = &request.output_schema {
            crate::schema::assert_object_schema(schema).map_err(|detail| {
                SubagentError::new(
                    "UNSUPPORTED_CAPABILITY",
                    format!("invalid output schema: {detail}"),
                )
            })?;
        }
        let child_id = request
            .child_id
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        self.assert_child_id_available(&child_id)?;
        let parent_depth = self.parent_depth(&request.parent_id)?;
        let child_depth = crate::depth::resolve_child_depth(parent_depth, request.max_depth)
            .map_err(|error| SubagentError::new(error.code, error.message))?;
        let route = resolve_child_route(
            &self.parent_route(&request.parent_id)?,
            &request.route,
            provider.agent_route_defaults().is_none(),
        );
        Ok((child_id, child_depth, route))
    }
    /// Starts one external backend execution under activation ownership
    /// (dsh `SubagentManager.startExternal`): the provider's run handle
    /// transfers to the activation; every earlier failure disposes the
    /// partial execution and rolls back.
    ///
    /// # Errors
    ///
    /// The provider, capacity, or parent-liveness refusal.
    ///
    /// # Panics
    ///
    /// Panics when the resident map's lock is poisoned; a prior holder
    /// panicked mid-operation.
    #[expect(
        clippy::too_many_lines,
        reason = "the dsh startExternal admission order reads as one flow"
    )]
    pub fn start_external(&self, request: &StartRequest) -> Result<StartReceipt, SubagentError> {
        let provider = self.provider(&request.provider)?;
        let ProviderKind::External { start } = &provider.kind else {
            return Err(SubagentError::new(
                "UNSUPPORTED_CAPABILITY",
                "external start requires an external backend".to_owned(),
            ));
        };
        Self::assert_capabilities(&provider, request)?;
        if !self.seams.agent_live(&request.parent_id).unwrap_or(false) {
            return Err(SubagentError::unauthorized(
                "subagent creation requires the exact live parent agent",
            ));
        }
        let cwd = self.resolve_directory(&request.parent_id, request.cwd.as_deref())?;
        let run = start(serde_json::json!({
            "parent": request.parent_id,
            "prompt": request.prompt,
            "cwd": cwd,
            "label": request.label,
        }))?;
        let run_id = run.run_id.clone();
        let result_cell = Arc::clone(&run.result);
        let child_id = uuid::Uuid::new_v4().to_string();
        let pool = self.reserve_slot(&request.parent_id)?;
        let activation = Activation {
            child_id: child_id.clone(),
            provider: provider.name.clone(),
            parent_id: request.parent_id.clone(),
            ancestry: self.lineage_of(&request.parent_id),
            pool,
            resource: Resource::External {
                run,
                stopped: false,
            },
            announced: false,
            settled: false,
            owned_children: std::collections::BTreeSet::new(),
            delivery: request.delivery,
        };
        let parent_live = self.seams.agent_live(&request.parent_id).unwrap_or(false);
        if !parent_live {
            return Err(SubagentError::unauthorized(
                "subagent parent is no longer live",
            ));
        }
        self.resident
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(child_id.clone(), activation);
        if request.delivery == DeliveryMode::Caller {
            self.caller_results
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(child_id.clone(), Arc::new(Mutex::new(None)));
        }
        // The external catalog row (dsh `establishExternalCatalogChild`).
        // A caller-delivery run stays out of the parent's durable catalog
        // (dsh `if (spec.delivery === 'parent')`).
        if request.delivery == DeliveryMode::Parent {
            let created_at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_millis());
            let row = serde_json::json!({
                "version": crate::catalog::EXTERNAL_CATALOG_VERSION,
                "childId": child_id,
                "childCreatedAt": u64::try_from(created_at).unwrap_or(0),
                "mode": "external",
                "label": request.label,
            });
            let _ = self
                .seams
                .session_append(&request.parent_id, crate::wire::CATALOG_EVENT, &row);
        }
        if let Some(current) = self
            .resident
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_mut(&child_id)
        {
            current.announced = true;
        }
        self.seams.emit_lifecycle(
            crate::wire::EVENT_START,
            &serde_json::json!({
                "runId": uuid::Uuid::new_v4().to_string(),
                "provider": provider.name,
                "id": child_id,
                "local": false,
                "parent": request.parent_id,
            }),
        );
        // Drain a settlement that arrived before this activation existed
        // (the provider may settle before its START reply is consumed).
        let early = self
            .pending_external
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&run_id);
        if let Some(result) = early {
            *result_cell
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(result);
            self.settle_child(&child_id);
        }
        Ok(StartReceipt {
            child_id,
            message_id: None,
        })
    }
    /// Interrupts one live child's current execution under the supplied
    /// authority (dsh `SubagentManager.interrupt`): fire-and-return, the
    /// four unauthorized shapes refuse before any signal.
    ///
    /// # Errors
    ///
    /// The authority refusal (an absent target is an accepted no-op).
    ///
    /// # Panics
    ///
    /// Panics when the resident map's lock is poisoned; a prior holder
    /// panicked mid-operation.
    pub fn interrupt(
        &self,
        target_session_id: &str,
        authority: &InterruptAuthority,
    ) -> Result<(), SubagentError> {
        if let InterruptAuthority::Ancestor { agent } = authority {
            if !self.seams.agent_live(agent).unwrap_or(false) {
                return Err(SubagentError::unauthorized(format!(
                    "interrupting \"{target_session_id}\" requires the exact live ancestor agent"
                )));
            }
            if agent == target_session_id {
                return Err(SubagentError::unauthorized(format!(
                    "agent \"{agent}\" cannot interrupt itself"
                )));
            }
        }
        let activation = {
            let resident = self
                .resident
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            resident.get(target_session_id).cloned()
        };
        let Some(activation) = activation else {
            return Ok(());
        };
        match authority {
            InterruptAuthority::User { parent_session_id } => {
                if activation.parent_id != *parent_session_id {
                    return Err(SubagentError::unauthorized(format!(
                        "subagent \"{target_session_id}\" belongs to another parent session"
                    )));
                }
            }
            InterruptAuthority::Ancestor { agent } => {
                if !activation.ancestry.iter().any(|id| id == agent) {
                    return Err(SubagentError::unauthorized(format!(
                        "subagent \"{target_session_id}\" is not a live descendant of agent \"{agent}\""
                    )));
                }
            }
        }
        self.interrupt_activation(&activation, &authority.cancel_kind());
        Ok(())
    }
    /// Applies one provider-reported external settlement (the M3 ACP
    /// bridge's settle event): writes the run's result cell and settles
    /// the activation. Returns whether a matching live run existed (a
    /// late event for an already-disposed child is a no-op).
    ///
    /// # Panics
    ///
    /// Panics when the resident map's lock is poisoned; a prior holder
    /// panicked mid-operation.
    pub fn external_settled(&self, run_id: &str, result: crate::domain::SubagentResult) -> bool {
        // Hold the pending lock across the resident scan: registration
        // inserts the activation before draining this map, so a settlement
        // is either observed here or parked for that drain (never missed).
        let mut pending = self
            .pending_external
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let found = {
            let resident = self
                .resident
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            resident
                .iter()
                .find_map(|(child_id, activation)| match &activation.resource {
                    Resource::External { run, .. } if run.run_id == run_id => {
                        Some((child_id.clone(), Arc::clone(&run.result)))
                    }
                    _ => None,
                })
        };
        let Some((child_id, cell)) = found else {
            if pending.len() >= PENDING_SETTLEMENTS_CAP
                && let Some(oldest) = pending.keys().next().cloned()
            {
                pending.remove(&oldest);
            }
            pending.insert(run_id.to_owned(), result);
            return true;
        };
        drop(pending);
        *cell
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(result);
        self.settle_child(&child_id);
        true
    }
    /// Whether one provider name is registered (the dsh
    /// `getProvider(name) !== undefined` probe).
    ///
    /// # Panics
    ///
    /// Panics when the provider registry's lock is poisoned.
    #[must_use]
    pub fn provider_exists(&self, name: &str) -> bool {
        self.providers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .any(|provider| provider.name == name)
    }
    /// Reads a caller-delivery activation's terminal result without
    /// blocking: `None` while pending, `Some(result)` once settled.
    ///
    /// # Errors
    ///
    /// Returns `UNKNOWN_ACTIVATION` when no caller-owned activation
    /// result cell exists for the id.
    ///
    /// # Panics
    ///
    /// Panics when the caller-results or cell lock is poisoned.
    pub fn activation_result(
        &self,
        child_id: &str,
    ) -> Result<Option<crate::domain::SubagentResult>, SubagentError> {
        let cell = self
            .caller_results
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(child_id)
            .cloned();
        let Some(cell) = cell else {
            return Err(SubagentError::new(
                "UNKNOWN_ACTIVATION",
                format!("subagent activation \"{child_id}\" is not active"),
            ));
        };
        Ok(cell
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone())
    }
    /// Disposes one activation exactly (the dsh `activation.dispose()`):
    /// cancels and disposes the child session (local) or stops the run
    /// (external), removes the residency, releases its pool slot, and
    /// drops any caller result cell. Unknown ids are an idempotent no-op.
    ///
    /// # Errors
    ///
    /// Returns the aggregate dispose failure text after every boundary
    /// was attempted.
    ///
    /// # Panics
    ///
    /// Panics when the resident, caller-result, catalog-cache, pool, or
    /// per-child operation lock is poisoned.
    pub fn dispose_activation(&self, child_id: &str) -> Result<(), SubagentError> {
        let child_mutex = self.child_lock(child_id);
        let _guard = child_mutex
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let activation = {
            let resident = self
                .resident
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            resident.get(child_id).cloned()
        };
        let mut failures = Vec::new();
        if let Some(activation) = activation {
            let end_result = if activation.settled {
                None
            } else {
                let mut result = self.capture_result(&activation);
                if matches!(&activation.resource, Resource::Local { .. })
                    && result.stop_reason == crate::domain::StopReason::Completed
                {
                    result.stop_reason = crate::domain::StopReason::Aborted;
                }
                Some(result)
            };
            match &activation.resource {
                Resource::Local { .. } => {
                    if !activation.settled {
                        let cause = serde_json::json!({ "kind": "parent" });
                        let _ = self.seams.agent_cancel(child_id, &cause, true);
                    }
                    if let Err(error) = self.seams.agent_dispose(child_id) {
                        failures.push(error);
                    }
                }
                Resource::External { run, .. } => {
                    (run.stop)(&serde_json::json!({ "kind": "parent" }));
                }
            }
            self.resident
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(child_id);
            activation.pool.release();
            self.release_unused_root_pools();
            if matches!(
                &activation.resource,
                Resource::Local {
                    structured: Some(_),
                    ..
                }
            ) && let Err(error) = self.seams.unregister_structured_tool(child_id)
            {
                failures.push(format!(
                    "structured tool unregister for {child_id}: {error}"
                ));
            }
            if let Some(result) = &end_result {
                self.emit_end(&activation, result);
            }
        }
        self.caller_results
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(child_id);
        self.catalog_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(child_id);
        if failures.is_empty() {
            Ok(())
        } else {
            Err(SubagentError::new("DRAIN_FAILED", failures.join("; ")))
        }
    }
    /// Rolls back one activation whose start failed after materialization
    /// (dsh `rollbackUnpublished`): stops and disposes its handle, drops the
    /// residency and caller-result cell, and returns the pool slot. The
    /// caller already holds the per-child lock.
    pub(super) fn rollback_unpublished(&self, activation: &Activation) {
        if matches!(
            &activation.resource,
            Resource::Local {
                structured: Some(_),
                ..
            }
        ) && let Err(error) = self.seams.unregister_structured_tool(&activation.child_id)
        {
            eprintln!(
                "fr: subagent: structured tool unregister for {} failed: {error}",
                activation.child_id
            );
        }
        match &activation.resource {
            Resource::Local { .. } => {
                let cause = serde_json::json!({ "kind": "parent" });
                let _ = self.seams.agent_cancel(&activation.child_id, &cause, true);
                if let Err(error) = self.seams.agent_dispose(&activation.child_id) {
                    eprintln!(
                        "fr: subagent: rollback dispose for {} failed: {error}",
                        activation.child_id
                    );
                }
            }
            Resource::External { run, .. } => {
                (run.stop)(&serde_json::json!({ "kind": "parent" }));
            }
        }
        self.resident
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&activation.child_id);
        activation.pool.release();
        self.release_unused_root_pools();
        self.caller_results
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&activation.child_id);
        self.catalog_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&activation.child_id);
    }
    /// The natural-settlement entry the status listener calls (dsh
    /// `watchLocalSettlement`'s settle decision): re-checks under the
    /// per-child lock, captures the result, delivers the notice, and
    /// releases the residency epoch.
    ///
    /// # Panics
    ///
    /// Panics when the resident map's or the per-child operation lock
    /// is poisoned; a prior holder panicked mid-operation.
    pub fn settle_child(&self, child_id: &str) {
        let activation = {
            let resident = self
                .resident
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            resident.get(child_id).cloned()
        };
        let Some(activation) = activation else {
            return;
        };
        if activation.settled {
            return;
        }
        let child_mutex = self.child_lock(child_id);
        let _guard = child_mutex
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Re-read under the lock: a delivery may have re-armed the child.
        let activation = {
            let resident = self
                .resident
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(current) = resident.get(child_id) else {
                return;
            };
            let local = matches!(current.resource, Resource::Local { .. });
            if current.settled
                || !current.owned_children.is_empty()
                || (local && self.seams.agent_status(child_id).unwrap_or("running") != "idle")
            {
                return;
            }
            let activation = current.clone();
            drop(resident);
            activation
        };
        self.finish_settlement(&activation);
    }
    /// Marks one activation settled and delivers the account (dsh
    /// `finishDisposal` + `notifySettlement` + `observer.settle`).
    pub(super) fn finish_settlement(&self, activation: &Activation) {
        let result = self.capture_result(activation);
        let _ = self.seams.session_flush(&activation.child_id);
        // Delivery precedes the settled flag, in this thread's order: the
        // delivery's agent require enqueues the notice (the runner's
        // agent-status fence reads Running from that instant), so the
        // wait-for-children flag can only flip false after the fence is
        // armed — the runner can never settle between the flag and the
        // queued turn (the acp_delegate closing-message flake).
        if activation.delivery == DeliveryMode::Caller {
            let cell = self
                .caller_results
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(&activation.child_id)
                .cloned();
            if let Some(cell) = cell {
                *cell
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(result.clone());
            }
        } else if activation.announced {
            let _guard = DeliveryInFlight::new(self, activation.parent_id.clone());
            self.deliver_settlement(activation, &result);
        }
        {
            let mut resident = self
                .resident
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(current) = resident.get_mut(&activation.child_id) {
                current.settled = true;
            }
        }
        if activation.delivery != DeliveryMode::Caller {
            activation.pool.release();
            {
                let mut resident = self
                    .resident
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                resident.remove(&activation.child_id);
            }
            if matches!(
                &activation.resource,
                Resource::Local {
                    structured: Some(_),
                    ..
                }
            ) && let Err(error) = self.seams.unregister_structured_tool(&activation.child_id)
            {
                eprintln!(
                    "fr: subagent: structured tool unregister for {} failed: {error}",
                    activation.child_id
                );
            }
            self.release_unused_root_pools();
        }
        self.emit_end(activation, &result);
    }
    /// Emits the terminal subagent lifecycle edge for one activation.
    pub(super) fn emit_end(&self, activation: &Activation, result: &crate::domain::SubagentResult) {
        let local = matches!(activation.resource, Resource::Local { .. });
        self.seams.emit_lifecycle(
            crate::wire::EVENT_END,
            &serde_json::json!({
                "runId": uuid::Uuid::new_v4().to_string(),
                "provider": activation.provider,
                "id": activation.child_id,
                "local": local,
                "parent": activation.parent_id,
                "stopReason": result.stop_reason.as_str(),
                "lastAssistantMessage": &result.output,
            }),
        );
    }
    /// Delivers the settlement notice to the durable direct parent (dsh
    /// `notifySettlement`): a queue turn for an idle parent, a steer at
    /// the nearest step for a running one.
    pub(super) fn deliver_settlement(
        &self,
        activation: &Activation,
        result: &crate::domain::SubagentResult,
    ) {
        let parent_live = self
            .seams
            .agent_live(&activation.parent_id)
            .unwrap_or(false);
        if !parent_live {
            return;
        }
        let summary =
            crate::domain::settlement_summary(&activation.child_id, result.stop_reason, true);
        let blocks = crate::domain::settlement_notice_blocks(&activation.child_id, result, true);
        let message = serde_json::json!({
            "role": "user",
            "id": uuid::Uuid::new_v4().to_string(),
            "content": blocks,
            "source": crate::domain::settlement_source(&summary, &activation.child_id),
        });
        let status = self
            .seams
            .agent_status(&activation.parent_id)
            .unwrap_or("idle");
        let delivered = if status == "idle" {
            self.seams.agent_followup(&activation.parent_id, &message)
        } else {
            self.seams.agent_steer(&activation.parent_id, &message)
        };
        if delivered.is_err() {
            // The fallback injection is best-effort (dsh
            // `notifySettlement` catches and logs the delivery
            // failure; the settlement account is already durable).
            let _ = self.seams.agent_inject(&activation.parent_id, &message);
        }
    }
    /// Captures the local run result from the child log suffix (dsh
    /// `captureLocalResult`): the final assistant output, the epoch stop
    /// reason, and the committed structured value.
    pub(super) fn capture_result(&self, activation: &Activation) -> crate::domain::SubagentResult {
        let (output_start, structured, failed) = match &activation.resource {
            Resource::Local {
                output_start,
                structured,
                failed,
            } => (output_start, structured, failed),
            Resource::External { run, .. } => {
                return run
                    .result
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone()
                    .unwrap_or_else(|| crate::domain::SubagentResult {
                        output: Vec::new(),
                        structured: None,
                        stop_reason: crate::domain::StopReason::Error,
                        diagnostic: Some("external subagent settled without a result".to_owned()),
                    });
            }
        };
        let observation = self
            .seams
            .session_read(&activation.child_id)
            .unwrap_or_else(|_| Observation {
                source: "empty".to_owned(),
                header: serde_json::Value::Null,
                inherited_event_count: 0,
                total: 0,
                revision: None,
                events: Vec::new(),
            });
        let suffix_start = usize::try_from(*output_start).unwrap_or(0);
        let suffix: Vec<serde_json::Value> = observation
            .events
            .iter()
            .skip(suffix_start)
            .cloned()
            .collect();
        let output = crate::assistant_output::final_assistant_output(&suffix).unwrap_or_default();
        let stop_reason = if *failed {
            crate::domain::StopReason::Error
        } else {
            epoch_stop_reason(&suffix)
        };
        let structured_value = structured.as_ref().and_then(|runtime| {
            runtime
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .captured()
                .cloned()
        });
        match (structured.as_ref(), structured_value) {
            (Some(_), Some(value)) => crate::domain::SubagentResult {
                output,
                stop_reason,
                structured: Some(value),
                diagnostic: None,
            },
            (Some(_), None) if stop_reason == crate::domain::StopReason::Completed => {
                crate::domain::SubagentResult {
                    output,
                    stop_reason: crate::domain::StopReason::Error,
                    structured: None,
                    diagnostic: None,
                }
            }
            _ => crate::domain::SubagentResult {
                output,
                stop_reason,
                structured: None,
                diagnostic: None,
            },
        }
    }
    /// Observes one authoritative tool result for the scoped
    /// structured-output runtime (dsh `attachStructuredRuntime`'s
    /// `tools/result` listener arm): the staged entry commits on the
    /// structured tool's own success, and a nested capture waits for its
    /// enclosing transport's result.
    ///
    /// # Panics
    ///
    /// Panics when the resident map's or the scoped runtime's lock is
    /// poisoned; a prior holder panicked mid-operation.
    pub fn observe_tool_result(
        &self,
        agent_id: &str,
        tool_name: &str,
        execution: &str,
        parent_execution: Option<&str>,
        is_error: bool,
    ) {
        let runtime = {
            let resident = self
                .resident
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(activation) = resident.get(agent_id) else {
                return;
            };
            let Resource::Local {
                structured: Some(runtime),
                ..
            } = &activation.resource
            else {
                return;
            };
            let runtime = Arc::clone(runtime);
            drop(resident);
            runtime
        };
        runtime
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .observe_result(tool_name, execution, parent_execution, is_error);
    }
    /// Marks one live failure at the driver's error boundary (dsh
    /// `observeLocalFailure`): a later committed turn ending clears it.
    ///
    /// # Panics
    ///
    /// Panics when the resident map's lock is poisoned; a prior holder
    /// panicked mid-operation.
    pub fn observe_error(&self, session_id: &str) {
        let mut resident = self
            .resident
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(activation) = resident.get_mut(session_id)
            && let Resource::Local { failed, .. } = &mut activation.resource
        {
            *failed = true;
        }
    }
    /// Clears the failure marker when a later terminal event commits
    /// (dsh `session/event` turn/end listener arm).
    ///
    /// # Panics
    ///
    /// Panics when the resident map's lock is poisoned; a prior holder
    /// panicked mid-operation.
    pub fn observe_turn_end(&self, session_id: &str) {
        let mut resident = self
            .resident
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(activation) = resident.get_mut(session_id)
            && let Resource::Local { failed, .. } = &mut activation.resource
        {
            *failed = false;
        }
    }
    /// Reads one session's full catalog projection from the event log
    /// start (the cache-miss and reset path).
    pub(super) fn catalog_snapshot(
        &self,
        session_id: &str,
    ) -> Result<(Observation, Value, u64), SubagentError> {
        let observation = self
            .seams
            .observe_catalog_from(session_id, 0)
            .map_err(|detail| SubagentError::new("SUBAGENT_CONTROL_QUERY_UNAVAILABLE", detail))?;
        let inherited = observation.inherited_event_count;
        let mut state = serde_json::json!({ "inheritedEventCount": inherited });
        for event in &observation.events {
            state = crate::catalog::fold(Some(state), event, inherited);
        }
        Ok((observation, state, inherited))
    }
    /// Cold-resumes one persisted direct child and submits the waiting
    /// turn (dsh `coldResume`): the descriptor supplies every
    /// reconstruction input; no provider is dispatched.
    ///
    /// # Errors
    ///
    /// The `NOT_RESUMABLE` or unauthorized refusal.
    pub(super) fn cold_resume(
        &self,
        parent_id: &str,
        child_id: &str,
        content: &[serde_json::Value],
        delivery: Delivery,
    ) -> Result<String, SubagentError> {
        let (observation, descriptor, agent_preset, route) =
            self.cold_resume_inputs(parent_id, child_id)?;
        let child_mutex = self.child_lock(child_id);
        let _guard = child_mutex
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // No availability assertion here: cold resume ADOPTS the persisted
        // child, whose log is observable by construction (dsh `coldResume`
        // re-checks admission, not identity availability; a live-driver
        // collision fails closed at the agent resume's registry guard
        // instead).
        let pool = self.reserve_slot(parent_id)?;
        let cwd = observation
            .header
            .get("cwd")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .unwrap_or_default();
        let depth = observation
            .header
            .get("delegationDepth")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let activation = Activation {
            child_id: child_id.to_owned(),
            provider: descriptor.provider,
            parent_id: parent_id.to_owned(),
            ancestry: self.lineage_of(parent_id),
            pool,
            resource: Resource::Local {
                output_start: u64::try_from(observation.events.len()).unwrap_or(u64::MAX),
                structured: None,
                failed: false,
            },
            announced: false,
            settled: false,
            owned_children: std::collections::BTreeSet::new(),
            delivery: DeliveryMode::Parent,
        };
        self.seams
            .agent_resume(child_id, &route, None)
            .map_err(|detail| {
                SubagentError::new(
                    "NOT_RESUMABLE",
                    format!("subagent \"{child_id}\" is unavailable: {detail}"),
                )
            })?;
        let _ = (cwd, depth, agent_preset);
        self.resident
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(child_id.to_owned(), activation);
        // The admission rides the SAME per-child critical section (dsh
        // `deliverFollowup`'s single `locks.run` domain): the child lock
        // is not reentrant, so the under-lock admission arm is called
        // directly instead of the self-locking `admit` face.
        self.admit_under_lock(parent_id, child_id, content, delivery, None)
    }
    /// The cold-resume reconstruction inputs (dsh `coldResume`'s
    /// descriptor fold): the observation cut, the continuable
    /// descriptor, the independently-selected preset restoration, and
    /// the resolved route.
    ///
    /// # Errors
    ///
    /// The `NOT_RESUMABLE` or unauthorized refusal.
    pub(super) fn cold_resume_inputs(
        &self,
        parent_id: &str,
        child_id: &str,
    ) -> Result<
        (
            Observation,
            crate::descriptor::ContinuableDescriptor,
            Option<String>,
            ChildRoute,
        ),
        SubagentError,
    > {
        let observation = self.seams.observe(child_id).map_err(|_detail| {
            SubagentError::new(
                "NOT_RESUMABLE",
                format!("subagent \"{child_id}\" is unavailable"),
            )
        })?;
        let header_parent = observation
            .header
            .get("parentSession")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        if header_parent.as_deref() != Some(parent_id) {
            return Err(SubagentError::unauthorized(format!(
                "subagent \"{child_id}\" belongs to another parent session"
            )));
        }
        let own_events: Vec<serde_json::Value> = observation
            .events
            .iter()
            .skip(usize::try_from(observation.inherited_event_count).unwrap_or(0))
            .cloned()
            .collect();
        let descriptor = crate::descriptor::fold(&own_events)
            .map_err(|detail| SubagentError::new("NOT_RESUMABLE", detail))?;
        let Some(crate::descriptor::FoldedDescriptor::Continuable(descriptor)) = descriptor else {
            return Err(SubagentError::new(
                "NOT_RESUMABLE",
                format!(
                    "subagent \"{child_id}\" has no supported continuation state and cannot be resumed; choose a different target"
                ),
            ));
        };
        // dsh `hasIndependentPresetSelection`: the own log is scanned in
        // order — a descriptor event first means the establishing
        // provider's composition stands, a preset-selection first means
        // an independent selection preceded it.
        let independently_selected = {
            let mut independent = false;
            for event in &own_events {
                let event_type = event.get("type").and_then(serde_json::Value::as_str);
                if event_type == Some(crate::wire::DESCRIPTOR_EVENT) {
                    break;
                }
                if event_type == Some(crate::wire::PRESET_SELECTED_EVENT) {
                    independent = true;
                    break;
                }
            }
            independent
        };
        let agent_preset = if independently_selected {
            let state = self
                .seams
                .projection_state(child_id, "agentPreset")
                .map_err(|_unavailable| {
                    SubagentError::new(
                        "NOT_RESUMABLE",
                        format!(
                            "subagent \"{child_id}\" has no agent preset projection for restoration"
                        ),
                    )
                })?;
            match state.and_then(|value| value.as_str().map(str::to_owned)) {
                Some(preset) => Some(preset),
                None => {
                    return Err(SubagentError::new(
                        "NOT_RESUMABLE",
                        format!(
                            "subagent \"{child_id}\" has no agent preset projection for restoration"
                        ),
                    ));
                }
            }
        } else {
            None
        };
        let route = ChildRoute {
            provider: descriptor.agent_provider.clone(),
            model: descriptor.agent_model.clone(),
            reasoning_effort: descriptor
                .agent_reasoning_effort
                .as_ref()
                .map(|effort| serde_json::json!(effort)),
            max_tokens: None,
        };
        Ok((observation, descriptor, agent_preset, route))
    }
    /// The resident admission path shared by delivery and cold resume
    /// (dsh `submitAdmitted` + `announce`): takes the per-child lock,
    /// then runs the under-lock admission arm.
    ///
    /// # Errors
    ///
    /// The closing, unauthorized, input-closed, or not-continuable
    /// refusal.
    pub(super) fn admit(
        &self,
        activation: &Activation,
        parent_id: &str,
        child_id: &str,
        content: &[serde_json::Value],
        delivery: Delivery,
        source: Option<&serde_json::Value>,
    ) -> Result<String, SubagentError> {
        let _ = activation;
        let child_mutex = self.child_lock(child_id);
        let _guard = child_mutex
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.admit_under_lock(parent_id, child_id, content, delivery, source)
    }
    /// Admits one message across the final synchronous cutoff (dsh
    /// `submitAdmitted` + `deliver`): the structured input gate, the
    /// activation-kind gate, and the steer/followup fork. Callers either
    /// hold the per-child lock already (the cold-resume critical
    /// section) or enter through [`Manager::admit`].
    ///
    /// # Panics
    ///
    /// Panics when the per-child operation lock, the resident map's
    /// lock, or the scoped runtime's lock is poisoned; a prior holder
    /// panicked mid-operation.
    pub(super) fn admit_under_lock(
        &self,
        parent_id: &str,
        child_id: &str,
        content: &[serde_json::Value],
        delivery: Delivery,
        source: Option<&serde_json::Value>,
    ) -> Result<String, SubagentError> {
        let resident = self
            .resident
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(current) = resident.get(child_id) else {
            return Err(SubagentError::new(
                "ACTIVATION_CLOSING",
                "subagent activation is being disposed; the message was not accepted",
            ));
        };
        if current.parent_id != parent_id {
            return Err(SubagentError::unauthorized(format!(
                "subagent \"{child_id}\" belongs to another parent session"
            )));
        }
        if let Resource::Local {
            structured: Some(runtime),
            ..
        } = &current.resource
            && !runtime
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .accepts_input()
        {
            return Err(SubagentError::new(
                "INPUT_CLOSED",
                "subagent is submitting or has submitted its structured result; the message was not accepted",
            ));
        }
        if matches!(&current.resource, Resource::External { .. }) {
            return Err(SubagentError::new(
                "NOT_CONTINUABLE",
                format!("subagent \"{child_id}\" does not accept follow-up input"),
            ));
        }
        drop(resident);
        let blocks: Vec<serde_json::Value> = if source.is_some() {
            content.to_vec()
        } else {
            let (blocks, source_value) = crate::domain::agent_message_blocks(parent_id, content);
            let _ = source_value;
            blocks
        };
        let message = serde_json::json!({
            "role": "user",
            "id": uuid::Uuid::new_v4().to_string(),
            "content": blocks,
            "source": source.cloned().unwrap_or_else(|| serde_json::json!({ "kind": "user" })),
        });
        match delivery {
            Delivery::Steer => self
                .seams
                .agent_steer(child_id, &message)
                .map_err(|detail| SubagentError::new("PARENT_UNAVAILABLE", detail))?,
            Delivery::Queue => self
                .seams
                .agent_followup(child_id, &message)
                .map_err(|detail| SubagentError::new("PARENT_UNAVAILABLE", detail))?,
        }
        let message_id = message
            .get("id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if let Some(current) = self
            .resident
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_mut(child_id)
        {
            current.announced = true;
        }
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
        Ok(message_id)
    }
    /// Creates the child session, appends the creation-window events,
    /// and attaches the driver (dsh `materializeTracked`'s local arm).
    pub(super) fn materialize_local(
        &self,
        _activation: &Activation,
        create: &ChildCreate,
        descriptor: &serde_json::Value,
        delegated: &crate::domain::DelegatedPolicyOverrides,
        agent_preset: Option<&str>,
    ) -> Result<(), SubagentError> {
        self.seams.agent_create(create).map_err(|detail| {
            SubagentError::new("NOT_RESUMABLE", format!("child create failed: {detail}"))
        })?;
        if let Some(preset) = agent_preset {
            let _ = self.seams.session_append(
                &create.session_id,
                crate::wire::PRESET_SELECTED_EVENT,
                &serde_json::json!({ "agentPreset": preset }),
            );
        }
        let _ = self.seams.session_append(
            &create.session_id,
            crate::wire::DESCRIPTOR_EVENT,
            descriptor,
        );
        for (event_type, data) in crate::domain::delegated_policy_events(delegated) {
            let _ = self
                .seams
                .session_append(&create.session_id, event_type, &data);
        }
        let _ = self
            .seams
            .working_directory_set(&create.session_id, &create.cwd);
        // The creation-window rows (header + preset + descriptor + policy)
        // must be on disk before `subagent/start` reaches consumers: a
        // root-realm TUI preview reads the child through the cold face, and
        // the persistence write buffer would otherwise hide the new session
        // for up to one batch window (`SESSION_QUERY_SESSION_NOT_FOUND`).
        self.seams
            .session_flush(&create.session_id)
            .map_err(|detail| {
                SubagentError::new(
                    "NOT_RESUMABLE",
                    format!("child materialization flush failed: {detail}"),
                )
            })?;
        Ok(())
    }
    /// Appends the durable direct-child fact to the parent log (dsh
    /// `establishCatalogChild`).
    pub(super) fn establish_catalog(
        &self,
        parent_id: &str,
        child_id: &str,
        label: &str,
    ) -> Result<(), SubagentError> {
        let created_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_millis());
        let row =
            crate::catalog::local_row(child_id, u64::try_from(created_at).unwrap_or(0), label);
        self.seams
            .session_append(parent_id, crate::wire::CATALOG_EVENT, &row)
            .map_err(|detail| SubagentError::new("CATALOG_UNAVAILABLE", detail))
    }
    /// Rejects the first requested capability the provider lacks (dsh
    /// `assertCapabilities`).
    ///
    /// # Errors
    ///
    /// The verbatim unsupported-capability refusal.
    pub(super) fn assert_capabilities(
        provider: &Provider,
        request: &StartRequest,
    ) -> Result<(), SubagentError> {
        if request.agent_preset.is_some()
            && (!provider.capabilities.agent_preset || provider.inherits_parent_context)
        {
            return Err(SubagentError::new(
                "UNSUPPORTED_CAPABILITY",
                format!(
                    "subagent provider \"{}\" does not support independent agent preset selection",
                    provider.name
                ),
            ));
        }
        let needs: [(bool, bool, &'static str); 3] = [
            (
                request.route.provider.is_some()
                    || request.route.model.is_some()
                    || request.route.reasoning_effort.is_some()
                    || request.route.max_tokens.is_some(),
                provider.capabilities.agent_options,
                "agentOptions",
            ),
            (
                request.output_schema.is_some(),
                provider.capabilities.output_schema,
                "outputSchema",
            ),
            (
                request.max_depth.is_some(),
                provider.capabilities.depth_limit,
                "depthLimit",
            ),
        ];
        for (needed, offered, capability) in needs {
            if needed && !offered {
                return Err(SubagentError::new(
                    "UNSUPPORTED_CAPABILITY",
                    format!(
                        "subagent provider \"{}\" does not support the \"{capability}\" capability",
                        provider.name
                    ),
                ));
            }
        }
        Ok(())
    }
}
