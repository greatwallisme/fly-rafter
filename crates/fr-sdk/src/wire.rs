//! The fr-sdk wire vocabulary.
//!
//! It names the plugin identity, the entry startup and answerer services,
//! the exit event, the seven listened composition events, the outbound
//! request/notification names, and the descriptor bytes.

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-sdk";

/// Startup method: begin one answerer ask (the answerer activation's
/// non-blocking handshake).
pub use fr_wire::sdk::STARTUP_METHOD_ANSWER_BEGIN;
/// Startup method: cancel one pending answerer ask.
pub use fr_wire::sdk::STARTUP_METHOD_ANSWER_CANCEL;
/// Startup method: poll one pending answerer ask.
pub use fr_wire::sdk::STARTUP_METHOD_ANSWER_POLL;
/// The provided startup service (the host's entry-facts relay target).
pub use fr_wire::sdk::STARTUP_SERVICE as PROVIDED_STARTUP;

/// Startup method: shell metadata echo.
pub const STARTUP_METHOD_DESCRIBE: u32 = 0;
/// Startup method: adopt the boot-window facts and start the server.
pub const STARTUP_METHOD_ADOPT_FACTS: u32 = 2;
/// Startup method: read the adopted facts back.
pub const STARTUP_METHOD_FACTS: u32 = 3;

/// The exit request event the host watches (payload `{"code": N}`).
pub const EVENT_EXIT: &str = "sdk/exit";

/// The descriptor `listen` id of `session/event`.
pub const LISTEN_ID_SESSION_EVENT: u32 = 1;
/// The descriptor `listen` id of `agent/error`.
pub const LISTEN_ID_AGENT_ERROR: u32 = 2;
/// The descriptor `listen` id of `agent/status`.
pub const LISTEN_ID_STATUS: u32 = 3;
/// The descriptor `listen` id of `subagent/start`.
pub const LISTEN_ID_SUBAGENT_START: u32 = 4;
/// The descriptor `listen` id of `subagent/end`.
pub const LISTEN_ID_SUBAGENT_END: u32 = 5;
/// The descriptor `listen` id of `session/disposed`.
pub const LISTEN_ID_SESSION_DISPOSED: u32 = 6;
/// The descriptor `listen` id of `goal/activation-changed`.
pub const LISTEN_ID_GOAL_ACTIVATION: u32 = 7;
/// The descriptor `listen` id of `goals/unavailable`.
pub const LISTEN_ID_GOALS_UNAVAILABLE: u32 = 8;

/// The JSON-RPC request method names (the dsh `HarnessSdkRequestMap`
/// wire vocabulary, verbatim).
pub mod methods {
    /// The process-wide handshake.
    pub const INITIALIZE: &str = "initialize";
    /// One user turn on one session.
    pub const SESSION_PROMPT: &str = "session/prompt";
    /// The high-level input entry (native commands + ordinary prompts).
    pub const SESSION_QUERY: &str = "session/query";
    /// Restore one persisted session.
    pub const SESSION_RESUME: &str = "session/resume";
    /// Wait for one session and its managed descendants.
    pub const SESSION_WAIT: &str = "session/wait";
    /// Read a session's effective directory.
    pub const SESSION_WORKING_DIRECTORY_GET: &str = "session/working-directory/get";
    /// Change a session's directory.
    pub const SESSION_WORKING_DIRECTORY_SET: &str = "session/working-directory/set";
    /// Process-level shutdown.
    pub const SHUTDOWN: &str = "shutdown";
}

/// The server-to-client notification method names (the dsh
/// `HarnessSdkNotificationMap` wire vocabulary, verbatim).
pub mod notifications {
    /// One runtime session event, streamed as it is recorded.
    pub const SESSION_EVENT: &str = "session.event";
    /// One session's loop-status flip.
    pub const SESSION_STATUS: &str = "session.status";
    /// One command query's settled completion.
    pub const SESSION_QUERY_COMPLETED: &str = "session.query.completed";
    /// One in-process child session started.
    pub const SUBAGENT_STARTED: &str = "subagent.started";
    /// One local child run finished.
    pub const SUBAGENT_FINISHED: &str = "subagent.finished";
    /// One pending host question was cancelled before an answer.
    pub const USER_QUESTION_CANCELLED: &str = "user-question.cancelled";
}

/// The server-to-client request method names (the dsh
/// `HarnessSdkClientRequestMap` / `HarnessSdkHostRequestMap` vocabulary,
/// verbatim).
pub mod requests {
    /// One SDK-owned Session's structured approval ask.
    pub const APPROVAL_REQUEST: &str = "approval/request";
    /// One SDK-owned Session's structured user question.
    pub const USER_QUESTION_ASK: &str = "user-question/ask";
}

/// The wire-stable server identity name (PRD 18.4: published once,
/// never renamed).
pub const SERVER_INFO_NAME: &str = "fly-rafter-sdk-runtime";

/// The usage text `fr <profile> --help` prints (stdout only, no transport).
///
/// The profile name comes from the row config (the dsh `sdk-app-startup`
/// `profile` field): `sdk` keeps the historical `fr sdk` spelling and
/// `sdk-preset` renders `fr sdk-preset`.
#[must_use]
pub fn usage(profile: &str) -> String {
    format!(
        "Usage: fr {profile} [--help]\n\nServe automation clients over the Fly Rafter SDK protocol (stdio JSON-RPC).\n"
    )
}

/// The static descriptor the loader consumes (the listened events and
/// the declared injection set, PRD decision 49).
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-sdk\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"sdk-startup\"],\"inject\":[\"agent\",",
    "\"working-directory\",\"attachments\",\"llm\",\"subagents\",\"time-context\",",
    "\"commands\",\"session-persistence\",\"mcpManager\",",
    "\"goals\",\"agentPresets\"],\"optional\":[\"permission-presets\"],\"listen\":{",
    "\"session/event\":1,\"agent/error\":2,\"agent/status\":3,\"subagent/start\":4,",
    "\"subagent/end\":5,\"session/disposed\":6,\"goal/activation-changed\":7,",
    "\"goals/unavailable\":8}}"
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
        assert_eq!(parsed["name"], "fr-sdk");
        assert_eq!(parsed["provide"], serde_json::json!(["sdk-startup"]));
        assert_eq!(
            parsed["inject"],
            serde_json::json!([
                "agent",
                "working-directory",
                "attachments",
                "llm",
                "subagents",
                "time-context",
                "commands",
                "session-persistence",
                "mcpManager",
                "goals",
                "agentPresets"
            ])
        );
        assert_eq!(
            parsed["optional"],
            serde_json::json!(["permission-presets"])
        );
        assert_eq!(
            parsed["listen"],
            serde_json::json!({
                "session/event": 1,
                "agent/error": 2,
                "agent/status": 3,
                "subagent/start": 4,
                "subagent/end": 5,
                "session/disposed": 6,
                "goal/activation-changed": 7,
                "goals/unavailable": 8
            })
        );
    }
}
