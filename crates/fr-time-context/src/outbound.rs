// Rust guideline compliant 2026-11-26
//! The plugin's outbound faces.
//!
//! The copied `HostExports` require seam (the `fr-llm-retry` `Outbound`
//! twin) plus the two wire clients this plugin needs: the projection
//! registration/push pair over `'session-projections'`, and the stored-log
//! read over `'session-persistence'` that seeds a cold activation.

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_OK};
use serde_json::{Value, json};

use fr_wire::outbound::error_message;
use fr_wire::services::{session_persistence, session_projections};

use crate::projection::{PROJECTION_KEY, STATE_VERSION, TimeContextState};

/// The copied vtable wrapper (per-activation lifetime: callable until
/// `teardown` returns; this plugin spawns no threads, so every call happens
/// on a host-invoked foreign entry's thread).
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
    /// The error arm carries the host's JSON detail document as text; the
    /// callers below wrap it with [`error_message`] so a domain refusal
    /// reads as its message rather than as a JSON blob.
    ///
    /// # Errors
    ///
    /// The host status plus the detail document the host delivered.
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
            // call runs on a host-invoked foreign entry's thread with an
            // empty foreign stack (no reentrancy).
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
                    if buffer.len() >= fr_wire::outbound::MAX_REPLY_CAPACITY {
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

    /// Registers one kernel teardown delivery: when this activation is
    /// disposed (including the failed-setup effect rollback), the kernel
    /// calls `method` on `service` with `{"owner": <this activation>}`.
    ///
    /// # Errors
    ///
    /// The host refusal status.
    pub fn watch(&self, service: &str, method: u32) -> Result<(), String> {
        // SAFETY: the copied vtable is live for the activation; the
        // name is a read-only byte string for the call's duration.
        let status =
            unsafe { (self.0.watch)(self.0.host_handle, service.as_ptr(), service.len(), method) };
        if status == STATUS_OK {
            Ok(())
        } else {
            Err(format!(
                "watch {service}#{method} failed with host status {status}"
            ))
        }
    }

    /// Grants `target`'s committed provider the right to require this
    /// plugin's `granted` service (D31; registration only, no call).
    ///
    /// # Errors
    ///
    /// The host refusal status.
    pub fn grant(&self, target: &str, granted: &str) -> Result<(), String> {
        // SAFETY: the copied vtable is live for the activation; both names
        // are read-only byte strings for the call's duration.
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

    /// Registers the `timeContext` projection unit (the Q110′A′ registration
    /// face; the fold endpoint is this plugin's own selector).
    ///
    /// The registration declares no `view`: dsh's definition carries no
    /// `wire` either, so the unit is host-only and every delivery edge
    /// skips it (the `session-title` precedent).
    ///
    /// # Errors
    ///
    /// The transport or relay refusal.
    pub fn register_projection(&self) -> Result<(), String> {
        let body = serde_json::to_vec(&json!({
            "key": PROJECTION_KEY,
            "stateVersion": STATE_VERSION,
            "fold": {
                "service": fr_wire::services::time_context::SERVICE_NAME,
                "method": fr_wire::services::time_context::METHOD_FOLD,
            },
            "eventTypes": [
                "turn/start",
                "turn/end",
                "user/message",
                "assistant/message",
                "tool/result",
            ],
            "dataFields": {
                "assistant/message": [],
                "tool/result": [],
            },
        }))
        .map_err(|error| format!("projection registration encode failed: {error}"))?;
        self.require(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_REGISTER,
            &body,
        )
        .map(|_| ())
        .map_err(|(_, detail)| format!("projection {PROJECTION_KEY}: {}", error_message(&detail)))
    }

    /// Reads one session's stored header plus every event (the cold seed
    /// for a live activation that missed the earlier mirror crossings).
    ///
    /// # Errors
    ///
    /// The transport or persistence refusal.
    pub fn read_session(&self, id: &str) -> Result<Value, String> {
        let body = serde_json::to_vec(&json!({ "id": id }))
            .map_err(|error| format!("session read encode failed: {error}"))?;
        let reply = self
            .require(
                session_persistence::SERVICE_NAME,
                session_persistence::METHOD_SESSION_READ,
                &body,
            )
            .map_err(|(_, detail)| error_message(&detail))?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("session read decode failed: {error}"))
    }

    /// Reads one session's stored events from index `from` onward.
    ///
    /// # Errors
    ///
    /// The transport or persistence refusal.
    pub fn read_session_from(&self, id: &str, from: u64) -> Result<Value, String> {
        let body = serde_json::to_vec(&json!({
            "id": id,
            "from": from,
            "includeSurface": false,
            "types": [
                "turn/start",
                "turn/end",
                "user/message",
                "assistant/message",
                "tool/result",
            ],
            // The schedule fold reads only the event clock and the user
            // source kind; message bodies must never cross this per-step read.
            "dataFields": {
                "turn/start": [],
                "turn/end": [],
                "user/message": ["source"],
                "assistant/message": [],
                "tool/result": [],
            },
        }))
        .map_err(|error| format!("session read encode failed: {error}"))?;
        let reply = self
            .require(
                session_persistence::SERVICE_NAME,
                session_persistence::METHOD_SESSION_READ,
                &body,
            )
            .map_err(|(_, detail)| error_message(&detail))?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("session read decode failed: {error}"))
    }

    /// Folds one session's log tail into its cell (the dsh
    /// `stateOf(session, 'timeContext')` read).
    ///
    /// The dsh listener reads the projection the session itself advances, so
    /// the state it sees is exactly the committed log. A dylib plugin has no
    /// such in-process view, so it reconstructs the same state by folding the
    /// stored log — incrementally, from the last index it folded. This keeps
    /// the schedule honest across a failed chain, an abort, or a process
    /// restart: nothing advances the cell except a committed event.
    ///
    /// The read is one cross-plugin call, so the caller runs it outside every
    /// lock (the 3A push ruling).
    ///
    /// # Errors
    ///
    /// The transport or persistence refusal.
    pub fn fold_session_from(
        &self,
        seed: TimeContextState,
        id: &str,
        folded: &mut u64,
    ) -> Result<TimeContextState, String> {
        let log = self.read_session_from(id, *folded)?;
        let events = log
            .get("events")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        // `from` bounds the window: every returned event sits at index >= the
        // caller's cursor, so the fold resumes from the previous cell.
        let seeded = seed.to_value();
        let state = crate::projection::fold_log(Some(&seeded), None, &events);
        // The relay type/field filter drops irrelevant rows from `events`,
        // so the watermark advances to the reply's full stored length (the
        // same snapshot's total) rather than by the filtered array length.
        *folded = log.get("total").and_then(Value::as_u64).unwrap_or_else(|| {
            folded.saturating_add(u64::try_from(events.len()).unwrap_or(u64::MAX))
        });
        Ok(state)
    }
}

