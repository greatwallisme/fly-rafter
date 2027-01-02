// Rust guideline compliant 2026-11-06
//! The plugin's outbound faces: the copied `HostExports` require seam
//! (the fr-llm-retry `Outbound` twin) and the [`crate::manager::Seams`]
//! wire implementation over the consumed services.
//!
//! Every require is the synchronous dynamic-channel call the kernel
//! documents; the error carrier locates the `{"error": <text>}` body
//! the fr-approval spelling established.

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_OK};
use fr_wire::services::working_directory;
use fr_wire::services::{
    agent, approval, session_persistence, session_projections, system_prompt, tools, workspace,
};
use serde_json::{Value, json};

use crate::manager::{ChildCreate, ChildRoute, Observation, Seams};
use crate::wire;

/// The copied vtable wrapper (per-activation lifetime).
#[derive(Debug, Clone, Copy)]
pub struct Outbound(HostExports);

impl Outbound {
    /// Wraps the vtable copied at `setup`.
    #[must_use]
    pub const fn new(host: HostExports) -> Self {
        Self(host)
    }

    /// Performs one synchronous cross-plugin service call with the
    /// caller-owned growable buffer protocol.
    ///
    /// # Errors
    ///
    /// The host status plus the JSON detail document the host delivered.
    pub fn require(
        &self,
        service: &str,
        method: u32,
        body: &[u8],
    ) -> Result<Vec<u8>, (i32, String)> {
        let mut buffer = vec![0_u8; fr_wire::outbound::INITIAL_REPLY_CAPACITY];
        loop {
            let mut written: usize = 0;
            // SAFETY: the copied vtable is live for the activation; the
            // call runs on a host-invoked foreign entry's thread with an
            // empty foreign stack (no reentrancy).
            let status = unsafe {
                (self.0.require)(
                    self.0.host_handle,
                    service.as_ptr(),
                    service.len(),
                    method,
                    body.as_ptr(),
                    body.len(),
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &raw mut written,
                )
            };
            match status {
                STATUS_OK => {
                    buffer.truncate(written);
                    return Ok(buffer);
                }
                STATUS_CAPACITY => {
                    if buffer.len() >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                        return Err((
                            status,
                            "out-buffer exhausted at the documented ceiling".to_owned(),
                        ));
                    }
                    buffer.resize(buffer.len() * 2, 0);
                }
                failed => {
                    let detail =
                        String::from_utf8_lossy(&buffer[..written.min(buffer.len())]).to_string();
                    return Err((failed, detail));
                }
            }
        }
    }

    /// Publishes one fire-and-forget lifecycle edge.
    pub fn emit(&self, event: &str, payload: &Value) {
        let bytes = serde_json::to_vec(payload).unwrap_or_default();
        // SAFETY: the copied vtable is live for the activation; both
        // byte strings are read-only for the call's duration.
        unsafe {
            let _ = (self.0.emit)(
                self.0.host_handle,
                event.as_ptr(),
                event.len(),
                bytes.as_ptr(),
                bytes.len(),
            );
        }
    }

    /// Grants one committed target activation access to this plugin's
    /// `subagents` service (the D31 registration primitive; the
    /// fr-tools-builtin grant judgment — the descriptor's inject list is
    /// the capability basis, and the consumers' static declarations
    /// would close declaration cycles).
    ///
    /// # Errors
    ///
    /// The host status when the target is uncommitted or the grant is
    /// refused.
    pub fn grant(&self, target_service: &str, granted_service: &str) -> Result<(), String> {
        // SAFETY: the copied vtable is live until this activation's
        // teardown returns; both names are read-only byte strings for
        // the call's duration (the same contract as `require`/`emit`).
        let status = unsafe {
            (self.0.grant)(
                self.0.host_handle,
                target_service.as_ptr(),
                target_service.len(),
                granted_service.as_ptr(),
                granted_service.len(),
            )
        };
        if status == STATUS_OK {
            Ok(())
        } else {
            Err(format!(
                "grant {granted_service} to {target_service} failed with host status {status}"
            ))
        }
    }

    /// Registers one kernel teardown delivery: when this activation is
    /// disposed (including the failed-setup effect rollback), the kernel
    /// calls `method` on `service` with `{"owner": <this activation>}`.
    ///
    /// # Errors
    ///
    /// The host refusal status.
    pub fn watch(&self, service: &str, method: u32) -> Result<(), String> {
        // SAFETY: the copied vtable is live until this activation's
        // teardown returns; the name is a read-only byte string for the
        // call's duration (the same contract as `require`/`emit`).
        let status =
            unsafe { (self.0.watch)(self.0.host_handle, service.as_ptr(), service.len(), method) };
        if status == STATUS_OK {
            Ok(())
        } else {
            Err(format!(
                "watch {service}#{method} failed with host status {status}"
            ))
        }
    }

    /// The refusal detail's message body (the fr-approval carrier).
    #[must_use]
    pub fn message_of(detail: &str) -> String {
        let start = detail.find("{\"error\":").unwrap_or(0);
        serde_json::from_str::<Value>(&detail[start..])
            .ok()
            .and_then(|parsed| {
                parsed
                    .get("error")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| detail.to_owned())
    }
}

// SAFETY: the ABI vtable contract allows require/emit from any plugin
// thread, concurrently; the copy stays valid until this activation's
// `teardown` returns (the fr-approval `HostLink` twin judgment).
unsafe impl Send for Outbound {}

// SAFETY: same contract: sharing one copy only issues concurrent vtable
// calls, which the same contract explicitly allows.
unsafe impl Sync for Outbound {}

