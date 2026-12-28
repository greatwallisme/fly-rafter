use super::{
    MAX_SAFE_INTEGER, boolean_default_property, group_property, integer_property, number_property,
    object, optional_boolean_property, optional_integer_property, optional_string_property,
    optional_unbounded_number_property, required_enum_property, required_string_property,
    string_property,
};
use crate::schema::Properties;
use crate::schema::Property;
use crate::schema::Schema;

/// The `fr-approval` row (dsh `user-approval` Config): the session
/// policy a deployment starts from.
pub(super) fn approval_row() -> Schema {
    object(vec![string_property(
        "policy",
        &["ask", "never"],
        "ask",
        "Approval policy for sessions without an `approval/policy` override; `never` auto-rejects every ask.",
    )])
}

/// The `fr-permission-presets` row (dsh `dsh-permission-presets` Config):
/// the preset table and the composition default.
pub(super) fn permission_presets_row() -> Schema {
    let preset = object(vec![
        required_enum_property(
            "sandbox",
            &["read-only", "workspace-write", "danger-full-access"],
            "The sandbox/mode value the preset writes through.",
        ),
        required_enum_property(
            "approval",
            &["ask", "never"],
            "The approval/policy value the preset writes through.",
        ),
        optional_string_property("name", "Display label a client shows for this preset."),
        optional_string_property(
            "description",
            "One user-facing sentence on what the preset means.",
        ),
    ]);
    object(vec![
        Property {
            name: "presets".to_owned(),
            required: false,
            schema: Schema::Dict {
                values: Box::new(preset),
                description: Some(
                    "Preset table: name to sandbox/approval bundle; omission keeps the baked workspace-write and danger-full-access table."
                        .to_owned(),
                ),
            },
        },
        optional_string_property(
            "default-preset",
            "Default for new sessions; omission derives it from the composed sandbox and approval defaults.",
        ),
    ])
}

/// The `fr-sandbox` row (dsh `dsh-sandbox-policy` Config): the shared
/// default mode and the agentless fallback root.
pub(super) fn sandbox_row() -> Schema {
    object(vec![
        string_property(
            "mode",
            &["read-only", "workspace-write", "danger-full-access"],
            "read-only",
            "File-sandbox mode a session starts from (the fail-safe default).",
        ),
        optional_string_property(
            "workspace-root",
            "Absolute fallback root for agentless calls and sessions without a cwd.",
        ),
        string_property(
            "backend",
            &["local", "ssh"],
            "local",
            "Confinement backend: the host-local platform runner chain or the remote SSH helper's sandbox provider.",
        ),
    ])
}

/// The `fr-session` row (dsh `dsh-session-persistence-jsonl` Config plus the
/// SQLite backend selection): the optional explicit root, backend, encoding,
/// listing concurrency, and SQLite settings.
pub(super) fn session_row() -> Schema {
    object(vec![
        optional_string_property(
            "root",
            "Root directory for all session files; omission uses FR_SESSIONS_ROOT, then <FR_HOME>/sessions.",
        ),
        string_property(
            "backend",
            &["zstd", "sqlite"],
            "zstd",
            "Session persistence backend: the default v4 JSONL+zstd backend or the SQLite event-row backend.",
        ),
        string_property(
            "compression",
            &["zstd", "none"],
            "zstd",
            "Physical encoding for the JSONL backend.",
        ),
        integer_property(
            "list-concurrency",
            1,
            Some(MAX_SAFE_INTEGER),
            3,
            "Maximum directory, header, and stat reads in flight across all concurrent listings.",
        ),
        group_property(
            "sqlite",
            "SQLite backend settings (used when backend is sqlite).",
            vec![
                integer_property(
                    "busy-timeout-ms",
                    0,
                    Some(MAX_SAFE_INTEGER),
                    5000,
                    "Busy handler wait for a locked SQLite database, in milliseconds.",
                ),
                string_property(
                    "recovery",
                    &["replace", "report"],
                    "replace",
                    "What an open does when the SQLite database cannot be used: move the damaged file aside or refuse.",
                ),
                integer_property(
                    "cold-after-days",
                    0,
                    Some(36500),
                    30,
                    "Days of inactivity before archiving an idle Session; 0 disables archiving.",
                ),
                string_property(
                    "compression",
                    &["zstd", "none"],
                    "zstd",
                    "Physical encoding for new SQLite event rows.",
                ),
                integer_property(
                    "list-concurrency",
                    1,
                    Some(MAX_SAFE_INTEGER),
                    3,
                    "Concurrent filesystem reads for legacy metadata and routing records.",
                ),
            ],
        ),
    ])
}

