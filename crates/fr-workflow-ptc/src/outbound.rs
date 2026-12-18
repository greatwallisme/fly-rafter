// Rust guideline compliant 2026-12-18
//! The copied host-vtable require seam (the fr-webhook/fr-ptc judgment).

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_OK};
use serde_json::Value;

/// The copied vtable wrapper (per-activation lifetime).
#[derive(Debug, Clone, Copy)]
pub struct Outbound {
    host: HostExports,
}

impl Outbound {
    /// Wraps the vtable copied at `setup`.
    #[must_use]
    pub const fn new(host: HostExports) -> Self {
        Self { host }
    }

    /// Performs one synchronous cross-plugin service call.
    ///
    /// # Errors
    ///
    /// The located service error message or the transport failure text.
    pub fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let mut cap = fr_wire::outbound::INITIAL_REPLY_CAPACITY;
        loop {
            let mut buf = vec![0_u8; cap];
            let mut len = 0_usize;
            // SAFETY: the copied vtable is live until this activation's
            // teardown returns; buffers are caller-owned.
            let status = unsafe {
                (self.host.require)(
                    self.host.host_handle,
                    service.as_ptr(),
                    service.len(),
                    method,
                    payload.as_ptr(),
                    payload.len(),
                    buf.as_mut_ptr(),
                    buf.len(),
                    &raw mut len,
                )
            };
            if status == STATUS_CAPACITY {
                if cap >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                    return Err("reply exceeds the size ceiling".to_owned());
                }
                cap = cap.saturating_mul(2);
                continue;
            }
            buf.truncate(len);
            if status == STATUS_OK {
                return Ok(buf);
            }
            return Err(error_message(&String::from_utf8_lossy(&buf)));
        }
    }

    /// One JSON require with the reply decoded.
    ///
    /// # Errors
    ///
    /// The located service error or a JSON decode failure.
    pub fn require_json(
        &self,
        service: &str,
        method: u32,
        payload: &Value,
    ) -> Result<Value, String> {
        let bytes = serde_json::to_vec(payload)
            .map_err(|error| format!("request encode failed: {error}"))?;
        let reply = self.require(service, method, &bytes)?;
        serde_json::from_slice(&reply).map_err(|error| format!("reply decode failed: {error}"))
    }

    /// Grants one committed target activation access to this plugin's
    /// provided service (the D31 registration primitive).
    ///
    /// # Errors
    ///
    /// The host status when the target is uncommitted or the grant fails.
    pub fn grant(&self, target_service: &str, granted_service: &str) -> Result<(), String> {
        // SAFETY: the copied vtable is live until this activation's
        // teardown returns; both names are read-only byte strings.
        let status = unsafe {
            (self.host.grant)(
                self.host.host_handle,
                target_service.as_ptr(),
                target_service.len(),
                granted_service.as_ptr(),
                granted_service.len(),
            )
        };
        if status == dougong_abi::STATUS_OK {
            Ok(())
        } else {
            Err(format!(
                "grant {granted_service} to {target_service} failed with host status {status}"
            ))
        }
    }

    /// Publishes one fire-and-forget kernel event.
    pub fn emit(&self, event: &str, payload: &Value) {
        let bytes = serde_json::to_vec(payload).unwrap_or_default();
        // SAFETY: the copied vtable is live until this activation's
        // teardown returns; both byte strings are read-only.
        unsafe {
            let _ = (self.host.emit)(
                self.host.host_handle,
                event.as_ptr(),
                event.len(),
                bytes.as_ptr(),
                bytes.len(),
            );
        }
    }
}

/// Extracts the error message from a service failure body.
fn error_message(raw: &str) -> String {
    if let Ok(doc) = serde_json::from_str::<Value>(raw) {
        if let Some(message) = doc.get("error").and_then(Value::as_str) {
            return message.to_owned();
        }
        if let Some(message) = doc
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
        {
            return message.to_owned();
        }
    }
    fr_wire::outbound::error_message(raw)
}

// SAFETY: the ABI v3 vtable contract allows require/emit from any plugin
// thread, concurrently; the copy stays valid until this activation's
// teardown returns.
unsafe impl Send for Outbound {}
// SAFETY: same vtable contract as the Send impl.
unsafe impl Sync for Outbound {}
