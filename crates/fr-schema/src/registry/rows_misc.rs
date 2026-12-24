use super::{
    MAX_SAFE_INTEGER, integer_property, object, optional_string_property,
    required_integer_property, required_string_property, string_property,
};
use crate::schema::Property;
use crate::schema::Schema;

/// The `fr-feedback` declaration (appendix v3 §8.5; the dsh
/// `message-feedback` `Config.maxNoteBytes` required-value twin in
/// kebab-case): the one note byte cap, required with no default — the
/// bundle row supplies it (the dsh Config validation face).
pub(super) fn feedback_row() -> Schema {
    object(vec![required_integer_property(
        "max-note-bytes",
        1,
        "Maximum UTF-8 byte length accepted for one message-feedback note.",
    )])
}

/// The `fr-changes` declaration (appendix v3 §8.5 W5 row; the dsh
/// `workspace-changes` `Config` twin in kebab-case): the five bounds,
/// every one a positive integer with its dsh default (`z.number()
/// .default(...)`) — the plugin applies them when a deployment omits
/// them, exactly like the dsh schema face.
pub(super) fn changes_row() -> Schema {
    object(vec![
        integer_property(
            "timeout-ms",
            1,
            None,
            30_000,
            "Milliseconds one git command may run before the turn's record is abandoned.",
        ),
        integer_property(
            "output-max-bytes",
            1,
            None,
            8 * 1024 * 1024,
            "Bytes of git output retained per command; a larger diff listing abandons the record.",
        ),
        integer_property(
            "max-files",
            1,
            None,
            500,
            "Maximum files carried by one summary; the total still reports the complete count.",
        ),
        integer_property(
            "max-file-bytes",
            1,
            None,
            2 * 1024 * 1024,
            "Bytes a file may hold to be captured around a file-tool edit or read from a snapshot for its comparison.",
        ),
        integer_property(
            "diff-timeout-ms",
            1,
            None,
            100,
            "Milliseconds a line comparison may run before it degrades to whole-file replacement.",
        ),
    ])
}

/// The `fr-guard-repeat-reminder` row (dsh `dsh-repeat-tool-reminder`
/// Config): the trigger ladder and the detailed-reminder argument cap.
pub(super) fn repeat_reminder_row() -> Schema {
    object(vec![
        Property {
            name: "thresholds".to_owned(),
            required: false,
            schema: Schema::Array {
                items: Box::new(Schema::Integer {
                    min: Some(2),
                    max: None,
                    default: None,
                    description: None,
                }),
                default: Some(serde_json::json!([3, 5, 8])),
                description: Some(
                    "Consecutive-repeat counts that trigger a reminder; values below 2 are refused."
                        .to_owned(),
                ),
            },
        },
        integer_property(
            "arguments-preview-chars",
            1,
            Some(MAX_SAFE_INTEGER),
            500,
            "Maximum characters of canonical arguments quoted in the detailed reminder.",
        ),
    ])
}

/// The `fr-workflow-ptc` row (dsh
/// `packages/workflow/workflow-ptc` Config 1:1, keys kebab-case).
pub(super) fn workflow_ptc_row() -> Schema {
    object(vec![
        string_property(
            "provider",
            &[],
            "spawn",
            "Host-side subagent provider used by agent() calls.",
        ),
        integer_property(
            "max-concurrent-agents",
            0,
            Some(MAX_SAFE_INTEGER),
            0,
            "Concurrent agent() ceiling; 0 resolves from available CPU parallelism as min(16, max(1, cores - 2)). Keep the effective ceiling at or below the subagent row's max-active-subagents: excess parallel agent() starts fail with ACTIVATION_LIMIT_REACHED and abort the workflow.",
        ),
        integer_property(
            "max-total-agents",
            1,
            Some(MAX_SAFE_INTEGER),
            1_000,
            "Total agent() calls one run may start (the runaway-loop backstop).",
        ),
        integer_property(
            "max-items-per-call",
            1,
            Some(MAX_SAFE_INTEGER),
            4_096,
            "Items accepted by one parallel() or pipeline() call.",
        ),
        integer_property(
            "sync-timeout-ms",
            1,
            Some(MAX_SAFE_INTEGER),
            5_000,
            "VM timeout for the script's initial synchronous slice, in milliseconds.",
        ),
    ])
}

/// The `fr-ssh` row (dsh `packages/ssh/ssh` Config 1:1, keys kebab-case).
pub(super) fn ssh_row() -> Schema {
    let launch_node = object(vec![
        Property {
            name: "kind".to_owned(),
            required: true,
            schema: Schema::String {
                candidates: vec!["node-script".to_owned()],
                default: None,
                description: Some("Run the installed helper script.".to_owned()),
            },
        },
        required_string_property("node", "Absolute remote runtime executable."),
        optional_string_property("bootstrap-path", "Absolute remote PTC bootstrap path."),
        optional_string_property("bootstrap-hash", "Lowercase SHA-256 of the bootstrap path."),
    ]);
    let launch_executable = object(vec![Property {
        name: "kind".to_owned(),
        required: true,
        schema: Schema::String {
            candidates: vec!["executable".to_owned()],
            default: None,
            description: Some("Run the self-contained helper executable.".to_owned()),
        },
    }]);
    object(vec![
        required_string_property(
            "host",
            "OpenSSH host alias, including its existing user, key and known-host configuration.",
        ),
        Property {
            name: "launch".to_owned(),
            required: true,
            schema: Schema::Union {
                alternatives: vec![launch_node, launch_executable],
                default: None,
                description: Some(
                    "Explicit script or self-contained executable invocation.".to_owned(),
                ),
            },
        },
        required_string_property(
            "helper",
            "Absolute path to the installed, bundled helper entry.",
        ),
        required_string_property(
            "helper-hash",
            "Lowercase SHA-256 of that bundled helper; mismatches refuse the connection.",
        ),
        required_string_property("workspace", "Absolute remote default workspace."),
        integer_property(
            "request-timeout-ms",
            1,
            Some(2_147_483_647),
            30_000,
            "Connection and administrative-request deadline in milliseconds.",
        ),
        integer_property(
            "max-frame-bytes",
            1,
            Some(64 * 1024 * 1024),
            64 * 1024 * 1024,
            "Maximum JSON payload bytes per helper request or response.",
        ),
        integer_property(
            "max-pending",
            1,
            Some(128),
            128,
            "Maximum ordinary requests; heartbeat and bounded cleanup reserve capacity.",
        ),
        integer_property(
            "lease-ms",
            3_000,
            Some(600_000),
            30_000,
            "Remote helper heartbeat lease; loss of heartbeats starts remote cleanup.",
        ),
    ])
}