/// The `fr-storage` row (dsh `dsh-storage-domain` Config): fr ships the
/// JSON backend only, so the default route is fixed.
pub(super) fn storage_row() -> Schema {
    object(vec![string_property(
        "backend",
        &["json"],
        "json",
        "Default backend name for every domain without an explicit route.",
    )])
}

/// The `fr-credentials-local` row (dsh `dsh-credentials-local` Config):
/// the document location and hot-reload behavior, plus the host-injected
/// launch snapshot (never set by patch files).
pub(super) fn credentials_local_row() -> Schema {
    let layer = || Schema::Dict {
        values: Box::new(Schema::String {
            candidates: Vec::new(),
            default: None,
            description: None,
        }),
        description: None,
    };
    object(vec![
        optional_string_property(
            "path",
            "Credentials document path; defaults to `.credentials.yaml` under the harness home.",
        ),
        optional_string_property(
            "dsh-home",
            "Harness home used when `path` is omitted; defaults to `$FR_HOME` or `~/.fly-rafter`.",
        ),
        boolean_default_property(
            "watch",
            true,
            "Watch the document and hot-publish external edits.",
        ),
        integer_property(
            "debounce-ms",
            0,
            None,
            100,
            "Watcher write-settle window in milliseconds.",
        ),
        Property {
            name: "launch-environment".to_owned(),
            required: false,
            schema: Schema::Object {
                properties: Properties::try_from(vec![
                    Property {
                        name: "process".to_owned(),
                        required: false,
                        schema: layer(),
                    },
                    Property {
                        name: "project".to_owned(),
                        required: false,
                        schema: layer(),
                    },
                    Property {
                        name: "user".to_owned(),
                        required: false,
                        schema: layer(),
                    },
                ])
                .expect("the launch-environment declaration carries unique keys"),
                additional_properties: false,
                description: Some(
                    "The host-injected frozen launch-environment layers; set by the host before assembly, never by patch files."
                        .to_owned(),
                ),
            },
        },
    ])
}

/// The `fr-worktree` row (dsh `@deepseek-ai/dsh-experimental-worktree`
/// Config 1:1, keys kebab-case): the checkout pool, generated name
/// prefix, executables, and subprocess resource limits. The activation
/// re-validates the same bounds (positive safe integers up to the timer
/// ceiling does not fit `Schema::Integer`'s safe-integer default domain,
/// so the rail carries the number range and the copy re-checks).
pub(super) fn worktree_row() -> Schema {
    object(vec![
        string_property(
            "directory",
            &[],
            ".agents/worktrees",
            "Relative checkout pool inside the source repository.",
        ),
        string_property(
            "name-prefix",
            &[],
            "worktree-",
            "Prefix for automatically generated branch and checkout names.",
        ),
        string_property(
            "git-command",
            &[],
            "git",
            "Executable name or absolute execution-world path of a Git release that honors GIT_NO_LAZY_FETCH.",
        ),
        string_property(
            "node-command",
            &[],
            "node",
            "Node executable used for sandboxed directory allocation.",
        ),
        number_property(
            "timeout-ms",
            Some(1.0),
            Some(2_147_483_647.0),
            60_000.0,
            "Deadline in milliseconds for one command.",
        ),
        number_property(
            "grace-ms",
            Some(1.0),
            Some(2_147_483_647.0),
            3_000.0,
            "Subprocess termination grace in milliseconds.",
        ),
        number_property(
            "max-output-bytes",
            Some(1.0),
            Some(2_147_483_647.0),
            65_536.0,
            "Maximum captured bytes per subprocess output stream.",
        ),
    ])
}

