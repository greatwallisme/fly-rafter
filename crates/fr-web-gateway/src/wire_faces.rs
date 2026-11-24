// Rust guideline compliant 2026-11-23
//! The production faces behind the `/api` RPC seat (REQ-FR-WEB-RPC-4/5).
//!
//! The aggregate adapter caller, the resource reader, and the access decider all
//! ride the one copied host vtable. Each face answers a two-level result like the
//! adapter's `Services`: an outer `Err` is a transport failure
//! (`gateway/service-unavailable`), an inner value is the domain answer.
//!
//! The gateway never holds state of its own here; the `remoteAccess` policy
//! registry and the `webApi` aggregate both live in their own artifacts (a
//! private copy would never see a registered policy).

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_OK};
use serde_json::{Value, json};

use fr_wire::access::{DecideRequest, PolicyDecision, Principal, ResourceSource};
use fr_wire::services::{remote_access, web_api};
use fr_wire::web_rpc::{RpcError, RpcResult};

use crate::resource_reader::ReaderRef;
use crate::rpc::{ResourceReader, RpcCaller};

use crate::access::Decider;

/// The gateway's one `require` loop over the copied vtable (the growable-reply
/// pattern every artifact shares).
///
/// # Errors
///
/// The endpoint failure text (a refused or failing service).
pub fn require(
    host: &HostExports,
    service: &str,
    method: u32,
    payload: &[u8],
) -> Result<Vec<u8>, String> {
    let mut cap = fr_wire::outbound::INITIAL_REPLY_CAPACITY;
    loop {
        let mut buffer = vec![0_u8; cap];
        let mut len = 0_usize;
        // SAFETY: caller-owned buffers per the export-table contract.
        let status = unsafe {
            (host.require)(
                host.host_handle,
                service.as_ptr(),
                service.len(),
                method,
                payload.as_ptr(),
                payload.len(),
                buffer.as_mut_ptr(),
                buffer.len(),
                &raw mut len,
            )
        };
        if status == STATUS_CAPACITY {
            if cap >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                return Err(format!(
                    "{service}#{method} reply exceeds the {} byte ceiling",
                    fr_wire::outbound::MAX_REPLY_CAPACITY
                ));
            }
            cap = cap.saturating_mul(2);
            continue;
        }
        buffer.truncate(len);
        if status == STATUS_OK {
            return Ok(buffer);
        }
        return Err(String::from_utf8_lossy(&buffer).into_owned());
    }
}

/// Publishes one bus event over the copied vtable (enqueue-and-return; a
/// non-OK status is the kernel's refusal, never a delivery outcome).
///
/// The gateway uses it only for the fr-additive `EVENT_WATERFALL_SETTLED`
/// notification an answerer bridge listens for; it never emits a forwarded
/// Remote event (those flow up from the source, not down from the gateway).
#[must_use]
pub fn emit(host: &HostExports, event: &str, payload: &[u8]) -> i32 {
    // SAFETY: the copied vtable is live until this activation's `teardown`
    // returns; both byte ranges are caller-owned and readable for their stated
    // lengths per the export-table contract.
    unsafe {
        (host.emit)(
            host.host_handle,
            event.as_ptr(),
            event.len(),
            payload.as_ptr(),
            payload.len(),
        )
    }
}

/// One copied host vtable (the `require` call face).
///
/// The ABI vtable contract allows `require` from any plugin thread,
/// concurrently, with host-side panic containment; the copy stays valid until
/// this activation's `teardown` returns (the `fr-web-api` `WireLink`
/// precedent).
#[derive(Clone, Copy)]
pub struct Vtable(pub HostExports);

impl std::fmt::Debug for Vtable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Vtable").finish_non_exhaustive()
    }
}

// SAFETY: each face issues only vtable calls, which the same contract allows
// from any plugin thread.
unsafe impl Send for Vtable {}
// SAFETY: same reasoning as `Send`; entries synchronize per activation.
unsafe impl Sync for Vtable {}

/// The aggregate adapter caller (`webApi#rpc-call`).
#[derive(Debug, Clone, Copy)]
pub struct WireRpcCaller {
    /// The copied vtable.
    pub host: Vtable,
}