/// The manager's seams over the wire.
#[derive(Debug, Clone, Copy)]
pub struct WireSeams {
    outbound: Outbound,
}

impl WireSeams {
    /// One seam set over one outbound vtable copy.
    #[must_use]
    pub const fn new(outbound: Outbound) -> Self {
        Self { outbound }
    }

    /// One JSON require with the error body located.
    fn require_json(&self, service: &str, method: u32, body: &Value) -> Result<Value, String> {
        let bytes =
            serde_json::to_vec(body).map_err(|error| format!("request encode failed: {error}"))?;
        let reply = self
            .outbound
            .require(service, method, &bytes)
            .map_err(|(_, detail)| {
                format!(
                    "require {service}.{method} failed: {}",
                    Outbound::message_of(&detail)
                )
            })?;
        serde_json::from_slice(&reply).map_err(|error| format!("reply decode failed: {error}"))
    }
}

impl WireSeams {
    /// Observes one live or stored session starting at event index
    /// `start`, reading the persistence face directly (the lock-cycle
    /// break documented on `Seams::observe`).
    fn observe_at(&self, id: &str, start: u64) -> Result<Observation, String> {
        // Read the persistence face directly instead of calling the
        // `session-query` service in `fr-tools-builtin`. The latter would
        // close a lock cycle whenever the projection relay folds a subagent
        // projection while builtin tools concurrently call that projection:
        // tools-builtin -> session-projections -> subagent -> tools-builtin.
        // The projection fold/view endpoints themselves ride the pure
        // `session-folds` activation so a relay fold never waits on this
        // stateful lock (which can be held across child-realm teardown).
        let mut require = |method: u32, payload: &[u8]| {
            self.outbound
                .require(session_persistence::SERVICE_NAME, method, payload)
                .map_err(|(_, detail)| {
                    format!(
                        "require {}.{method} failed: {}",
                        session_persistence::SERVICE_NAME,
                        Outbound::message_of(&detail)
                    )
                })
        };
        let (source, log) = if let Some(log) =
            fr_wire::session_read::read_live_log_from(id, start, &mut require)?
        {
            ("live", log)
        } else {
            let Some(log) = fr_wire::session_read::read_cold_log_from(id, start, &mut require)?
            else {
                return Err(format!("session \"{id}\" not found"));
            };
            ("prepared", log)
        };
        Ok(Observation {
            source: source.to_owned(),
            header: log.header.unwrap_or(Value::Null),
            inherited_event_count: log.inherited_event_count,
            total: log.total,
            revision: log.revision,
            events: log.events,
        })
    }

    /// Observes one session starting at `start` through the filtered
    /// persistence faces (the catalog poll's tail read).
    fn observe_filtered_at(
        &self,
        id: &str,
        start: u64,
        types: &[&str],
    ) -> Result<Observation, String> {
        let mut require = |method: u32, payload: &[u8]| {
            self.outbound
                .require(session_persistence::SERVICE_NAME, method, payload)
                .map_err(|(_, detail)| {
                    format!(
                        "require {}.{method} failed: {}",
                        session_persistence::SERVICE_NAME,
                        Outbound::message_of(&detail)
                    )
                })
        };
        let (source, log) = if let Some(log) =
            fr_wire::session_read::read_live_log_from_filtered(id, start, types, &mut require)?
        {
            ("live-filtered", log)
        } else {
            let Some(log) =
                fr_wire::session_read::read_cold_log_from_filtered(id, start, types, &mut require)?
            else {
                return Err(format!("session \"{id}\" not found"));
            };
            ("prepared-filtered", log)
        };
        Ok(Observation {
            source: source.to_owned(),
            header: log.header.unwrap_or(Value::Null),
            inherited_event_count: log.inherited_event_count,
            total: log.total,
            revision: log.revision,
            events: log.events,
        })
    }
}

impl Seams for WireSeams {
    fn session_read(&self, id: &str) -> Result<Observation, String> {
        let mut require = |method: u32, payload: &[u8]| {
            self.outbound
                .require(session_persistence::SERVICE_NAME, method, payload)
                .map_err(|(_, detail)| {
                    format!(
                        "require {}.{method} failed: {}",
                        session_persistence::SERVICE_NAME,
                        Outbound::message_of(&detail)
                    )
                })
        };
        let log = fr_wire::session_read::read_live_log(id, &mut require)?
            .ok_or_else(|| format!("session \"{id}\" is not live in this store"))?;
        Ok(Observation {
            source: "live".to_owned(),
            header: log.header.unwrap_or(Value::Null),
            inherited_event_count: log.inherited_event_count,
            total: log.total,
            revision: log.revision,
            events: log.events,
        })
    }

    fn observe_catalog_from(&self, id: &str, start: u64) -> Result<Observation, String> {
        self.observe_filtered_at(id, start, &[crate::wire::CATALOG_EVENT])
    }

    fn request_header(&self, id: &str) -> Result<Option<Value>, String> {
        let parsed = self.require_json(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_REQUEST_HEADER,
            &json!({ "id": id }),
        )?;
        Ok(parsed.get("header").cloned())
    }

    fn model_selection(&self, id: &str) -> Result<Option<Value>, String> {
        let parsed = self.require_json(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            &json!({ "id": id, "key": "modelSelection" }),
        )?;
        Ok(parsed
            .get("state")
            .filter(|state| !state.is_null())
            .cloned())
    }