// SAFETY: the ABI vtable contract allows require from any plugin thread,
// concurrently; the copy stays valid until this activation's `teardown`
// returns, and the wrapper carries no other state (the fr-approval
// `HostLink` twin judgment).
unsafe impl Send for Outbound {}

// SAFETY: same contract: sharing one copy only issues concurrent vtable
// calls, which the same contract explicitly allows.
unsafe impl Sync for Outbound {}

#[cfg(test)]
mod tests {
    use super::Outbound;
    use crate::projection::PROJECTION_KEY;

    /// The plugin's projection key and version are the dsh values.
    #[test]
    fn the_projection_key_and_version_match_the_dsh_definition() {
        assert_eq!(PROJECTION_KEY, "timeContext");
        assert_eq!(crate::projection::STATE_VERSION, 2);
        // The registration bytes are a documented shape; a key/version
        // drift would silently invalidate every stored checkpoint row.
        let body = serde_json::json!({
            "key": PROJECTION_KEY,
            "stateVersion": crate::projection::STATE_VERSION,
            "fold": {
                "service": fr_wire::services::time_context::SERVICE_NAME,
                "method": fr_wire::services::time_context::METHOD_FOLD,
            },
        });
        assert_eq!(body["key"], "timeContext");
        assert_eq!(body["stateVersion"], 2);
        assert_eq!(body["fold"]["service"], "time-context");
    }

    /// The outbound type stays shareable across the kernel boundary.
    #[test]
    fn the_outbound_wrapper_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Outbound>();
    }
}
