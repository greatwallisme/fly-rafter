// Rust guideline compliant 2026-11-23
//! The copied-vtable host link: the growable `require` loop and the one-time
//! `grant` (appendix v3 §9.1; the `fr-web-connection` precedent).
//!
//! The link is the artifact's only path to other plugins: it `require`s the
//! `fs`/`attachments`/`session-persistence` reads the exact routes consume, and
//! it `grant`s the `webServer` face its own `webApi` service so `fr-web` may
//! call the handlers back (the W1-b lazy-wiring pattern; a domain adapter never
//! holds a static `webServer` edge).

use dougong_abi::{STATUS_CAPACITY, STATUS_OK};

/// The host link the shell keeps (the copied vtable).
#[derive(Debug, Clone, Copy)]
pub struct WireLink {
    exports: dougong_abi::HostExports,
}

// SAFETY: the ABI vtable contract allows `require`/`grant` from any plugin
// thread, concurrently, with host-side panic containment; the copy stays valid
// until this activation's `teardown` returns (the `fr-web` VtableCaller
// precedent).
unsafe impl Send for WireLink {}
// SAFETY: sharing one copy across threads only issues concurrent vtable calls,
// which the same contract explicitly allows.
unsafe impl Sync for WireLink {}

impl WireLink {
    /// Wraps a copied vtable.
    #[must_use]
    pub const fn new(exports: dougong_abi::HostExports) -> Self {
        Self { exports }
    }
    /// Grants one provided service to a committed target activation.
    ///
    /// # Errors
    ///
    /// A non-OK host status is the failure (`grant_not_owned`, an uncommitted
    /// target, or a transport failure).
    pub fn grant(&self, target: &str, granted: &str) -> Result<(), String> {
        // SAFETY: the copied vtable is live until `teardown`; both names are
        // read-only for the call.
        let status = unsafe {
            (self.exports.grant)(
                self.exports.host_handle,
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

    /// Publishes one bus event over the copied vtable (enqueue-and-return).
    ///
    /// # Errors
    ///
    /// A non-OK host status is the kernel's refusal (a malformed payload or an
    /// over-budget emission), never a delivery outcome.
    pub fn emit(&self, event: &str, payload: &[u8]) -> Result<(), String> {
        // SAFETY: the copied vtable is live until `teardown`; both byte ranges
        // are caller-owned and readable for their stated lengths.
        let status = unsafe {
            (self.exports.emit)(
                self.exports.host_handle,
                event.as_ptr(),
                event.len(),
                payload.as_ptr(),
                payload.len(),
            )
        };
        if status == STATUS_OK {
            Ok(())
        } else {
            Err(format!("emit {event} failed with host status {status}"))
        }
    }

    /// One `require` into the growable reply loop.
    ///
    /// # Errors
    ///
    /// The endpoint failure text (a refused or failing service).
    pub fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let mut cap = fr_wire::outbound::INITIAL_REPLY_CAPACITY;
        loop {
            let mut buffer = vec![0_u8; cap];
            let mut len = 0_usize;
            // SAFETY: caller-owned buffers per the export-table contract.
            let status = unsafe {
                (self.exports.require)(
                    self.exports.host_handle,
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
}