    fn agent_max_tokens(&self, id: &str) -> Result<Option<u64>, String> {
        let parsed = self.require_json(
            agent::SERVICE_NAME,
            agent::METHOD_STATUS,
            &json!({ "sessionId": id }),
        )?;
        Ok(parsed.get("maxTokens").and_then(Value::as_u64))
    }

    fn session_append(&self, id: &str, event_type: &str, data: &Value) -> Result<(), String> {
        self.require_json(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_APPEND,
            &json!({ "id": id, "type": event_type, "data": data }),
        )?;
        Ok(())
    }

    fn agent_live(&self, id: &str) -> Result<bool, String> {
        let parsed = self.require_json(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE,
            &json!({ "sessionId": id }),
        )?;
        Ok(parsed.get("live").and_then(Value::as_bool).unwrap_or(false))
    }

    fn agent_status(&self, id: &str) -> Result<&'static str, String> {
        let parsed = self.require_json(
            agent::SERVICE_NAME,
            agent::METHOD_STATUS,
            &json!({ "sessionId": id }),
        )?;
        match parsed.get("status").and_then(Value::as_str) {
            Some("running") => Ok("running"),
            _ => Ok("idle"),
        }
    }

    fn agent_create(&self, create: &ChildCreate) -> Result<(), String> {
        let meta = create.meta.clone();
        let mut body = json!({
            "sessionId": create.session_id,
            "cwd": create.cwd,
            "meta": meta,
            "inheritedEventCount": create.inherited_event_count,
        });
        if let Some(seed) = &create.seed {
            body["seed"] = json!(seed);
        }
        if let Some(provider) = &create.route.provider {
            body["provider"] = json!(provider);
        }
        if let Some(model) = &create.route.model {
            body["model"] = json!(model);
        }
        if let Some(effort) = &create.route.reasoning_effort {
            body["reasoningEffort"] = effort.clone();
        }
        if let Some(max_tokens) = create.route.max_tokens {
            body["maxTokens"] = json!(max_tokens);
        }
        self.require_json(agent::SERVICE_NAME, agent::METHOD_CREATE_FROM_DATA, &body)?;
        Ok(())
    }

    fn agent_resume(
        &self,
        session_id: &str,
        route: &ChildRoute,
        _meta_patch: Option<Value>,
    ) -> Result<(), String> {
        let mut body = json!({ "sessionId": session_id });
        if let Some(provider) = &route.provider {
            body["provider"] = json!(provider);
        }
        if let Some(model) = &route.model {
            body["model"] = json!(model);
        }
        if let Some(effort) = &route.reasoning_effort {
            body["reasoningEffort"] = effort.clone();
        }
        if let Some(max_tokens) = route.max_tokens {
            body["maxTokens"] = json!(max_tokens);
        }
        self.require_json(agent::SERVICE_NAME, agent::METHOD_RESUME, &body)?;
        Ok(())
    }

    fn agent_followup(&self, id: &str, message: &Value) -> Result<(), String> {
        self.require_json(
            agent::SERVICE_NAME,
            agent::METHOD_FOLLOWUP,
            &json!({ "sessionId": id, "message": message }),
        )?;
        Ok(())
    }

    fn agent_steer(&self, id: &str, message: &Value) -> Result<(), String> {
        self.require_json(
            agent::SERVICE_NAME,
            agent::METHOD_STEER,
            &json!({ "sessionId": id, "message": message }),
        )?;
        Ok(())
    }

    fn agent_inject(&self, id: &str, message: &Value) -> Result<(), String> {
        self.require_json(
            agent::SERVICE_NAME,
            agent::METHOD_INJECT,
            &json!({ "sessionId": id, "message": message }),
        )?;
        Ok(())
    }

    fn agent_cancel(&self, id: &str, cause: &Value, keep_inbox: bool) -> Result<(), String> {
        self.require_json(
            agent::SERVICE_NAME,
            agent::METHOD_CANCEL,
            &json!({ "sessionId": id, "cause": cause, "keepInbox": keep_inbox }),
        )?;
        Ok(())
    }

    fn agent_set_options(&self, id: &str, selection: &Value) -> Result<(), String> {
        let mut body = json!({
            "sessionId": id,
            "provider": selection.get("provider").cloned().unwrap_or(Value::Null),
            "model": selection.get("model").cloned().unwrap_or(Value::Null),
        });
        if let Some(effort) = selection.get("reasoningEffort").and_then(Value::as_str) {
            body["reasoningEffort"] = json!(effort);
        }
        self.require_json(agent::SERVICE_NAME, agent::METHOD_SET_OPTIONS, &body)?;
        Ok(())
    }

    fn llm_prepare_call(&self, config: &Value) -> Result<Value, String> {
        self.require_json(
            fr_wire::services::llm::SERVICE_NAME,
            fr_wire::services::llm::METHOD_PREPARE_CALL,
            &json!({ "request": config }),
        )
    }

    fn llm_list_models(&self, provider: &str) -> Result<Vec<Value>, String> {
        let reply = self.require_json(
            fr_wire::services::llm::SERVICE_NAME,
            fr_wire::services::llm::METHOD_LIST_MODELS,
            &json!({ "provider": provider }),
        )?;
        Ok(reply
            .get("models")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default())
    }

    fn agent_clear_inbox(&self, id: &str) -> Result<(), String> {
        self.require_json(
            agent::SERVICE_NAME,
            agent::METHOD_INBOX_CLEAR,
            &json!({ "sessionId": id }),
        )?;
        Ok(())
    }

    fn agent_dispose(&self, id: &str) -> Result<(), String> {
        self.require_json(
            agent::SERVICE_NAME,
            agent::METHOD_DISPOSE,
            &json!({ "sessionId": id }),
        )?;
        Ok(())
    }

    fn session_flush(&self, id: &str) -> Result<(), String> {
        self.require_json(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_SESSION_FLUSH,
            &json!({ "id": id }),
        )?;
        Ok(())
    }

    fn persisted_exists(&self, id: &str) -> Result<bool, String> {
        let parsed = self.require_json(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_COLD_READ,
            &json!({ "id": id, "includeEvents": false }),
        )?;
        Ok(parsed.get("log").is_some())
    }

    fn observe(&self, id: &str) -> Result<Observation, String> {
        self.observe_at(id, 0)
    }

    fn session_header(&self, id: &str) -> Result<Value, String> {
        let require = |method: u32, payload: &[u8]| {
            self.outbound
                .require(session_persistence::SERVICE_NAME, method, payload)
                .map_err(|(_, detail)| {
                    format!(
                        "require {}.{method} failed: {}",
                        session_persistence::SERVICE_NAME,
                        Outbound::message_of(&detail)
                    )
                })
        };
        let live = serde_json::to_vec(&json!({
            "id": id,
            "includeEvents": false,
            "includeSurface": false,
        }))
        .map_err(|error| format!("session header encode failed: {error}"))?;
        match require(session_persistence::METHOD_SESSION_READ, &live) {
            Ok(reply) => {
                let parsed: Value = serde_json::from_slice(&reply)
                    .map_err(|error| format!("session header decode failed: {error}"))?;
                Ok(parsed.get("header").cloned().unwrap_or(Value::Null))
            }
            Err(error) if error.contains("is not live in this store") => {
                let cold = serde_json::to_vec(&json!({
                    "id": id,
                    "includeEvents": false,
                }))
                .map_err(|error| format!("session header encode failed: {error}"))?;
                let reply = require(session_persistence::METHOD_PERSISTED_COLD_READ, &cold)?;
                let parsed: Value = serde_json::from_slice(&reply)
                    .map_err(|error| format!("session header decode failed: {error}"))?;
                let Some(log) = parsed.get("log") else {
                    return Err(format!("session \"{id}\" not found"));
                };
                Ok(log.get("header").cloned().unwrap_or(Value::Null))
            }
            Err(error) => Err(error),
        }
    }

    fn observe_from(&self, id: &str, start: u64) -> Result<Observation, String> {
        self.observe_at(id, start)
    }

    fn agent_list(&self) -> Result<Vec<String>, String> {
        let parsed = self.require_json(agent::SERVICE_NAME, agent::METHOD_LIST, &json!({}))?;
        Ok(parsed
            .get("sessionIds")
            .and_then(Value::as_array)
            .map(|ids| {
                ids.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default())
    }

    fn session_inherited_event_count(&self, id: &str) -> Result<u64, String> {
        let require = |method: u32, payload: &[u8]| {
            self.outbound
                .require(session_persistence::SERVICE_NAME, method, payload)
                .map_err(|(_, detail)| {
                    format!(
                        "require {}.{method} failed: {}",
                        session_persistence::SERVICE_NAME,
                        Outbound::message_of(&detail)
                    )
                })
        };
        let live = serde_json::to_vec(&json!({
            "id": id,
            "includeEvents": false,
            "includeSurface": false,
        }))
        .map_err(|error| format!("session read encode failed: {error}"))?;
        let reply = match require(session_persistence::METHOD_SESSION_READ, &live) {
            Ok(reply) => {
                let parsed: Value = serde_json::from_slice(&reply)
                    .map_err(|error| format!("session read decode failed: {error}"))?;
                return Ok(parsed
                    .get("inheritedEventCount")
                    .and_then(Value::as_u64)
                    .unwrap_or(0));
            }
            Err(error) if error.contains("is not live in this store") => {
                let cold = serde_json::to_vec(&json!({
                    "id": id,
                    "includeEvents": false,
                }))
                .map_err(|error| format!("session read encode failed: {error}"))?;
                require(session_persistence::METHOD_PERSISTED_COLD_READ, &cold)?
            }
            Err(error) => return Err(error),
        };
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("session read decode failed: {error}"))?;
        Ok(parsed
            .pointer("/log/inheritedEventCount")
            .and_then(Value::as_u64)
            .unwrap_or(0))
    }

    fn archived_session_ids(&self) -> Vec<String> {
        let Ok(payload) = serde_json::to_vec(&json!({})) else {
            return Vec::new();
        };
        match self.outbound.require(
            workspace::SERVICE_NAME,
            workspace::METHOD_ARCHIVED_SESSION_IDS,
            &payload,
        ) {
            Ok(reply) => serde_json::from_slice::<Value>(&reply)
                .ok()
                .and_then(|value| value.get("archivedSessionIds").cloned())
                .and_then(|value| serde_json::from_value::<Vec<String>>(value).ok())
                .unwrap_or_default(),
            Err((_, detail))
                if detail.contains("undeclared_dependency")
                    || detail.contains("inactive_dependency") =>
            {
                Vec::new()
            }
            Err((_, detail)) => {
                eprintln!(
                    "fr-subagent: workspace archived-ids read failed: {}",
                    Outbound::message_of(&detail)
                );
                Vec::new()
            }
        }
    }

    fn projection_state(&self, id: &str, key: &str) -> Result<Option<Value>, String> {
        let parsed = self.require_json(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            &json!({ "id": id, "key": key }),
        )?;
        Ok(parsed.get("state").cloned())
    }

    fn working_directory_ensure(&self, agent: &str) -> Result<String, String> {
        let parsed = self.require_json(
            working_directory::SERVICE_NAME,
            working_directory::METHOD_ENSURE,
            &json!({ "agent": agent }),
        )?;
        parsed
            .get("cwd")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "working-directory ensure reply carries no cwd".to_owned())
    }

    fn working_directory_set(&self, agent: &str, path: &str) -> Result<(), String> {
        self.require_json(
            working_directory::SERVICE_NAME,
            working_directory::METHOD_SET,
            &json!({ "agent": agent, "path": path }),
        )?;
        Ok(())
    }

    fn approval_available(&self) -> Result<bool, String> {
        // The approval capability composes when its policy face answers;
        // a refused require reads as absent (the dsh optional-face read).
        let parsed = self.require_json(
            approval::SERVICE_NAME,
            approval::METHOD_DESCRIBE,
            &json!({}),
        );
        Ok(parsed.is_ok())
    }

    fn emit_lifecycle(&self, event: &str, payload: &Value) {
        self.outbound.emit(event, payload);
    }

    fn register_structured_tool(&self, child_id: &str, schema: &Value) -> Result<(), String> {
        let body = json!({
            "name": crate::structured::STRUCTURED_OUTPUT_TOOL,
            "agent": child_id,
            "description": crate::structured::STRUCTURED_OUTPUT_DESCRIPTION,
            "parameters": schema,
            "output": {
                "schema": crate::structured::output_schema(),
                "render": {
                    "service": wire::SERVICE_NAME,
                    "method": wire::METHOD_STRUCTURED_OUTPUT_TOOL_RENDER,
                },
            },
            "execute": {
                "service": wire::SERVICE_NAME,
                "method": wire::METHOD_STRUCTURED_OUTPUT_TOOL_EXECUTE,
            },
        });
        self.require_json(tools::SERVICE_NAME, tools::METHOD_REGISTER, &body)?;
        Ok(())
    }

    fn unregister_structured_tool(&self, child_id: &str) -> Result<(), String> {
        let id = format!(
            "{child_id}\u{0}{}",
            crate::structured::STRUCTURED_OUTPUT_TOOL
        );
        self.require_json(
            tools::SERVICE_NAME,
            tools::METHOD_UNREGISTER,
            &json!({ "id": id }),
        )?;
        Ok(())
    }
}

