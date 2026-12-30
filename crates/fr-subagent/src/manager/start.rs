use super::{
    Activation, ChildRoute, DeliveryMode, Manager, Provider, ProviderKind, Resource, StartReceipt,
    StartRequest,
};
use crate::domain::SubagentError;
use std::sync::{Arc, Mutex};

impl Manager {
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
        crate::model_selection::require_initial_model(&route)?;
        if crate::model_selection::has_configured_llm_selection(&request.route) {
            self.validate_model_selection(&route)?;
        }
        // The sibling name is claimed synchronously before any startup work
        // (dsh `SiblingNameReservations.reserve`) and returned to the pool
        // when startup fails.
        let name = self.reserve_child_name(&request.parent_id, request.name.as_deref())?;
        let outcome = (|| -> Result<StartReceipt, SubagentError> {
            let path = self.path_for_new_child(&request.parent_id, &name);
            let descriptor =
                crate::descriptor::snapshot(&crate::descriptor::ContinuableDescriptor {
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
            if request.child_id.is_some() && self.seams.persisted_exists(&child_id).unwrap_or(false)
            {
                return Err(SubagentError::duplicate_child(&child_id));
            }
            let pool = self.reserve_slot(&request.parent_id)?;
            let activation = Activation {
                child_id: child_id.clone(),
                provider: provider.name.clone(),
                path: path.clone(),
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
                &crate::manager::ChildCreate {
                    session_id: child_id.clone(),
                    cwd,
                    seed: seeded,
                    inherited_event_count: u64::try_from(inherited_event_count).unwrap_or(u64::MAX),
                    meta: crate::manager::child_meta(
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
            // A fork inherits every event recorded at delegation except
            // the step in progress, including queued input; the child must
            // not process that inherited input (dsh `child.inbox.clear()`).
            if provider.inherits_parent_context
                && let Err(detail) = self.seams.agent_clear_inbox(&child_id)
            {
                self.rollback_unpublished(&activation);
                return Err(SubagentError::new("INBOX_UNAVAILABLE", detail));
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
            if let Err(error) =
                self.establish_catalog(&request.parent_id, &child_id, &request.label, &name)
            {
                self.rollback_unpublished(&activation);
                return Err(error);
            }
            Ok(StartReceipt {
                name: path.unwrap_or_else(|| child_id.clone()),
                child_id,
                message_id: Some(message_id),
            })
        })();
        if outcome.is_err() {
            self.release_child_name(&request.parent_id, &name);
        }
        outcome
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
        let route = super::resolve_child_route(
            &self.parent_route(&request.parent_id)?,
            &request.route,
            true,
            request.clear_inherited_effort,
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
        if request.delivery == DeliveryMode::Caller && request.name.is_some() {
            return Err(SubagentError::new(
                "UNSUPPORTED_CAPABILITY",
                "agent names require a cataloged child; caller-delivered external runs are not cataloged",
            ));
        }
        // Only parent-delivered external runs enter the catalog, so only
        // they hold a name (dsh `startExternal`).
        let reserved = if request.delivery == DeliveryMode::Parent {
            Some(self.reserve_child_name(&request.parent_id, request.name.as_deref())?)
        } else {
            None
        };
        let outcome = (|| -> Result<StartReceipt, SubagentError> {
            let path = reserved
                .as_deref()
                .and_then(|name| self.path_for_new_child(&request.parent_id, name));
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
                path: path.clone(),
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
            if let Some(name) = &reserved {
                let created_at = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |duration| duration.as_millis());
                let row = crate::catalog::external_row(
                    &child_id,
                    u64::try_from(created_at).unwrap_or(0),
                    Some(request.label.as_str()),
                    name,
                );
                let _ =
                    self.seams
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
                name: path.unwrap_or_else(|| child_id.clone()),
                child_id,
                message_id: None,
            })
        })();
        if outcome.is_err()
            && let Some(name) = &reserved
        {
            self.release_child_name(&request.parent_id, name);
        }
        outcome
    }
}
