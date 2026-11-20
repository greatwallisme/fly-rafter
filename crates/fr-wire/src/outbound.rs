//! The outbound dynamic-channel buffer constants (the growable
//! caller-owned `out` buffer every dylib vtable call starts from).
//!
//! Every `STATUS_CAPACITY` doubling re-invokes the callee, so the
//! initial cap trades memory against repeated callee work. The two
//! values are pinned by measurement, not taste:
//!
//! - [`INITIAL_REPLY_CAPACITY`]: the general default. The known-large
//!   replies (the tool list rides ~58 KiB, the SDK section ~29 KiB)
//!   fit the first attempt at 256 KiB.
//! - [`AGENT_LOOP_INITIAL_REPLY_CAPACITY`]: the agent-loop face's initial
//!   cap. The historical 32 KiB value came from a 2026-11-08 bisect of a
//!   host buffer-growth hang; dougong 0.7.3's single-shot provider buffer
//!   and deferred-reply slot removed the re-execution behind that hang,
//!   and a 2026-11-09 real tool run passes with the general 256 KiB cap.
//!   The single-execution guarantee no longer depends on the initial size
//!   (CAPACITY retries are served from the deferred reply).

/// The default initial `out` buffer for one outbound vtable call
/// (require/dispatch/emit-shaped faces whose largest known replies are
/// the tool list and the SDK section text).
pub const INITIAL_REPLY_CAPACITY: usize = 256 * 1024;

/// The agent-loop face's initial `out` buffer (see the module docs).
pub const AGENT_LOOP_INITIAL_REPLY_CAPACITY: usize = 256 * 1024;

/// The host protocol's documented 16 MiB out-buffer ceiling: a
/// `STATUS_CAPACITY` at this size is a protocol failure, never a retry.
///
/// One definition for every growable-buffer caller (previously one private
/// constant per plugin shell).
pub const MAX_REPLY_CAPACITY: usize = 16 * 1024 * 1024;

/// Extracts the message from one outbound failure detail document
/// (`{"error": "<message>"}`), falling back to the raw detail text.
///
/// The service faces report failures as a JSON detail document; plugins
/// that surface the remote error to the model want the message, not the
/// envelope. The helper lives here (the cross-plugin contract file) so
/// consumers do not link the owning plugin's rlib for one function.
#[must_use]
pub fn error_message(detail: &str) -> String {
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

#[cfg(test)]
mod tests {
    use super::error_message;

    #[test]
    fn error_message_unwraps_the_detail_envelope() {
        assert_eq!(
            error_message("{\"error\":\"working-directory: cd must not be empty\"}"),
            "working-directory: cd must not be empty"
        );
        assert_eq!(
            error_message("prefix {\"error\":\"plain\"}"),
            "plain",
            "the envelope may follow a transport prefix"
        );
        assert_eq!(
            error_message("plain transport text"),
            "plain transport text",
            "a bare detail passes through"
        );
    }
}
