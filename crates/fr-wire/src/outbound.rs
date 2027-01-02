//! The outbound dynamic-channel buffer constants (the growable
//! caller-owned `out` buffer every dylib vtable call starts from).
//!
//! Every `STATUS_CAPACITY` doubling re-sends the deferred reply from the
//! host's pending slot (single execution), but it still allocates and
//! zeroes a larger caller buffer. The initial cap is pinned by
//! measurement, not taste: on the shipped musl allocator, concurrent
//! 256 KiB allocations fault ~65 pages per call (~20 µs CPU each) while
//! 16 KiB allocations fault <1 page (~1.5 µs). A busy TUI makes hundreds
//! of cross-plugin calls per second, so the 256 KiB start dominated sys
//! CPU and transient RSS. 16 KiB covers the common small replies
//! (status/probe/append/enqueue); the known-large replies (the tool list
//! rides ~58 KiB, the assembly ~46 KiB, the SDK section ~29 KiB) grow
//! through the deferred-reply path without re-running the callee. The
//! single-execution guarantee does not depend on the initial size.

/// The default initial `out` buffer for one outbound vtable call.
pub const INITIAL_REPLY_CAPACITY: usize = 16 * 1024;

/// The agent-loop face's initial `out` buffer (see the module docs).
pub const AGENT_LOOP_INITIAL_REPLY_CAPACITY: usize = 16 * 1024;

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

/// Extracts the detail of one coded wire failure (`"<code>: <message>"`)
/// from a detail document, including nested transport envelopes.
///
/// Several service faces encode dsh-style stable error codes as the
/// leading `"<code>:"` token in their failure text (for example
/// `session/writer-held: ...`). Consumers that must surface or branch on
/// that code read the detail here rather than re-implementing envelope
/// unwrapping. Returns `None` when the code token is absent.
#[must_use]
pub fn coded_error_detail(detail: &str, code: &str) -> Option<String> {
    let mut message = error_message(detail);
    // Drill through nested transport envelopes (`require ... failed:
    // {"error":"session resume failed: {"error":"<code>: ..."}"}`).
    for _ in 0..8 {
        let Some(start) = message.find("{\"error\":") else {
            break;
        };
        let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&message[start..]) else {
            break;
        };
        let Some(inner) = parsed.get("error").and_then(serde_json::Value::as_str) else {
            break;
        };
        inner.clone_into(&mut message);
    }
    let marker = format!("{code}:");
    // Anchor at the unwrapped message head: an opaque session id or another
    // message quoting the token must not forge a coded failure.
    let rest = message.strip_prefix(&marker)?.trim();
    (!rest.is_empty()).then(|| rest.to_owned())
}

/// Recognizes the kernel's `inactive_dependency` outbound refusal.
///
/// The service is declared (required or optional) but no provider is
/// committed; optional consumers use this to take the dsh `ctx.get` absent
/// arm instead of failing the call. The match requires the structured host
/// detail (`host status -4: {class, code, message}` from `fr-host-link`, or
/// the bare detail JSON from direct vtable callers) rather than an arbitrary
/// message substring, so a service error that quotes the token cannot trigger
/// the absent-provider fallback.
#[must_use]
pub fn is_inactive_dependency(detail: &str) -> bool {
    let candidate = if let Some(index) = detail.find("host status -4: ") {
        &detail[index + "host status -4: ".len()..]
    } else if detail.starts_with('{') {
        detail
    } else {
        return false;
    };
    let Ok(serde_json::Value::Object(object)) =
        serde_json::from_str::<serde_json::Value>(candidate)
    else {
        return false;
    };
    object.get("code").and_then(serde_json::Value::as_str) == Some("inactive_dependency")
        && object
            .get("class")
            .and_then(serde_json::Value::as_str)
            .is_some()
}

#[cfg(test)]
mod tests {
    use super::{
        INITIAL_REPLY_CAPACITY, MAX_REPLY_CAPACITY, call_growable, coded_error_detail,
        error_message, is_inactive_dependency,
    };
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
        assert_eq!(
            attempts, 1,
            "the initial cap already exceeds the 8-byte demand"
        );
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

    #[test]
    fn coded_error_detail_unwraps_nested_transport_envelopes() {
        let detail = "require session-persistence.1001 failed with host status 1: {\"error\":\"session/writer-held: session \\\"s1\\\" is already owned by another writer\"}";
        assert_eq!(
            coded_error_detail(detail, "session/writer-held").as_deref(),
            Some("session \"s1\" is already owned by another writer")
        );
        let nested = "session resume failed: require session-persistence.1001 failed with host status 1: {\"error\":\"session/writer-held: session \\\"s1\\\" is already owned by an active write handle\"}";
        assert_eq!(
            coded_error_detail(nested, "session/writer-held").as_deref(),
            Some("session \"s1\" is already owned by an active write handle")
        );
        let double = serde_json::json!({
            "error": "session resume failed: require session-persistence.1001 failed with host status 1: {\"error\":\"session/writer-held: session \\\"s1\\\" is already owned by another writer\"}"
        })
        .to_string();
        assert_eq!(
            coded_error_detail(&double, "session/writer-held").as_deref(),
            Some("session \"s1\" is already owned by another writer")
        );
    }

    #[test]
    fn coded_error_detail_returns_none_for_uncoded_messages() {
        assert_eq!(
            coded_error_detail("plain transport text", "session/writer-held"),
            None
        );
        assert_eq!(
            coded_error_detail(
                "{\"error\":\"session/not-found: session \\\"s1\\\" not found\"}",
                "session/writer-held"
            ),
            None
        );
        assert_eq!(
            coded_error_detail(
                "{\"error\":\"failed to resume session \\\"x session/writer-held: y\\\": permission denied\"}",
                "session/writer-held"
            ),
            None,
            "an embedded token inside an opaque id must not forge a coded failure"
        );
    }

    #[test]
    fn inactive_dependency_detection_matches_host_and_detail_shapes() {
        assert!(is_inactive_dependency(
            "require fs.0 failed with host status -4: {\"class\":\"logic\",\"code\":\"inactive_dependency\",\"message\":\"cannot get required service \\\"fs\\\" in inactive context\"}"
        ));
        assert!(is_inactive_dependency(
            "{\"class\":\"logic\",\"code\":\"inactive_dependency\",\"message\":\"cannot get required service \\\"fs\\\" in inactive context\"}"
        ));
        assert!(
            !is_inactive_dependency("inactive_dependency: missing"),
            "a bare token is not the structured kernel refusal"
        );
        assert!(
            !is_inactive_dependency(
                "require permission-presets.5 failed with host status -2: {\"class\":\"logic\",\"code\":\"permission_error\",\"message\":\"unknown preset \\\"inactive_dependency\\\"\"}"
            ),
            "a service message quoting the token is not an absent provider"
        );
        assert!(!is_inactive_dependency(
            "require fs.0 failed with host status -3: {\"class\":\"logic\",\"code\":\"undeclared_dependency\"}"
        ));
        assert!(!is_inactive_dependency(
            "require fs.0 failed with host status -4: {\"code\":\"inactive_dependency\"}"
        ));
        assert!(!is_inactive_dependency("plain failure"));
    }
}
