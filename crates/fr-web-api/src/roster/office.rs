// Rust guideline compliant 2026-11-26
//! The `officeToPdf` roster face (appendix v3 §8.5 row 11; the dsh
//! office-to-pdf `@Remote render`/`getGeneration` over the fr-office
//! domain).
//!
//! The converter face forwards verbatim; the converter-absent
//! structured unavailability is the domain's own reply-body failure
//! envelope (the fail-closed ruling), so this adapter is the pure
//! transport seam (the schedule judgment) and never fabricates bytes.

use fr_wire::services::office_to_pdf as wire;
use serde_json::{Value, json};

use fr_wire::web_rpc::{RpcError, RpcResult};

use crate::services::Services;

/// Dispatches one `officeToPdf/*` call, answering `Some` when this
/// namespace owns it and `None` otherwise.
#[must_use]
pub fn office_dispatch(services: &dyn Services, method: &str, args: &Value) -> Option<RpcResult> {
    match method {
        "render" => {
            for field in ["workspaceFileScope", "path", "priority"] {
                if args.get(field).is_none() {
                    return Some(crate::session::bad_request(format!(
                        "officeToPdf.render requires the {field} field"
                    )));
                }
            }
            Some(call(services, wire::METHOD_RENDER, args))
        }
        "getGeneration" => Some(call(services, wire::METHOD_GET_GENERATION, &json!({}))),
        _ => None,
    }
}

/// Calls one office face and maps only the transport refusal.
fn call(services: &dyn Services, wire_method: u32, args: &Value) -> RpcResult {
    match services.call(wire::SERVICE_NAME, wire_method, args) {
        Ok(reply) => RpcResult::value(reply),
        Err(error) => RpcResult::failure(RpcError::new(
            fr_wire::web_rpc::CODE_INTERNAL,
            error,
            json!({}),
        )),
    }
}
