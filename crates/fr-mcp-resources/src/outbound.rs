// Rust guideline compliant 2026-11-07
//! The hub's outbound faces: the copied `HostExports` require+dispatch
//! seam plus the two consumed services' wire clients (the tools
//! register/unregister face and the system-prompt section face).

use dougong_abi::{HostExports, MODE_WATERFALL, STATUS_CAPACITY, STATUS_OK};
use fr_wire::services::{system_prompt, tools};
use serde_json::Value;

use crate::wire;

/// The copied vtable wrapper (per-activation lifetime: callable until
/// `teardown` returns; the dispatcher thread holds one copy and is
/// joined before `teardown` returns, the documented window).
#[derive(Debug, Clone, Copy)]
pub struct Outbound(HostExports);

impl Outbound {
    /// Wraps the vtable copied at `setup`.
    #[must_use]
    pub const fn new(host: HostExports) -> Self {
        Self(host)
    }

    /// Performs one synchronous cross-plugin service call with the
    /// caller-owned growable buffer protocol (the host's documented
    /// 16 MiB ceiling; a `STATUS_CAPACITY` at that size is a protocol
    /// failure).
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
            // call runs with an empty foreign stack on this thread (no
            // reentrancy into the caller instance).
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
                    if buffer.len() >= MAX_REPLY_CAPACITY {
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

    /// Grants `target`'s committed activation the right to require
    /// `granted` (D31; the fr-approval `HostLink::grant` twin).
    ///
    /// # Errors
    ///
    /// The host refusal status (the target must be committed — the hub's
    /// descriptor injects both consumers, so its activation runs only
    /// after they commit).
    pub fn grant(&self, target: &str, granted: &str) -> Result<(), String> {
        // SAFETY: the copied vtable is live until this activation's
        // teardown returns; both name buffers live for the call.
        let status = unsafe {
            (self.0.grant)(
                self.0.host_handle,
                target.as_ptr(),
                target.len(),
                granted.as_ptr(),
                granted.len(),
            )
        };
        if status == STATUS_OK {
            Ok(())
        } else {
            Err(format!(
                "grant {granted} to {target} failed with host status {status}"
            ))
        }
    }

    /// Runs one waterfall bus dispatch and returns the settled chain
    /// value (the resource-request routing carrier; only the dispatcher
    /// thread calls this, satisfying the plugin-owned-thread rule).
    ///
    /// # Errors
    ///
    /// The host refusal status and its JSON detail document.
    pub fn dispatch_waterfall(
        &self,
        event: &str,
        payload: &[u8],
    ) -> Result<Vec<u8>, (i32, String)> {
        let mut buffer = vec![0_u8; fr_wire::outbound::INITIAL_REPLY_CAPACITY];
        loop {
            let mut written: usize = 0;
            // SAFETY: same vtable lifetime as `require`; the caller is
            // the plugin-owned dispatcher thread (no foreign frame).
            let status = unsafe {
                (self.0.dispatch)(
                    self.0.host_handle,
                    event.as_ptr(),
                    event.len(),
                    MODE_WATERFALL,
                    payload.as_ptr(),
                    payload.len(),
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
                    if buffer.len() >= MAX_REPLY_CAPACITY {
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

    /// The refusal detail's message body (the fr-approval carrier
    /// spelling: the `{"error": <text>}` document inside the detail).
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

// SAFETY: the ABI vtable contract allows require/dispatch from any
// plugin thread, concurrently; the copy stays valid until this
// activation's `teardown` returns, and the wrapper carries no other
// state (the fr-approval `HostLink` twin judgment).
unsafe impl Send for Outbound {}

// SAFETY: same contract: sharing one copy only issues concurrent vtable
// calls, which the same contract explicitly allows.
unsafe impl Sync for Outbound {}

/// The host protocol's documented out-buffer ceiling.
const MAX_REPLY_CAPACITY: usize = 16 * 1024 * 1024;

/// Registers one resource tool over the fr-tools wire register face.
///
/// # Errors
///
/// The transport or registry refusal (the reply carries no id).
pub fn register_tool(outbound: &Outbound, registration: &Value) -> Result<(), String> {
    let body = serde_json::to_vec(registration)
        .map_err(|error| format!("tool registration encode failed: {error}"))?;
    let reply = outbound
        .require(tools::SERVICE_NAME, tools::METHOD_REGISTER, &body)
        .map_err(|(_, detail)| Outbound::message_of(&detail))?;
    let parsed: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("tool registration reply decode failed: {error}"))?;
    if parsed.get("id").is_some() {
        Ok(())
    } else {
        Err("tool registration reply carries no id".to_owned())
    }
}

/// Grants one committed target activation the right to require this
/// artifact's service (the D31 lane; setup-time, fail-closed).
///
/// # Errors
///
/// The host refusal text.
pub fn grant(outbound: &Outbound, target: &str, granted: &str) -> Result<(), String> {
    outbound.grant(target, granted)
}

/// Detaches one resource tool by name (idempotent; the dsh disposer
/// semantics over the wire unregister face).
///
/// # Errors
///
/// The transport refusal.
pub fn unregister_tool(outbound: &Outbound, name: &str) -> Result<(), String> {
    let body = serde_json::to_vec(&serde_json::json!({ "id": name }))
        .map_err(|error| format!("tool unregister encode failed: {error}"))?;
    outbound
        .require(tools::SERVICE_NAME, tools::METHOD_UNREGISTER, &body)
        .map(|_| ())
        .map_err(|(_, detail)| Outbound::message_of(&detail))
}

/// Registers the `mcp-resource-servers` prompt section (the endpoint
/// text provider answers per assembly).
///
/// # Errors
///
/// The transport or registry refusal.
pub fn register_section(outbound: &Outbound) -> Result<(), String> {
    let body = serde_json::to_vec(&wire::section_registration())
        .map_err(|error| format!("section registration encode failed: {error}"))?;
    outbound
        .require(
            system_prompt::SERVICE_NAME,
            system_prompt::METHOD_REGISTER_SECTION,
            &body,
        )
        .map(|_| ())
        .map_err(|(_, detail)| Outbound::message_of(&detail))
}

/// Removes the `mcp-resource-servers` prompt section (teardown and
/// fail-closed activation unwinding).
///
/// # Errors
///
/// The transport refusal.
pub fn unregister_section(outbound: &Outbound) -> Result<(), String> {
    let body = serde_json::to_vec(&serde_json::json!({
        "kind": "section",
        "name": "mcp-resource-servers",
    }))
    .map_err(|error| format!("section unregister encode failed: {error}"))?;
    outbound
        .require(
            system_prompt::SERVICE_NAME,
            system_prompt::METHOD_UNREGISTER,
            &body,
        )
        .map(|_| ())
        .map_err(|(_, detail)| Outbound::message_of(&detail))
}