/// The activation-time registration set.
///
/// Covers the durable vocabulary, the four projection folds, the three
/// context providers, the structured section, the global tool
/// registrations, and the lifecycle listener.
///
/// # Errors
///
/// The first refused registration (the activation declines fail-closed).
pub fn register_all(
    outbound: &Outbound,
    manager: &crate::manager::Manager,
    tools_config: &crate::tools::DelegationSpec<'_>,
    interrupt: bool,
) -> Result<(), String> {
    declare_vocabulary(outbound)?;
    register_projections(outbound)?;
    register_contexts(outbound, tools_config.name)?;
    register_tools(outbound, manager, tools_config, interrupt)?;
    // The D31 grants: the tools fabric consumes the six tools'
    // execute/render endpoints, and the prompt assembly consumes the
    // registered context/section textProvider endpoints — both over their
    // own outbound vtables, so the capability rides grants instead of
    // static inject declarations (the fr-tools-builtin grant judgment; a
    // declared tools/system-prompt inject in those crates would close the
    // registration cycle). The timing holds: the four registrations above
    // park this setup until the tools and system-prompt activations commit,
    // so both grant targets are committed here.
    outbound
        .grant(fr_wire::services::tools::SERVICE_NAME, wire::SERVICE_NAME)
        .map_err(|detail| format!("grant tools: {detail}"))?;
    outbound
        .grant(
            fr_wire::services::system_prompt::SERVICE_NAME,
            wire::SERVICE_NAME,
        )
        .map_err(|detail| format!("grant system-prompt: {detail}"))?;
    // The four projection fold/view endpoints are registered on the pure
    // `session-folds` activation, whose setup grants the relay access;
    // this stateful activation no longer grants the relay a fold-call
    // right (a relay fold under this lock deadlocked with child-realm
    // disposal's thread join).
    Ok(())
}

