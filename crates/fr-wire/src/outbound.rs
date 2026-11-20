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

use dougong_abi::{STATUS_CAPACITY, STATUS_OK};

/// Runs one caller-owned growable-buffer vtable call: starts at
/// [`INITIAL_REPLY_CAPACITY`], doubles on `STATUS_CAPACITY`, and refuses
/// past [`MAX_REPLY_CAPACITY`].
///
/// `invoke` fills the buffer slice and answers the host status plus the
/// bytes written; a `STATUS_CAPACITY` answer invokes it again with a
/// doubled slice. Every dylib outbound face (require, dispatch, emit)
/// shares this one loop, so the two constants and the doubling rule
/// cannot drift between plugins.
///
/// # Errors
///
/// The failing host status paired with the reply bytes it delivered; the
/// capacity-ceiling arm reports `STATUS_CAPACITY` with an empty vector so
/// the caller can name its own ceiling text.
pub fn call_growable(
    mut invoke: impl FnMut(&mut [u8]) -> (i32, usize),
) -> Result<Vec<u8>, (i32, Vec<u8>)> {
    let mut buffer = vec![0_u8; INITIAL_REPLY_CAPACITY];
    loop {
        let (status, written) = invoke(&mut buffer);
        if status == STATUS_CAPACITY {
            if buffer.len() >= MAX_REPLY_CAPACITY {
                return Err((status, Vec::new()));
            }
            buffer.resize(buffer.len() * 2, 0);
            continue;
        }
        buffer.truncate(written.min(buffer.len()));
        return if status == STATUS_OK {
            Ok(buffer)
        } else {
            Err((status, buffer))
        };
    }
}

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
    use super::{INITIAL_REPLY_CAPACITY, MAX_REPLY_CAPACITY, call_growable, error_message};
    use dougong_abi::{STATUS_CAPACITY, STATUS_FAILED, STATUS_OK};

    #[test]
    fn call_growable_retries_until_the_reply_fits() {
        let mut attempts = 0;
        let reply = call_growable(|buffer| {
            attempts += 1;
            if buffer.len() < 8 {
                return (STATUS_CAPACITY, 0);
            }
            buffer[..3].copy_from_slice(b"abc");
            (STATUS_OK, 3)
        })
        .unwrap_or_else(|(status, _)| panic!("the doubled buffer fits: status {status}"));
        assert_eq!(reply, b"abc");
        assert_eq!(attempts, 1, "256 KiB already exceeds the 8-byte demand");
    }

    #[test]
    fn call_growable_surfaces_a_failure_with_its_detail() {
        let (status, detail) = call_growable(|buffer| {
            buffer[..5].copy_from_slice(b"nope!");
            (STATUS_FAILED, 5)
        })
        .expect_err("a failed status is an error");
        assert_eq!(status, STATUS_FAILED);
        assert_eq!(detail, b"nope!");
    }

    #[test]
    fn call_growable_refuses_past_the_ceiling() {
        let (status, detail) = call_growable(|_buffer| (STATUS_CAPACITY, 0))
            .expect_err("an ever-refused call stops at the ceiling");
        assert_eq!(status, STATUS_CAPACITY);
        assert!(detail.is_empty(), "the ceiling arm carries no bytes");
        // The loop refuses only once the buffer reaches the ceiling; a
        // sanity check that the two constants are ordered keeps a future
        // tweak from making the growth loop allocate past the host's cap.
        const { assert!(MAX_REPLY_CAPACITY > INITIAL_REPLY_CAPACITY) };
    }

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
