use dougong_abi::HostExports;
use dougong_abi::STATUS_FAILED;
use dougong_abi::STATUS_OK;

/// One copied host vtable with the require+grant arms (the approval
/// `HostLink` judgment shape widened by the v4 grant entry).
#[derive(Clone, Copy)]
pub struct HostLink {
    pub(super) host: HostExports,
}

impl std::fmt::Debug for HostLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostLink").finish_non_exhaustive()
    }
}

// SAFETY: the copied vtable's raw host handle is opaque to this plugin
// and the export-table contract serializes host calls per activation;
// the approval/session shell judgments carry the same declaration.
unsafe impl Send for HostLink {}

// SAFETY: see `Send` — every require goes through the same serialized
// host entry point.
unsafe impl Sync for HostLink {}

impl HostLink {
    /// Copies one vtable.
    #[must_use]
    pub(crate) const fn new(host: HostExports) -> Self {
        Self { host }
    }

    /// Performs one synchronous cross-plugin call (growable buffer
    /// protocol).
    pub(crate) fn require(
        &self,
        service: &str,
        method: u32,
        payload: &[u8],
    ) -> Result<Vec<u8>, String> {
        match self.require_status(service, method, payload) {
            Ok(reply) => Ok(reply),
            Err((status, buf)) => Err(format!(
                "require {service}.{method} failed with host status {status}: {}",
                String::from_utf8_lossy(&buf)
            )),
        }
    }

    /// Calls one service method and preserves the host status and raw error
    /// body (the structured-code carrier for the remote fs backend).
    pub(crate) fn require_status(
        &self,
        service: &str,
        method: u32,
        payload: &[u8],
    ) -> Result<Vec<u8>, (i32, Vec<u8>)> {
        let mut cap = fr_wire::outbound::INITIAL_REPLY_CAPACITY;
        loop {
            let mut buf = vec![0_u8; cap];
            let mut len = 0_usize;
            // SAFETY: buffers are caller-owned per the export-table contract.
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
            if status == dougong_abi::STATUS_CAPACITY {
                if cap >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                    return Err((STATUS_FAILED, b"reply exceeds the size ceiling".to_vec()));
                }
                cap = cap.saturating_mul(2);
                continue;
            }
            buf.truncate(len);
            if status == STATUS_OK {
                return Ok(buf);
            }
            return Err((status, buf));
        }
    }

    /// Publishes one kernel event with a JSON payload (the
    /// `schedule/changed` notifier; the fr-storage emit shape).
    pub(crate) fn emit(&self, event: &str, payload: &str) {
        // SAFETY: the vtable contract guarantees validity for this call;
        // byte-string arguments are read-only for the call's duration.
        let _status = unsafe {
            (self.host.emit)(
                self.host.host_handle,
                event.as_ptr(),
                event.len(),
                payload.as_ptr(),
                payload.len(),
            )
        };
    }

    /// Grants one committed target activation access to a provided
    /// service (the D31 registration primitive; no call, no buffer).
    pub(crate) fn grant(&self, target_service: &str, granted_service: &str) -> Result<(), String> {
        // SAFETY: the copied vtable is live until this activation's
        // `teardown` returns; both names are read-only byte strings for
        // the call.
        let status = unsafe {
            (self.host.grant)(
                self.host.host_handle,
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
    /// calls `method` on `service` with `{"owner": <this activation>}`
    /// (the ABI v8 ownership primitive; no call, no buffer).
    pub(crate) fn watch(&self, service: &str, method: u32) -> Result<(), String> {
        // SAFETY: the copied vtable is live until this activation's
        // `teardown` returns; the name is a read-only byte string.
        let status = unsafe {
            (self.host.watch)(
                self.host.host_handle,
                service.as_ptr(),
                service.len(),
                method,
            )
        };
        if status == STATUS_OK {
            Ok(())
        } else {
            Err(format!(
                "watch {service}#{method} failed with host status {status}"
            ))
        }
    }
}
