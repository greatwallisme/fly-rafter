//! The fr-acp wire vocabulary: the plugin identity, the entry startup
//! service (the host's facts relay target), the approval answerer
//! selector, the exit event, and the descriptor bytes.

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-acp";

/// The provided startup service (the host's entry-facts relay target).
pub const PROVIDED_STARTUP: &str = "acp-startup";

/// Startup method: shell metadata echo.
pub const STARTUP_METHOD_DESCRIBE: u32 = 0;
/// Startup method: adopt the boot-window facts and start the server.
pub const STARTUP_METHOD_ADOPT_FACTS: u32 = 2;
/// Startup method: read the adopted facts back.
pub const STARTUP_METHOD_FACTS: u32 = 3;
/// Approval-answerer method: one permission ask (the same export table's
/// 11 slot, the fr-tui interaction precedent).
pub const INTERACTION_METHOD_APPROVAL: u32 = 11;

/// The exit request event the host watches (payload `{"code": N}`).
pub const EVENT_EXIT: &str = "acp/exit";

/// The descriptor `listen` id of `agent/status`.
pub const LISTEN_ID_STATUS: u32 = 1;
/// The descriptor `listen` id of `agent/error`.
pub const LISTEN_ID_ERROR: u32 = 2;
/// The descriptor `listen` id of `session/event`.
pub const LISTEN_ID_SESSION_EVENT: u32 = 3;

/// The usage text `fr acp --help` prints (stdout only, no transport).
pub const USAGE: &str = "Usage: fr acp [--help]\n\nServe automation clients over the Agent Client Protocol (stdio JSON-RPC).\n";

/// The static descriptor the loader consumes.
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-acp\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"acp-startup\"],\"inject\":[\"agent\",\"session-persistence\",",
    "\"subagents\",\"approval\",\"attachments\",\"llm\",",
    "\"token-meter\",\"mcp\"],\"optional\":[\"session-projections\",\"fs\"],",
    "\"listen\":{\"agent/status\":1,\"agent/error\":2,\"session/event\":3}}"
)
.as_bytes();

/// The descriptor bytes (the export test's pinned shape).
#[must_use]
pub const fn descriptor_bytes() -> &'static [u8] {
    DESCRIPTOR
}

#[cfg(test)]
mod tests {
    use super::descriptor_bytes;
    use serde_json::Value;

    #[test]
    fn descriptor_pins_the_provider_face_injections_and_listeners() {
        let parsed: Value = serde_json::from_slice(descriptor_bytes()).expect("descriptor");
        assert_eq!(parsed["name"], "fr-acp");
        assert_eq!(parsed["provide"], serde_json::json!(["acp-startup"]));
        assert_eq!(
            parsed["inject"],
            serde_json::json!([
                "agent",
                "session-persistence",
                "subagents",
                "approval",
                "attachments",
                "llm",
                "token-meter",
                "mcp"
            ])
        );
        assert_eq!(
            parsed["optional"],
            serde_json::json!(["session-projections", "fs"])
        );
        assert_eq!(
            parsed["listen"],
            serde_json::json!({"agent/status": 1, "agent/error": 2, "session/event": 3})
        );
    }
}
