// Rust guideline compliant 2027-01-02
//! The `webServer` control face: route registration, route-table snapshot,
//! info/stop, index render and the per-RPC call-cancellation probe (the
//! carrier's `/api/rpc-cancel` registry read).

use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    METHOD_ADD_CONTRIBUTOR, METHOD_ADD_TAP, METHOD_CLAIM_FALLBACK, METHOD_REGISTER_ROUTE,
    METHOD_REGISTER_UPGRADE, METHOD_RELEASE_FALLBACK, METHOD_RENDER_INDEX, METHOD_UNREGISTER_ROUTE,
    PLUGIN_NAME, ShellState, VtableCaller,
};
use crate::routes::{
    BodyMode, Endpoint, IndexTap, InjectionContributor, Route, RouteKind, UpgradeRoute,
};

/// One route registration payload.
#[derive(Debug, Deserialize)]
struct RouteRequest {
    kind: String,
    path: String,
    handler: Endpoint,
    /// The `buffered`/`streaming` body-mode declaration (defaults to
    /// `buffered`, appendix v3 §4.4).
    #[serde(default, rename = "bodyMode")]
    body_mode: Option<String>,
    /// Optional per-route raw body byte ceiling (fr-own extension for
    /// buffered handlers that own a configured cap).
    #[serde(default, rename = "maxBodyBytes")]
    max_body_bytes: Option<u64>,
}

impl RouteRequest {
    /// The declared body mode, or the `buffered` default.
    fn body_mode(&self) -> Result<BodyMode, String> {
        match self.body_mode.as_deref() {
            None | Some("buffered") => Ok(BodyMode::Buffered),
            Some("streaming") => Ok(BodyMode::Streaming),
            Some(other) => Err(format!("unknown body-mode {other:?} (buffered|streaming)")),
        }
    }

    fn max_body_bytes(&self) -> Result<Option<usize>, String> {
        match self.max_body_bytes {
            None => Ok(None),
            Some(0) => Err("route maxBodyBytes must be a positive integer".to_owned()),
            Some(value) => usize::try_from(value)
                .map(Some)
                .map_err(|_error| "route maxBodyBytes exceeds the platform limit".to_owned()),
        }
    }
}

/// One route removal payload (`unregister-route`).
#[derive(Debug, Deserialize)]
struct RouteRemoval {
    kind: String,
    path: String,
}

/// One upgrade registration payload.
#[derive(Debug, Deserialize)]
struct UpgradeRequest {
    path: String,
    handler: Endpoint,
}

pub(super) fn parse_kind(kind: &str) -> Result<RouteKind, String> {
    match kind {
        "exact" => Ok(RouteKind::Exact),
        "prefix" => Ok(RouteKind::Prefix),
        other => Err(format!("unknown route kind {other:?} (exact|prefix)")),
    }
}

pub(super) fn decode<T: serde::de::DeserializeOwned>(payload: &[u8]) -> Result<T, String> {
    serde_json::from_slice(payload).map_err(|error| format!("payload decode: {error}"))
}

pub(super) fn info(state: &ShellState) -> Result<Vec<u8>, String> {
    let slot = state.slot();
    let listener = slot
        .listener
        .as_ref()
        .ok_or("fr-web info: no listener is bound")?;
    let reply = json!({
        "port": listener.port(),
        "protocol": listener.protocol(),
        "origin": listener.origin().ok(),
    });
    drop(slot);
    serde_json::to_vec(&reply).map_err(|error| format!("info reply encode: {error}"))
}

/// The read-only route-table snapshot (`{exact, prefixes, upgrades}`): the W2-a
/// assembly probe reads it to prove the gateway's `/api` prefix seat landed on
/// the live table without shadowing any exact route.
pub(super) fn route_snapshot(state: &ShellState) -> Result<Vec<u8>, String> {
    let snapshot = state.tables()?.snapshot();
    serde_json::to_vec(&json!({
        "exact": snapshot.exact_paths(),
        "prefixes": snapshot.prefix_paths(),
        "upgrades": snapshot.upgrade_paths(),
    }))
    .map_err(|error| format!("route snapshot reply encode: {error}"))
}