/// Declares the three owned durable event types.
fn declare_vocabulary(outbound: &Outbound) -> Result<(), String> {
    let bytes = serde_json::to_vec(&json!({
        "types": [
            wire::CATALOG_EVENT,
            wire::DESCRIPTOR_EVENT,
            wire::PRESET_SELECTED_EVENT,
        ],
    }))
    .map_err(|error| format!("declare encode failed: {error}"))?;
    // The realm child and the parent may both run this setup; the
    // session service accepts an already-declared type set (18f).
    match outbound.require(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_DECLARE_EVENT_TYPES,
        &bytes,
    ) {
        Ok(_) => Ok(()),
        Err((_, detail)) if Outbound::message_of(&detail).contains("already declared") => Ok(()),
        Err((_, detail)) => Err(format!("declare: {}", Outbound::message_of(&detail))),
    }
}

/// Registers the four projection folds, each with its wire view.
///
/// The view endpoint matters for every key here: all four units publish a
/// cropped shape to the browser (the catalogue materializes its
/// chunked-list state, the identity narrows to `identity ?? null`, the
/// timing drops its host-only bookkeeping), and the relay may not call
/// back into this activation mid-push.
fn register_projections(outbound: &Outbound) -> Result<(), String> {
    use fr_wire::services::session_folds;
    let folds = [
        (
            "subagentCatalog",
            6_u32,
            session_folds::METHOD_SUBAGENT_CATALOG_FOLD,
            session_folds::METHOD_SUBAGENT_CATALOG_VIEW,
            vec![wire::CATALOG_EVENT],
        ),
        (
            "subagentTiming",
            3,
            session_folds::METHOD_SUBAGENT_TIMING_FOLD,
            session_folds::METHOD_SUBAGENT_TIMING_VIEW,
            vec!["turn/start", "turn/end", wire::DESCRIPTOR_EVENT],
        ),
        (
            "subagent",
            2,
            session_folds::METHOD_SUBAGENT_IDENTITY_FOLD,
            session_folds::METHOD_SUBAGENT_IDENTITY_VIEW,
            vec![wire::DESCRIPTOR_EVENT],
        ),
        (
            "agentPreset",
            1,
            session_folds::METHOD_SUBAGENT_AGENT_PRESET_FOLD,
            session_folds::METHOD_SUBAGENT_AGENT_PRESET_VIEW,
            vec![wire::PRESET_SELECTED_EVENT],
        ),
    ];
    for (key, state_version, method, view, event_types) in folds {
        let bytes = serde_json::to_vec(&json!({
            "key": key,
            "stateVersion": state_version,
            "fold": { "service": session_folds::SERVICE_NAME, "method": method },
            "view": { "service": session_folds::SERVICE_NAME, "method": view },
            "eventTypes": event_types,
        }))
        .map_err(|error| format!("projection encode failed: {error}"))?;
        outbound
            .require(
                session_projections::SERVICE_NAME,
                session_projections::METHOD_REGISTER,
                &bytes,
            )
            .map_err(|(_, detail)| {
                format!("projection {key}: {}", Outbound::message_of(&detail))
            })?;
    }
    Ok(())
}