impl RpcCaller for WireRpcCaller {
    fn call(
        &self,
        endpoint: &str,
        args: &Value,
        principal: &Principal,
        rpc_id: &str,
    ) -> Result<RpcResult, RpcError> {
        let payload = json!({
            "endpoint": endpoint,
            "args": args,
            "principal": principal,
            "rpcId": rpc_id,
        });
        let bytes = serde_json::to_vec(&payload).map_err(|error| {
            RpcError::plain(
                fr_wire::web_rpc::CODE_INTERNAL,
                format!("dispatch request encode: {error}"),
            )
        })?;
        let reply = require(
            &self.host.0,
            web_api::SERVICE_NAME,
            web_api::METHOD_RPC_CALL,
            &bytes,
        )
        .map_err(|error| {
            RpcError::at_endpoint(
                fr_wire::web_rpc::CODE_SERVICE_UNAVAILABLE,
                endpoint,
                format!("the aggregate adapter is unavailable: {error}"),
            )
        })?;
        serde_json::from_slice::<RpcResult>(&reply).map_err(|error| {
            RpcError::at_endpoint(
                fr_wire::web_rpc::CODE_INTERNAL,
                endpoint,
                format!("the aggregate adapter replied a malformed document: {error}"),
            )
        })
    }
}

/// The resource reader the seat consults for a descriptor's `resources`.
#[derive(Debug, Clone, Copy)]
pub struct WireResourceReader {
    /// The copied vtable.
    pub host: Vtable,
}

impl ResourceReader for WireResourceReader {
    fn read(&self, reader: &ReaderRef, args: &[Value]) -> Result<ResourceSource, String> {
        let payload = json!({ "args": args }).to_string();
        let reply = require(
            &self.host.0,
            &reader.service,
            reader.method,
            payload.as_bytes(),
        )?;
        let document: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("reader reply is not JSON: {error}"))?;
        let Some(resources) = document.get("resources").and_then(Value::as_array) else {
            return Ok(ResourceSource::Invalid);
        };
        let ids: Vec<String> = resources
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        Ok(if ids.is_empty() {
            ResourceSource::Invalid
        } else {
            ResourceSource::Ids(ids)
        })
    }
}

/// The access decider over the `remoteAccess#decide` endpoint.
#[derive(Debug, Clone, Copy)]
pub struct WireDecider {
    /// The copied vtable.
    pub host: Vtable,
}

impl Decider for WireDecider {
    fn decide(&self, request: &DecideRequest) -> Result<PolicyDecision, String> {
        let payload = serde_json::to_vec(request)
            .map_err(|error| format!("decide request encode: {error}"))?;
        let reply = require(
            &self.host.0,
            remote_access::SERVICE_NAME,
            remote_access::METHOD_DECIDE,
            &payload,
        )?;
        let document: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("decide reply is not JSON: {error}"))?;
        // The mechanism answers `{allow:true}` or `{deny:true, reason}`.
        if document.get("allow").and_then(Value::as_bool) == Some(true) {
            return Ok(PolicyDecision::allow());
        }
        let reason = document
            .get("reason")
            .and_then(Value::as_str)
            .map_or_else(|| "denied".to_owned(), str::to_owned);
        Ok(PolicyDecision::deny(reason))
    }
}

#[cfg(test)]
mod tests {
    use super::{Vtable, WireDecider, WireRpcCaller};
    use crate::access::Decider;
    use crate::rpc::RpcCaller;
    use fr_wire::access::{DecideRequest, Principal, Resource};
    use fr_wire::vtable::inert_host_exports;
    use serde_json::json;

    #[test]
    fn a_failed_require_maps_to_service_unavailable() {
        // The inert vtable answers STATUS_FAILED without touching buffers, so a
        // caller with no wiring must fail-closed rather than fabricate a value.
        let caller = WireRpcCaller {
            host: Vtable(inert_host_exports()),
        };
        let error = caller
            .call("session/list", &json!({}), &Principal::owner(), "r1")
            .expect_err("unwired caller fails");
        assert_eq!(error.code, "gateway/service-unavailable");
    }

    #[test]
    fn a_failed_decider_fails_closed() {
        let decider = WireDecider {
            host: Vtable(inert_host_exports()),
        };
        let request = DecideRequest {
            principal: Principal::owner(),
            action: "session/list".to_owned(),
            resources: vec![Resource::global()],
            args: None,
        };
        decider.decide(&request).unwrap_err();
    }
}