pub(super) fn compaction_row() -> Schema {
    let mut model_policy_properties = vec![
        required_string_property("provider", "Registered provider route to match."),
        required_string_property("model", "Exact routed model id to match within provider."),
    ];
    model_policy_properties.extend(compaction_policy_properties());
    let mut properties = compaction_policy_properties();
    properties.push(Property {
        name: "model-policies".to_owned(),
        required: false,
        schema: Schema::Array {
            items: Box::new(object(model_policy_properties)),
            default: None,
            description: Some(
                "Exact provider/model overrides; duplicate targets fail plugin load.".to_owned(),
            ),
        },
    });
    properties.push(optional_boolean_property(
        "auto",
        "Enable automatic step-boundary pressure and overflow-recovery listeners. Defaults to true.",
    ));
    // The dsh compaction-tool-result-pruner, spill-local and spill-policy
    // package keys ride the one-crate namespace (PRD 4.5).
    properties.push(integer_property(
        "threshold-chars",
        1,
        Some(MAX_SAFE_INTEGER),
        8_192,
        "Prune when total tool-result text exceeds this many Unicode code points.",
    ));
    properties.push(integer_property(
        "head-chars",
        1,
        Some(MAX_SAFE_INTEGER),
        4_096,
        "Maximum leading Unicode code points retained by the pruner.",
    ));
    properties.push(integer_property(
        "tail-chars",
        1,
        Some(MAX_SAFE_INTEGER),
        1_024,
        "Maximum trailing Unicode code points retained by the pruner.",
    ));
    properties.push(optional_integer_property(
        "max-inline-tokens",
        0,
        "Maximum estimated tokens in a retained result; omission disables spill retention.",
    ));
    properties.push(optional_string_property(
        "spill-root",
        "Root directory for spill files; omission uses a private per-process temp directory.",
    ));
    properties.push(integer_property(
        "cleanup-period-days",
        0,
        Some(MAX_SAFE_INTEGER),
        30,
        "Age in days after which a spill file is eligible for the startup cleanup sweep; 0 disables cleanup.",
    ));
    object(properties)
}

/// The nine compaction policy fields shared by the top-level defaults and
/// each exact-target override (the dsh `CompactionPolicyConfig` fields; the
/// schemastery declares no defaults — resolution owns them).
pub(super) fn compaction_policy_properties() -> Vec<Property> {
    vec![
        optional_unbounded_number_property(
            "threshold-ratio",
            "Window fraction for pressure; capped at context window minus reserved output and headroom tokens. Defaults to 0.8.",
        ),
        optional_integer_property(
            "headroom-tokens",
            0,
            "Additional pressure headroom beyond the routed output reservation. Non-negative integer; defaults to 65536.",
        ),
        optional_unbounded_number_property(
            "retain-ratio",
            "Recent context retained as a fraction of context window minus reserved output tokens. Defaults to 0.16.",
        ),
        optional_integer_property(
            "retain-tokens",
            0,
            "Absolute recent-context budget; mutually exclusive with retain-ratio.",
        ),
        optional_string_property(
            "summarization-provider",
            "Summary provider; set together with summarization-model, or inherit the conversation target.",
        ),
        optional_string_property(
            "summarization-model",
            "Summary model; set together with summarization-provider, or inherit the conversation target.",
        ),
        optional_integer_property(
            "max-tokens",
            1,
            "Provider generation cap for summarization. Defaults to the resolved headroom; an explicit cap must be positive.",
        ),
        optional_integer_property(
            "compaction-retries",
            0,
            "Extra attempts after the first compaction when pressure remains above threshold. Defaults to 1.",
        ),
        optional_integer_property(
            "max-overflow-retries",
            0,
            "Maximum retries after canonical context overflow; 0 disables recovery. Defaults to 1.",
        ),
    ]
}
