use super::HostLink;
use serde_json::Value;
use serde_json::json;

/// The session-query corpus's wire source (the live read, the
/// persisted faces, and the projection relay over one copied vtable;
/// the `WireGoalSeams` judgment shape).
pub(super) struct WireSessionQuery {
    pub(super) link: HostLink,
}

impl std::fmt::Debug for WireSessionQuery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WireSessionQuery").finish_non_exhaustive()
    }
}

impl crate::session_query::QueryWire for WireSessionQuery {
    fn session_read(&self, id: &str) -> Result<Option<crate::session_query::QueryLog>, String> {
        let mut require = |method: u32, payload: &[u8]| {
            self.link.require(
                fr_wire::services::session_persistence::SERVICE_NAME,
                method,
                payload,
            )
        };
        let Some(log) = fr_wire::session_read::read_live_log(id, &mut require)? else {
            return Ok(None);
        };
        if log.header.is_none() {
            // The read face answers nothing for an absent session.
            return Ok(None);
        }
        Ok(Some(crate::session_query::QueryLog {
            header: log.header.unwrap_or(Value::Null),
            inherited_event_count: log.inherited_event_count,
            events: log.events,
        }))
    }

    fn catalog_scan(&self, id: &str) -> Result<Option<crate::session_query::CatalogScan>, String> {
        let bytes = serde_json::to_vec(&json!({
            "id": id,
            "types": ["user/message"],
            "dataFields": { "user/message": ["source"] },
            "includeSurface": true,
        }))
        .map_err(|error| format!("catalog read encode failed: {error}"))?;
        let reply = match self.link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_READ,
            &bytes,
        ) {
            Ok(reply) => reply,
            Err(error) => {
                if error.contains("is not live in this store") {
                    return Ok(None);
                }
                return Err(error);
            }
        };
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("catalog read decode failed: {error}"))?;
        if parsed.get("header").is_none() {
            return Ok(None);
        }
        let sources = parsed
            .get("events")
            .and_then(Value::as_array)
            .map(|events| {
                events
                    .iter()
                    .filter_map(|event| {
                        let seq = event.get("seq").and_then(Value::as_u64)?;
                        let source = event.pointer("/data/source")?.clone();
                        Some((seq, source))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let surface = parsed
            .get("surface")
            .and_then(Value::as_array)
            .map(|nodes| nodes.iter().filter_map(Value::as_u64).collect())
            .unwrap_or_default();
        Ok(Some(crate::session_query::CatalogScan { sources, surface }))
    }

    fn persisted_list(&self) -> Result<Vec<Value>, String> {
        let reply = self.link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_PERSISTED_LIST,
            b"{}",
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("persisted list decode failed: {error}"))?;
        Ok(parsed
            .get("sessions")
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .filter_map(|row| row.get("header").cloned())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default())
    }

    fn persisted_cold_read(
        &self,
        id: &str,
    ) -> Result<Option<crate::session_query::QueryLog>, String> {
        let mut require = |method: u32, payload: &[u8]| {
            self.link.require(
                fr_wire::services::session_persistence::SERVICE_NAME,
                method,
                payload,
            )
        };
        let Some(log) = fr_wire::session_read::read_cold_log(id, &mut require)? else {
            return Ok(None);
        };
        Ok(Some(crate::session_query::QueryLog {
            header: log.header.unwrap_or(Value::Null),
            inherited_event_count: log.inherited_event_count,
            events: log.events,
        }))
    }

    fn projection_state(&self, session: &str, key: &str) -> Result<Option<Value>, String> {
        let bytes = serde_json::to_vec(&json!({ "id": session, "key": key }))
            .map_err(|error| format!("projection encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::session_projections::SERVICE_NAME,
            fr_wire::services::session_projections::METHOD_STATE_OF,
            &bytes,
        )?;
        let parsed: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("projection decode failed: {error}"))?;
        Ok(parsed.get("state").cloned())
    }
}

impl crate::session_search_tools::SessionSearchWire for WireSessionQuery {
    fn capabilities(&self) -> Result<fr_wire::session_search::SessionSearchCapabilities, String> {
        let reply = self.link.require(
            fr_wire::services::session_search::SERVICE_NAME,
            fr_wire::services::session_search::METHOD_CAPABILITIES,
            b"{}",
        )?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("session-search capabilities decode failed: {error}"))
    }

    fn search(
        &self,
        request: &fr_wire::session_search::SessionSearchRequest,
    ) -> Result<fr_wire::session_search::SessionSearchResult, String> {
        let bytes = serde_json::to_vec(request)
            .map_err(|error| format!("session-search request encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::session_search::SERVICE_NAME,
            fr_wire::services::session_search::METHOD_SEARCH,
            &bytes,
        )?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("session-search reply decode failed: {error}"))
    }

    fn search_session(
        &self,
        request: &fr_wire::session_search::SessionSearchWithinRequest,
    ) -> Result<fr_wire::session_search::SessionSearchWithinResult, String> {
        let bytes = serde_json::to_vec(request)
            .map_err(|error| format!("session-search within request encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::session_search::SERVICE_NAME,
            fr_wire::services::session_search::METHOD_SEARCH_SESSION,
            &bytes,
        )?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("session-search within reply decode failed: {error}"))
    }
}

