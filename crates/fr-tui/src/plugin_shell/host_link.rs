use dougong_abi::HostExports;
use dougong_abi::STATUS_OK;
use std::time::Duration;

/// The frame budget: a burst of bus events (a token stream arrives as
/// one event per chunk) coalesces into at most one draw per budget, so
/// the terminal work tracks wall time instead of chunk count. Streaming
/// repaints ride the same 100ms cadence as the idle ticker (the shadow
/// contract 176 `MarkDirty` discipline); keystrokes, asks, and command
/// replies reset the deadline to paint immediately (`DrawNow`).
pub(super) const FRAME: Duration = Duration::from_millis(100);

/// The minimum quiet time after a frame, as a multiple of the frame's own
/// render cost. A normal frame is governed by [`FRAME`]; an expensive one
/// (a huge markdown block) yields a duty cycle of at most 1/15, capped at
/// 500ms so a long-session transcript never goes multi-second without a
/// repaint — output keeps refreshing and input feels live.
pub(super) const MAX_FRAME_SPACING: Duration = Duration::from_millis(500);

/// One copied host vtable.
#[derive(Clone, Copy)]
pub struct HostLink {
    pub(super) host: HostExports,
}

impl std::fmt::Debug for HostLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostLink").finish_non_exhaustive()
    }
}

// SAFETY: the vtable contract allows require/emit/grant from any plugin
// thread; the copy stays valid until this activation's teardown.
unsafe impl Send for HostLink {}

// SAFETY: see `Send`; calls serialize through the same host entry point.
unsafe impl Sync for HostLink {}

impl HostLink {
    pub(super) const fn new(host: HostExports) -> Self {
        Self { host }
    }

    pub(crate) fn require(
        &self,
        service: &str,
        method: u32,
        payload: &[u8],
    ) -> Result<Vec<u8>, String> {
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
                    return Err(format!(
                        "reply still exceeds {} bytes",
                        fr_wire::outbound::MAX_REPLY_CAPACITY
                    ));
                }
                cap = cap.saturating_mul(2);
                continue;
            }
            buf.truncate(len);
            if status == STATUS_OK {
                return Ok(buf);
            }
            return Err(String::from_utf8_lossy(&buf).into_owned());
        }
    }

    pub(super) fn grant(&self, target_service: &str, granted_service: &str) -> Result<(), String> {
        // SAFETY: the vtable contract; both names are read-only for the call.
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
                "grant {granted_service} to {target_service} failed: {status}"
            ))
        }
    }

    pub(super) fn emit(&self, event: &str, payload: &str) {
        // SAFETY: the vtable contract; the payload is read-only for the call.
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
}
