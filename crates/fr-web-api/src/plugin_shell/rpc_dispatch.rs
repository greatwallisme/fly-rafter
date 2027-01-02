// Rust guideline compliant 2027-01-02
//! The aggregate unary RPC dispatch (`webApi#rpc-call`): the gateway hands
//! `{endpoint, args, principal, rpcId}` and the adapter composes the domain
//! dispatchers, carrying the call's correlation id so long-running handlers
//! (the workspace search) can poll the carrier's cancellation registry.

use serde_json::Value;

use super::{ShellState, link_of, max_file_bytes, roster_dispatch, services_for, upload_dispatch};

/// One aggregated unary RPC call (REQ-FR-WEB-RPC-4).
///
/// The `session` namespace (W2-b) composes the existing domain services; an
/// endpoint no adapter owns answers `gateway/invocation-unavailable`
/// truthfully rather than fabricating a value.
pub(super) fn rpc_call(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let document: Value =
        serde_json::from_slice(payload).map_err(|error| format!("rpc-call decode: {error}"))?;
    let endpoint = document
        .get("endpoint")
        .and_then(Value::as_str)
        .ok_or_else(|| "rpc-call payload carries no endpoint".to_owned())?;
    let args = document.get("args").cloned().unwrap_or(Value::Null);
    let rpc_id = document.get("rpcId").and_then(Value::as_str);
    let link = link_of(state)?;
    let max_file_bytes = max_file_bytes(&link);
    let mut services = services_for(&link, max_file_bytes);
    services.rpc_id = rpc_id;
    let call = crate::session::Call {
        endpoint,
        args: &args,
    };
    let result = crate::session::dispatch(&services, Some(&state.receipts), call)
        .or_else(|| {
            crate::aux_rpc::dispatch(
                &services,
                crate::aux_rpc::Call {
                    endpoint,
                    args: &args,
                },
            )
        })
        .or_else(|| crate::settings::dispatch(&services, endpoint, &args))
        .or_else(|| crate::config_batch::dispatch(&services, endpoint, &args))
        .or_else(|| {
            crate::session_status::dispatch(&services, &state.session_status, endpoint, &args)
        })
        .or_else(|| crate::session_auto_resume::dispatch(&services, endpoint, &args))
        .or_else(|| roster_dispatch(&services, endpoint, &args))
        .or_else(|| crate::sidechat::dispatch(&services, endpoint, &args))
        .or_else(|| upload_dispatch(state, &services, endpoint, &args))
        .unwrap_or_else(|| {
            fr_wire::web_rpc::RpcResult::failure(fr_wire::web_rpc::RpcError::at_endpoint(
                fr_wire::web_rpc::CODE_INVOCATION_UNAVAILABLE,
                endpoint,
                "this build exports no such method",
            ))
        });
    serde_json::to_vec(&result).map_err(|error| format!("rpc-call reply encode: {error}"))
}