/// The `session_search` registration row (dsh `ctx.tools.register`:
/// the resolved deadline rides the row; the exclusive default holds).
#[must_use]
pub fn session_search_registration() -> Value {
    json!({
        "name": "session_search",
        "description": crate::session_search_v4::SESSION_SEARCH_DESCRIPTION,
        "parameters": crate::schema::session_search_parameters(),
        "output": {
            "schema": { "type": "string" },
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_SESSION_SEARCH_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SESSION_SEARCH_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SESSION_SEARCH_PRESENT_CALL,
        },
        "timeoutMs": json!(crate::session_query_tools::BAKED_SEARCH_TIMEOUT_MS),
    })
}

/// The `session_event_search` registration row (the same shape; the
/// current-session step exclusion rides the body).
#[must_use]
pub fn session_event_search_registration() -> Value {
    json!({
        "name": "session_event_search",
        "description": crate::session_search_v4::SESSION_EVENT_SEARCH_DESCRIPTION,
        "parameters": crate::schema::session_event_search_parameters(),
        "output": {
            "schema": { "type": "string" },
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_SESSION_EVENT_SEARCH_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SESSION_EVENT_SEARCH_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SESSION_EVENT_SEARCH_PRESENT_CALL,
        },
        "timeoutMs": json!(crate::session_query_tools::BAKED_SEARCH_TIMEOUT_MS),
    })
}

/// The `session_trace` registration row (the concurrency-safe read).
#[must_use]
pub fn session_trace_registration() -> Value {
    json!({
        "name": "session_trace",
        "description": crate::catalog_gen::SESSION_TRACE_DESCRIPTION,
        "parameters": crate::schema::session_trace_parameters(),
        "output": {
            "schema": { "type": "string" },
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_SESSION_TRACE_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SESSION_TRACE_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SESSION_TRACE_PRESENT_CALL,
        },
        "isConcurrencySafe": true,
    })
}

/// The `session_event_trace` registration row (the concurrency-safe
/// read).
#[must_use]
pub fn session_event_trace_registration() -> Value {
    json!({
        "name": "session_event_trace",
        "description": crate::catalog_gen::SESSION_EVENT_TRACE_DESCRIPTION,
        "parameters": crate::schema::session_event_trace_parameters(),
        "output": {
            "schema": { "type": "string" },
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_SESSION_EVENT_TRACE_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SESSION_EVENT_TRACE_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SESSION_EVENT_TRACE_PRESENT_CALL,
        },
        "isConcurrencySafe": true,
    })
}

/// The `session_event_read` registration row (the concurrency-safe
/// read).
#[must_use]
pub fn session_event_read_registration() -> Value {
    json!({
        "name": "session_event_read",
        "description": crate::catalog_gen::SESSION_EVENT_READ_DESCRIPTION,
        "parameters": crate::schema::session_event_read_parameters(),
        "output": {
            "schema": { "type": "string" },
            "render": {
                "service": crate::service::SERVICE_NAME,
                "method": crate::service::METHOD_SESSION_EVENT_READ_RENDER,
            },
        },
        "execute": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SESSION_EVENT_READ_EXECUTE,
        },
        "presentCall": {
            "service": crate::service::SERVICE_NAME,
            "method": crate::service::METHOD_SESSION_EVENT_READ_PRESENT_CALL,
        },
        "isConcurrencySafe": true,
    })
}