/// The `tool:subagent` section order (the fr-system-prompt
/// `TOOL_SUBAGENT` table entry, dsh `getSectionOrder`).
pub const DELEGATION_SECTION_ORDER: f64 = 2800.0;

/// Registers the depth and delegation context text providers.
fn register_contexts(outbound: &Outbound, tool_name: &str) -> Result<(), String> {
    // The depth context's name follows the configured tool name (dsh
    // `tool:${toolName}:depth`); the delegation context keeps the fixed
    // `subagent:delegation` identity.
    let depth_name = format!("tool:{tool_name}:depth");
    let contexts = [
        (
            depth_name.as_str(),
            120.0,
            wire::METHOD_CONTEXT_DEPTH_TEXT,
            false,
        ),
        (
            "subagent:delegation",
            120.0,
            wire::METHOD_CONTEXT_DELEGATION_TEXT,
            false,
        ),
        (
            "subagent:identity",
            120.0,
            wire::METHOD_CONTEXT_IDENTITY_TEXT,
            true,
        ),
    ];
    // The owner-keyed release first: the kernel delivers
    // `RELEASE_BY_OWNER` through the failed-setup rollback too, so a
    // refused watch must abort before the contexts register — the other
    // order would park the depth/delegation contexts in the prompt
    // registry with no teardown delivery, and every re-activation would
    // die on the duplicate names (the fr-tools-builtin watch judgment).
    // The delivery itself releases whatever this activation owns at
    // teardown, so the one watch covers both contexts and the two
    // sections registered further down.
    outbound
        .watch(
            system_prompt::SERVICE_NAME,
            system_prompt::METHOD_RELEASE_BY_OWNER,
        )
        .map_err(|detail| format!("context release watch: {detail}"))?;
    for (name, order, method, required) in contexts {
        let bytes = serde_json::to_vec(&json!({
            "name": name,
            "order": order,
            "text": {
                "textProvider": { "service": wire::SERVICE_NAME, "method": method },
            },
            "interpolate": false,
            "required": required,
        }))
        .map_err(|error| format!("context encode failed: {error}"))?;
        outbound
            .require(
                system_prompt::SERVICE_NAME,
                system_prompt::METHOD_REGISTER_CONTEXT,
                &bytes,
            )
            .map_err(|(_, detail)| format!("context {name}: {}", Outbound::message_of(&detail)))?;
    }
    let section = serde_json::to_vec(&json!({
        "name": "tool:structured_output",
        "order": 9900.0,
        "text": {
            "textProvider": { "service": wire::SERVICE_NAME, "method": wire::METHOD_SECTION_STRUCTURED_TEXT },
        },
    }))
    .map_err(|error| format!("section encode failed: {error}"))?;
    outbound
        .require(
            system_prompt::SERVICE_NAME,
            system_prompt::METHOD_REGISTER_SECTION,
            &section,
        )
        .map_err(|(_, detail)| format!("section: {}", Outbound::message_of(&detail)))?;
    // The delegation guidance section (dsh `tool:${toolName}` at the
    // `TOOL_SUBAGENT` order; fr-system-prompt/src/orders.rs holds 2800).
    let delegation_name = format!("tool:{tool_name}");
    let section = serde_json::to_vec(&json!({
        "name": delegation_name,
        "order": DELEGATION_SECTION_ORDER,
        "text": {
            "textProvider": { "service": wire::SERVICE_NAME, "method": wire::METHOD_SECTION_DELEGATION_TEXT },
        },
        // Gate the guidance on the delegation tool's presence: a preset
        // that excludes `subagent`/`subagent_fork` (minimal) gets no
        // delegation guidance (dsh mounts the tool plugin per preset).
        "requiresTool": tool_name,
    }))
    .map_err(|error| format!("section encode failed: {error}"))?;
    outbound
        .require(
            system_prompt::SERVICE_NAME,
            system_prompt::METHOD_REGISTER_SECTION,
            &section,
        )
        .map_err(|(_, detail)| format!("section: {}", Outbound::message_of(&detail)))?;
    Ok(())
}

