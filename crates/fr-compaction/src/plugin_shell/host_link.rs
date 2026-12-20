use dougong_abi::STATUS_CAPACITY;
use dougong_abi::STATUS_OK;

/// The typed outbound seam (the batch-2a per-crate link judgment): one
/// copied vtable, callable from any plugin thread until `teardown`
/// returns.
#[derive(Debug, Clone, Copy)]
pub struct HostLink {
    pub(super) host: dougong_abi::HostExports,
}

// SAFETY: the ABI vtable contract states every entry is callable from
// any plugin thread, concurrently, with host-side panic containment; the
// copy stays valid until this activation's `teardown` returns and the
// shell joins every thread holding a copy before then.
unsafe impl Send for HostLink {}

// SAFETY: sharing one copy across threads only ever issues concurrent
// vtable calls, which the same contract explicitly allows.
unsafe impl Sync for HostLink {}

impl HostLink {
    /// Wraps a vtable copied at `setup`.
    #[must_use]
    pub const fn new(host: dougong_abi::HostExports) -> Self {
        Self { host }
    }

    /// Grants `target`'s provider the right to require `granted` (D31;
    /// the callback-endpoint authorization the spill registration uses).
    ///
    /// # Errors
    ///
    /// The host refusal status.
    pub fn grant(&self, target: &str, granted: &str) -> Result<(), String> {
        // SAFETY: the copied vtable is live until this activation's
        // `teardown` returns; both name buffers live for the call.
        let status = unsafe {
            (self.host.grant)(
                self.host.host_handle,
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

    /// Performs one synchronous, blocking cross-plugin service call
    /// (the growable caller-owned buffer protocol).
    ///
    /// # Errors
    ///
    /// Returns the host status plus any JSON detail on a non-OK terminal
    /// status.
    pub fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        self.require_with_initial(service, method, payload, INITIAL_REPLY_CAPACITY)
    }

    /// The require leg over an explicit initial capacity. Since dougong
    /// 0.7.3 a `STATUS_CAPACITY` retry is served from the deferred reply
    /// (the kernel no longer re-runs a mutating method); the explicit
    /// initial remains an optimization for known-large replies — the
    /// append face sizes from its request length.
    ///
    /// # Errors
    ///
    /// Returns the host status plus any JSON detail on a non-OK terminal
    /// status.
    pub fn require_with_initial(
        &self,
        service: &str,
        method: u32,
        payload: &[u8],
        initial_capacity: usize,
    ) -> Result<Vec<u8>, String> {
        let mut cap = initial_capacity.max(INITIAL_REPLY_CAPACITY);
        loop {
            let mut buf = vec![0_u8; cap];
            let mut len = 0_usize;
            // SAFETY: the copied vtable is live until this activation's
            // `teardown` returns; every holder (the shell entries and the
            // relay thread) is joined before then.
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
            buf.truncate(len);
            if status == STATUS_OK {
                return Ok(buf);
            }
            if status == STATUS_CAPACITY {
                if cap >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                    return Err(format!(
                        "outbound require failed with host status {status}: \
                         reply still exceeds {} bytes",
                        fr_wire::outbound::MAX_REPLY_CAPACITY
                    ));
                }
                cap = cap.saturating_mul(2);
                continue;
            }
            return Err(format!(
                "outbound require failed with host status {status}: {}",
                String::from_utf8_lossy(&buf)
            ));
        }
    }

    /// Performs one synchronous five-mode kernel dispatch and returns
    /// the settled chain value (the identity continuation when the chain
    /// stayed untouched).
    ///
    /// # Errors
    ///
    /// Returns the host status plus the JSON detail triple on a listener
    /// failure.
    pub fn dispatch(&self, event: &str, mode: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let mut cap = fr_wire::outbound::INITIAL_REPLY_CAPACITY;
        loop {
            let mut buf = vec![0_u8; cap];
            let mut len = 0_usize;
            // SAFETY: same vtable lifetime and thread discipline as
            // `require`.
            let status = unsafe {
                (self.host.dispatch)(
                    self.host.host_handle,
                    event.as_ptr(),
                    event.len(),
                    mode,
                    payload.as_ptr(),
                    payload.len(),
                    buf.as_mut_ptr(),
                    buf.len(),
                    &raw mut len,
                )
            };
            buf.truncate(len);
            if status == STATUS_OK {
                return Ok(buf);
            }
            if status == STATUS_CAPACITY {
                if cap >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                    return Err(format!(
                        "outbound dispatch failed with host status {status}: \
                         reply still exceeds {} bytes",
                        fr_wire::outbound::MAX_REPLY_CAPACITY
                    ));
                }
                cap = cap.saturating_mul(2);
                continue;
            }
            return Err(format!(
                "outbound dispatch failed with host status {status}: {}",
                String::from_utf8_lossy(&buf)
            ));
        }
    }
}

/// The default first-pass reply capacity for idempotent reads.
pub(super) const INITIAL_REPLY_CAPACITY: usize = 4096;
