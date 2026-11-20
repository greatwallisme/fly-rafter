// Rust guideline compliant 2026-11-07
//! The plugin's outbound face: the copied `HostExports` require seam
//! (the fr-subagent `Outbound` judgment) and the wire-vocabulary error
//! locator.
//!
//! Every require is the synchronous dynamic-channel call the kernel
//! documents: callable from any plugin-owned thread until this
//! activation's teardown returns. The error carrier locates the
//! `{"error": <text>}` body the fr-approval spelling established.

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_OK};

/// The initial out buffer (the `fr_wire::outbound` table's value,
/// carried locally per this crate's wire-constant discipline).
const INITIAL_REPLY_CAPACITY: usize = 256 * 1024;

/// The host protocol's documented 16 MiB out-buffer ceiling (this crate has
/// no `fr-wire` dependency, so the value is restated with the same bound).
const MAX_REPLY_CAPACITY: usize = 16 * 1024 * 1024;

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
        // The initial buffer is sized for the known-large replies (the
        // tool list rides ~58 KiB today): every `STATUS_CAPACITY`
        // doubling re-invokes the callee, so a small start multiplies
        // the callee's work, not just the transport.
        // The initial buffer mirrors `fr_wire::outbound`'s table (this
        // crate keeps its own wire constants per the minimal-deps
        // judgment): sized for the known-large replies (the tool list
        // rides ~58 KiB) so the first attempt fits and the callee does
        // not re-run on every `STATUS_CAPACITY` doubling.
        let mut buffer = vec![0_u8; INITIAL_REPLY_CAPACITY];
        loop {
            let mut written: usize = 0;
            // SAFETY: the copied vtable is live for the activation; the
            // call runs on a plugin-owned thread with an empty foreign
            // stack (no reentrancy).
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

    /// Publishes one fire-and-forget host event.
    pub fn emit(&self, event: &str, payload: &[u8]) {
        // SAFETY: the copied vtable is live for the activation; both
        // byte strings are read-only for the call's duration.
        unsafe {
            let _ = (self.0.emit)(
                self.0.host_handle,
                event.as_ptr(),
                event.len(),
                payload.as_ptr(),
                payload.len(),
            );
        }
    }

    /// Grants one committed target activation access to this plugin's
    /// `ptc` service (the D31 registration primitive; the fr-subagent
    /// judgment: the descriptor's inject list is the capability basis,
    /// and the consumers' static declarations would close registration
    /// cycles).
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

    /// One JSON require with the error body located.
    ///
    /// # Errors
    ///
    /// The located service refusal or a decode failure of either
    /// direction.
    pub fn require_json(
        &self,
        service: &str,
        method: u32,
        body: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let bytes =
            serde_json::to_vec(body).map_err(|error| format!("request encode failed: {error}"))?;
        let reply = self
            .require(service, method, &bytes)
            .map_err(|(_, detail)| Self::message_of(&detail))?;
        serde_json::from_slice(&reply).map_err(|error| format!("reply decode failed: {error}"))
    }

    /// The refusal detail's message body (the fr-approval carrier).
    #[must_use]
    pub fn message_of(detail: &str) -> String {
        let start = detail.find("{\"error\":").unwrap_or(0);
        serde_json::from_str::<serde_json::Value>(&detail[start..])
            .ok()
            .and_then(|parsed| {
                parsed
                    .get("error")
                    .and_then(serde_json::Value::as_str)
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