/// Registers the global tool arms with the tools service.
fn register_tools(
    outbound: &Outbound,
    _manager: &crate::manager::Manager,
    tools_config: &crate::tools::DelegationSpec<'_>,
    interrupt: bool,
) -> Result<(), String> {
    for spec in crate::tools::tool_registration_specs(
        tools_config,
        "subagent_fork",
        interrupt,
        tools_config.model_discovery,
    ) {
        let bytes = serde_json::to_vec(&spec)
            .map_err(|error| format!("tool registration encode failed: {error}"))?;
        outbound
            .require(tools::SERVICE_NAME, tools::METHOD_REGISTER, &bytes)
            .map_err(|(_, detail)| format!("tool register: {}", Outbound::message_of(&detail)))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use dougong_abi::STATUS_FAILED;
    use std::sync::Mutex;

    /// The recorded outbound faces of one scripted host.
    #[derive(Debug, Default)]
    struct Recorded {
        requires: Mutex<Vec<(String, u32)>>,
        registrations: Mutex<Vec<Value>>,
        watches: Mutex<Vec<(String, u32)>>,
        refuse_watch: bool,
    }

    // SAFETY: the recorded state is only touched behind its mutexes from
    // the vtable callbacks, which the ABI contract may invoke from any
    // plugin thread.
    unsafe impl Send for Recorded {}
    // SAFETY: same mutex-only access contract as `Send`.
    unsafe impl Sync for Recorded {}

    unsafe extern "C" fn recording_require(
        host: *mut std::os::raw::c_void,
        service: *const u8,
        service_len: usize,
        method: u32,
        in_data: *const u8,
        in_len: usize,
        out: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the fake vtable's own contract — the handle is the
        // `Recorded` reference, and the name buffer is valid for
        // `service_len` per the vtable contract.
        let recorded = unsafe { &*(host.cast::<Recorded>()) };
        // SAFETY: the name buffer is valid for `service_len` per the
        // same vtable contract.
        let service = unsafe {
            String::from_utf8_lossy(fr_host_link::read_host_slice(service, service_len))
                .into_owned()
        };
        if service == session_projections::SERVICE_NAME
            && method == session_projections::METHOD_REGISTER
            && !in_data.is_null()
        {
            // SAFETY: the payload is valid for `in_len` bytes.
            let payload = unsafe { fr_host_link::read_host_slice(in_data, in_len) };
            if let Ok(value) = serde_json::from_slice::<Value>(payload) {
                recorded.registrations.lock().expect("lock").push(value);
            }
        }
        recorded
            .requires
            .lock()
            .expect("lock")
            .push((service, method));
        let reply = br"{}";
        // SAFETY: caller-owned out-buffer contract.
        if unsafe { dougong_abi::write_out(reply, out, cap, out_len) } {
            STATUS_OK
        } else {
            dougong_abi::STATUS_CAPACITY
        }
    }

    unsafe extern "C" fn recording_watch(
        host: *mut std::os::raw::c_void,
        service: *const u8,
        service_len: usize,
        method: u32,
    ) -> i32 {
        // SAFETY: see `recording_require`.
        let recorded = unsafe { &*(host.cast::<Recorded>()) };
        // SAFETY: the name buffer is valid for `service_len` per the
        // same vtable contract.
        let service = unsafe {
            String::from_utf8_lossy(fr_host_link::read_host_slice(service, service_len))
                .into_owned()
        };
        recorded
            .watches
            .lock()
            .expect("lock")
            .push((service, method));
        if recorded.refuse_watch {
            STATUS_FAILED
        } else {
            STATUS_OK
        }
    }

    fn recorded_exports(recorded: &'static Recorded) -> HostExports {
        HostExports {
            host_handle: std::ptr::from_ref(recorded)
                .cast::<std::os::raw::c_void>()
                .cast_mut(),
            require: recording_require,
            emit: unused_emit,
            grant: unused_grant,
            watch: recording_watch,
            realm_spawn: fr_wire::vtable::realm_stubs::spawn,
            realm_retire: fr_wire::vtable::realm_stubs::retire,
            realm_require: fr_wire::vtable::realm_stubs::require,
            ..fr_wire::vtable::inert_host_exports()
        }
    }

    const extern "C" fn unused_emit(
        _host: *mut std::os::raw::c_void,
        _event: *const u8,
        _event_len: usize,
        _payload: *const u8,
        _payload_len: usize,
    ) -> i32 {
        STATUS_FAILED
    }

    const extern "C" fn unused_grant(
        _host: *mut std::os::raw::c_void,
        _target: *const u8,
        _target_len: usize,
        _granted: *const u8,
        _granted_len: usize,
    ) -> i32 {
        STATUS_FAILED
    }

    /// The projection registrations target the pure `session-folds`
    /// activation, never this stateful `subagents` activation: a relay
    /// fold holding the session-projections lock while waiting on this
    /// lock deadlocked against child-realm disposal's thread join.
    #[test]
    fn projection_registrations_target_the_pure_session_folds_activation() {
        use fr_wire::services::session_folds;
        let recorded: &'static Recorded = Box::leak(Box::default());
        let outbound = Outbound::new(recorded_exports(recorded));
        register_projections(&outbound).expect("projection registration");
        let registrations = recorded.registrations.lock().expect("lock");
        assert_eq!(registrations.len(), 4, "all four subagent units register");
        let services: std::collections::BTreeSet<&str> = registrations
            .iter()
            .flat_map(|row| [&row["fold"]["service"], &row["view"]["service"]])
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(
            services,
            std::collections::BTreeSet::from([session_folds::SERVICE_NAME]),
            "fold/view endpoints must ride the zero-outbound activation"
        );
        let methods: std::collections::BTreeSet<u64> = registrations
            .iter()
            .flat_map(|row| {
                [
                    row["fold"]["method"].as_u64().unwrap_or_default(),
                    row["view"]["method"].as_u64().unwrap_or_default(),
                ]
            })
            .collect();
        drop(registrations);
        for expected in [
            u64::from(session_folds::METHOD_SUBAGENT_CATALOG_FOLD),
            u64::from(session_folds::METHOD_SUBAGENT_TIMING_FOLD),
            u64::from(session_folds::METHOD_SUBAGENT_IDENTITY_FOLD),
            u64::from(session_folds::METHOD_SUBAGENT_AGENT_PRESET_FOLD),
            u64::from(session_folds::METHOD_SUBAGENT_CATALOG_VIEW),
            u64::from(session_folds::METHOD_SUBAGENT_TIMING_VIEW),
            u64::from(session_folds::METHOD_SUBAGENT_IDENTITY_VIEW),
            u64::from(session_folds::METHOD_SUBAGENT_AGENT_PRESET_VIEW),
        ] {
            assert!(methods.contains(&expected), "missing endpoint {expected}");
        }
    }

    /// The depth and delegation contexts ride the owner-keyed release:
    /// `register_contexts` requires both registrations and then registers
    /// the release watch (the teardown counterpart that keeps a disposed
    /// activation's contexts from blocking the re-activation).
    #[test]
    fn register_contexts_pairs_the_registrations_with_the_release_watch() {
        let recorded: &'static Recorded = Box::leak(Box::default());
        let outbound = Outbound::new(recorded_exports(recorded));
        register_contexts(&outbound, "subagent").expect("context registration");
        // Three context requires (the depth, delegation, and identity
        // contexts) plus the section family's two section requires, all
        // toward the system-prompt face.
        let requires = recorded.requires.lock().expect("lock");
        assert_eq!(
            requires.len(),
            5,
            "three contexts and two sections register: {requires:?}"
        );
        assert_eq!(
            requires
                .iter()
                .filter(|(_, method)| *method == system_prompt::METHOD_REGISTER_CONTEXT)
                .count(),
            3,
            "all three contexts register: {requires:?}"
        );
        drop(requires);
        assert_eq!(
            recorded.watches.lock().expect("lock").as_slice(),
            &[(
                system_prompt::SERVICE_NAME.to_owned(),
                system_prompt::METHOD_RELEASE_BY_OWNER
            )],
            "the contexts must be covered by the owner-keyed release watch"
        );
    }

    /// A refused watch declines the context registration (fail-closed,
    /// same as the require refusal).
    #[test]
    fn a_refused_release_watch_declines_the_context_registration() {
        let recorded: &'static Recorded = Box::leak(Box::new(Recorded {
            refuse_watch: true,
            ..Recorded::default()
        }));
        let outbound = Outbound::new(recorded_exports(recorded));
        let error = register_contexts(&outbound, "subagent").expect_err("refused watch");
        assert!(
            error.contains("watch"),
            "the watch refusal surfaces: {error}"
        );
        // The watch runs before the registrations: the refused activation
        // leaves nothing in the prompt registry, so the failed-setup
        // rollback re-opens cleanly instead of parking the context names
        // until process restart.
        assert!(
            recorded.requires.lock().expect("lock").is_empty(),
            "a refused watch must abort before any context registers"
        );
    }

    #[test]
    fn archived_session_ids_reads_the_dedicated_workspace_method() {
        use std::sync::Mutex;
        static CALLS: Mutex<Vec<(String, u32)>> = Mutex::new(Vec::new());
        unsafe extern "C" fn require(
            _host: *mut std::os::raw::c_void,
            service: *const u8,
            service_len: usize,
            method: u32,
            _in_data: *const u8,
            _in_len: usize,
            out: *mut u8,
            cap: usize,
            out_len: *mut usize,
        ) -> i32 {
            // SAFETY: the name buffer is valid for `service_len`.
            let service = unsafe {
                String::from_utf8_lossy(fr_host_link::read_host_slice(service, service_len))
                    .into_owned()
            };
            CALLS.lock().expect("lock").push((service, method));
            // SAFETY: caller-owned out-buffer contract.
            if unsafe {
                dougong_abi::write_out(br#"{"archivedSessionIds":["s1","s2"]}"#, out, cap, out_len)
            } {
                dougong_abi::STATUS_OK
            } else {
                dougong_abi::STATUS_CAPACITY
            }
        }
        CALLS.lock().expect("lock").clear();
        let host = HostExports {
            host_handle: std::ptr::null_mut(),
            require,
            ..fr_wire::vtable::inert_host_exports()
        };
        let seams = WireSeams::new(Outbound::new(host));
        assert_eq!(seams.archived_session_ids(), vec!["s1", "s2"]);
        let calls = CALLS.lock().expect("lock").clone();
        assert_eq!(
            calls,
            vec![(
                workspace::SERVICE_NAME.to_owned(),
                workspace::METHOD_ARCHIVED_SESSION_IDS
            )]
        );
    }
}