/// Answers `{cancelled: bool}` for one `rpcId` from the bound listener's
/// call-cancellation registry (an absent listener answers `false`).
pub(super) fn call_cancelled(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: Value = decode(payload)?;
    let rpc_id = document
        .get("rpcId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let cancelled = !rpc_id.is_empty() && state.cancelled.is_cancelled(rpc_id);
    serde_json::to_vec(&json!({ "cancelled": cancelled }))
        .map_err(|error| format!("call-cancelled reply encode: {error}"))
}

pub(super) fn stop(state: &ShellState) -> Result<Vec<u8>, String> {
    {
        // Dropping the listener stops the accept loop and joins its threads
        // (the ABI v3 thread discipline) before the next bind.
        let mut slot = state.slot();
        slot.listener = None;
        slot.tables = None;
    }
    serde_json::to_vec(&json!({ "stopped": true }))
        .map_err(|error| format!("stop reply encode: {error}"))
}

/// The registration faces (routes, upgrade, fallback, contributors, taps,
/// render).
pub(super) fn registration(
    state: &ShellState,
    method: u32,
    payload: &[u8],
) -> Result<Vec<u8>, String> {
    match method {
        METHOD_REGISTER_ROUTE => {
            let request: RouteRequest = decode(payload)?;
            let kind = parse_kind(&request.kind)?;
            let body_mode = request.body_mode()?;
            let max_body_bytes = request.max_body_bytes()?;
            state
                .tables()?
                .register(Route {
                    kind,
                    path: request.path,
                    handler: request.handler,
                    body_mode,
                    max_body_bytes,
                })
                .map_err(|error| error.message().to_owned())?;
            encode_ok("registered")
        }
        METHOD_REGISTER_UPGRADE => {
            let request: UpgradeRequest = decode(payload)?;
            state
                .tables()?
                .register_upgrade(UpgradeRoute {
                    path: request.path,
                    handler: request.handler,
                })
                .map_err(|error| error.message().to_owned())?;
            encode_ok("registered")
        }
        METHOD_CLAIM_FALLBACK => {
            let handler: Endpoint = decode(payload)?;
            state
                .tables()?
                .claim_fallback(handler)
                .map_err(|error| error.message().to_owned())?;
            encode_ok("claimed")
        }
        METHOD_RELEASE_FALLBACK => {
            state.tables()?.release_fallback();
            encode_ok("released")
        }
        METHOD_ADD_CONTRIBUTOR => {
            let rows: Endpoint = decode(payload)?;
            state
                .tables()?
                .add_contributor(InjectionContributor { rows });
            encode_ok("added")
        }
        METHOD_ADD_TAP => {
            let transform: Endpoint = decode(payload)?;
            state.tables()?.add_tap(IndexTap { transform });
            encode_ok("added")
        }
        METHOD_RENDER_INDEX => render(state, payload),
        METHOD_UNREGISTER_ROUTE => {
            let request: RouteRemoval = decode(payload)?;
            let kind = parse_kind(&request.kind)?;
            state.tables()?.unregister(kind, &request.path);
            encode_ok("unregistered")
        }
        other => Err(format!("unknown {PLUGIN_NAME} registration method {other}")),
    }
}

pub(super) fn encode_ok(field: &str) -> Result<Vec<u8>, String> {
    serde_json::to_vec(&json!({ field: true }))
        .map_err(|error| format!("registration reply encode: {error}"))
}

pub(super) fn render(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let mut rendered: String = decode(payload)?;
    let host = state.host.ok_or("fr-web render: no host vtable copied")?;
    let caller = VtableCaller {
        host: fr_host_link::HostLink::new(host),
    };
    let snapshot = state.tables()?.snapshot();
    for contributor in snapshot.contributors() {
        let rows = crate::endpoints::call_rows(&caller, &contributor.rows)?;
        rendered = crate::index_inject::render_index_injections(&rendered, &rows);
    }
    for tap in snapshot.taps() {
        rendered = crate::endpoints::call_tap(&caller, &tap.transform, &rendered)?;
    }
    serde_json::to_vec(&json!({ "html": rendered }))
        .map_err(|error| format!("render reply encode: {error}"))
}
