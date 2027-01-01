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
        Property {
            name: "additional-writable-roots".to_owned(),
            required: false,
            schema: Schema::Array {
                items: Box::new(Schema::String {
                    candidates: Vec::new(),
                    default: None,
                    description: None,
                }),
                default: None,
                description: Some(
                    "Additional physical absolute directories workspace-write may also write under (the dsh additionalWritableRoots; headless --add-dir feeds it through the expression subset)."
                        .to_owned(),
                ),
            },
        },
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
        boolean_default_property(
            "retain-on-archive",
            false,
            "Keep every checkout when its Session is archived.",
        ),
        string_property(
            "directory",
            &[],
            ".agents/worktrees",
            "Relative checkout pool inside the source repository.",
        ),
        string_property(
            "name-prefix",
            &[],
            "dsh-",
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

/// The compaction policy fields shared by the top-level defaults and
/// each exact-target override (the dsh `CompactionPolicyConfig` fields; the
/// schemastery declares no defaults — resolution owns them).
pub(super) fn compaction_policy_properties() -> Vec<Property> {
    vec![
        optional_unbounded_number_property(
            "threshold-ratio",
            "Window fraction for pressure; capped at context window minus headroom tokens. Defaults to 0.9.",
        ),
        optional_integer_property(
            "headroom-tokens",
            0,
            "Tokens of the context window the pressure trigger keeps free. Non-negative integer; defaults to 32768.",
        ),
        optional_boolean_property(
            "retain-tail",
            "Keep the newest messages after the checkpoint; false records them in the checkpoint as text. Defaults to false.",
        ),
        optional_unbounded_number_property(
            "retain-ratio",
            "With retain-tail: recent context retained as a fraction of context window minus reserved output tokens. Defaults to 0.16.",
        ),
        optional_integer_property(
            "retain-tokens",
            0,
            "With retain-tail: absolute recent-context budget; mutually exclusive with retain-ratio.",
        ),
        optional_unbounded_number_property(
            "quote-ratio",
            "Without retain-tail: window fraction capping the quoted dialogue; the smaller of this and quote-tokens applies. Defaults to 0.16.",
        ),
        optional_integer_property(
            "quote-tokens",
            0,
            "Without retain-tail: absolute cap on the quoted dialogue; 0 omits it. Defaults to 32768.",
        ),
        optional_boolean_property(
            "quote-before-summary",
            "Without retain-tail: place the quoted dialogue before the summary instead of after it. Defaults to false.",
        ),
        optional_boolean_property(
            "include-failed-tool-calls",
            "Without retain-tail: record a tool call whose result is an error, with that result as [Tool error]. Defaults to false.",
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
            "Provider generation cap for summarization. Defaults to a configured headroom-tokens, otherwise 65536; an explicit cap must be positive.",
        ),
        optional_integer_property(
            "min-summary-tokens",
            1,
            "Smallest output cap a summary request is sent with. Defaults to 16384, or max-tokens when lower; an explicit value must be positive and at most max-tokens.",
        ),
        optional_integer_property(
            "max-summary-omissions",
            0,
            "Most times one compaction drops its oldest messages from a summary request that did not fit; 0 never drops. Defaults to 3.",
        ),
        group_property(
            "summary-tool-result-limits",
            "Budgets for cutting long tool arguments and results in the recent messages a checkpoint records, and long tool results in a summary request that did not fit.",
            vec![
                optional_integer_property(
                    "threshold-chars",
                    1,
                    "Text length above which the middle of a result is cut. Positive integer.",
                ),
                optional_integer_property(
                    "head-chars",
                    0,
                    "Leading characters kept. Non-negative integer.",
                ),
                optional_integer_property(
                    "tail-chars",
                    0,
                    "Trailing characters kept. Non-negative integer; head, the cut marker, and tail must fit threshold-chars.",
                ),
            ],
        ),
        optional_integer_property(
            "max-pressure-failures",
            1,
            "Consecutive failed step-boundary compactions on one routed model before steps stop requesting summaries. Defaults to 3.",
        ),
        optional_integer_property(
            "max-overflow-retries",
            0,
            "Maximum retries after canonical context overflow; 0 disables recovery. Defaults to 1.",
        ),
    ]
}

/// The `fr-session-search-sqlite` row (dsh `session-search-sqlite` Config
/// 1:1, kebab-case keys): the disposable FTS5 index location, field
/// extraction switches and byte caps, ranking weights, result bounds, and
/// indexing pace.
pub(super) fn session_search_row() -> Schema {
    let mut properties = vec![
        optional_string_property(
            "index-path",
            "Fixed index file, or `:memory:`; omission shares a cache by store and extraction settings.",
        ),
        string_property(
            "journal-mode",
            &["wal", "delete", "truncate", "persist"],
            "wal",
            "SQLite journal mode of the index.",
        ),
    ];
    properties.extend(session_search_extraction_properties());
    properties.extend(session_search_ranking_properties());
    properties.extend(session_search_pacing_properties());
    object(properties)
}

/// The field-extraction switches and byte caps of the search row.
fn session_search_extraction_properties() -> Vec<Property> {
    let fields = [
        "title",
        "prompt",
        "response",
        "thinking",
        "tool-call",
        "tool-result",
    ];
    vec![
        boolean_default_property(
            "index-thinking",
            true,
            "Index assistant reasoning so `thinking` is searchable.",
        ),
        boolean_default_property(
            "index-tool-results",
            false,
            "Index tool result text so `tool-result` is searchable.",
        ),
        integer_property(
            "max-tool-call-bytes",
            0,
            Some(1_048_576),
            1_048_576,
            "UTF-8 bytes of tool-call arguments kept per call; `0` keeps all.",
        ),
        integer_property(
            "max-tool-result-bytes",
            0,
            Some(1_048_576),
            4096,
            "UTF-8 bytes of tool-result text kept per result; `0` keeps all.",
        ),
        integer_property(
            "max-message-bytes",
            0,
            Some(1_048_576),
            1_048_576,
            "UTF-8 bytes of each prompt, response, or reasoning text kept; `0` keeps all.",
        ),
        Property {
            name: "default-fields".to_owned(),
            required: false,
            schema: Schema::Array {
                items: Box::new(Schema::String {
                    candidates: fields.iter().map(|field| (*field).to_owned()).collect(),
                    default: None,
                    description: None,
                }),
                default: Some(serde_json::json!([
                    "title",
                    "prompt",
                    "response",
                    "thinking",
                    "tool-call"
                ])),
                description: Some(
                    "Fields searched when a query omits `fields`; unindexed entries are dropped."
                        .to_owned(),
                ),
            },
        },
    ]
}

/// The ranking weights, result bounds, and excerpt size of the search row.
fn session_search_ranking_properties() -> Vec<Property> {
    vec![
        group_property(
            "weights",
            "Relative ranking weight of each field.",
            vec![
                number_property("title", Some(0.0), None, 4.0, "Weight of title matches."),
                number_property(
                    "prompt",
                    Some(0.0),
                    None,
                    3.0,
                    "Weight of text the user sent.",
                ),
                number_property(
                    "response",
                    Some(0.0),
                    None,
                    2.0,
                    "Weight of assistant response text.",
                ),
                number_property(
                    "thinking",
                    Some(0.0),
                    None,
                    1.0,
                    "Weight of assistant reasoning.",
                ),
                number_property(
                    "tool-call",
                    Some(0.0),
                    None,
                    1.5,
                    "Weight of tool names and arguments.",
                ),
                number_property(
                    "tool-result",
                    Some(0.0),
                    None,
                    0.5,
                    "Weight of tool result text.",
                ),
            ],
        ),
        integer_property(
            "default-limit",
            1,
            Some(MAX_SAFE_INTEGER),
            20,
            "Hits returned when a query omits `limit`.",
        ),
        integer_property("max-limit", 1, Some(1000), 100, "Largest accepted `limit`."),
        integer_property(
            "snippet-chars",
            16,
            Some(4096),
            160,
            "Excerpt length in Unicode code points.",
        ),
        integer_property(
            "candidate-window",
            1,
            Some(1_000_000),
            1024,
            "Texts one window of a scan for short non-CJK terms verifies.",
        ),
        integer_property(
            "candidate-limit",
            1,
            Some(10_000_000),
            4096,
            "Newest candidate texts one cross-session search ranks together.",
        ),
        integer_property(
            "candidate-depth",
            1,
            Some(10_000_000),
            65_536,
            "Candidate texts one cross-session search verifies at most.",
        ),
    ]
}

/// The indexing pace, buffering, compression, and lock settings of the
/// search row.
fn session_search_pacing_properties() -> Vec<Property> {
    vec![
        integer_property(
            "refresh-interval-ms",
            0,
            Some(604_800_000),
            86_400_000,
            "Minimum milliseconds between fallback full-store reconciliations.",
        ),
        integer_property(
            "active-search-refresh-ms",
            0,
            Some(604_800_000),
            5_000,
            "Shorter minimum milliseconds between background reconciliations while search is actively used.",
        ),
        integer_property(
            "build-sessions",
            1,
            Some(10_000),
            2,
            "Sessions one build slice reads before yielding.",
        ),
        integer_property(
            "build-slice-ms",
            0,
            Some(60_000),
            50,
            "Milliseconds of indexing after which one build slice stops.",
        ),
        integer_property(
            "query-wait-ms",
            0,
            Some(60_000),
            250,
            "Milliseconds a query waits for indexing before answering from the part already indexed.",
        ),
        integer_property(
            "background-pause-ms",
            0,
            Some(60_000),
            5,
            "Minimum pause in milliseconds between background indexing slices.",
        ),
        number_property(
            "warmup-cooldown-multiplier",
            Some(0.0),
            Some(20.0),
            3.0,
            "Rest-to-work multiplier applied to warmup slice duration.",
        ),
        integer_property(
            "max-warmup-pause-ms",
            1,
            Some(60_000),
            2_000,
            "Maximum adaptive pause in milliseconds between two warmup slices.",
        ),
        integer_property(
            "warmup-delay-ms",
            0,
            Some(300_000),
            5_000,
            "Milliseconds after startup before warmup indexing begins.",
        ),
        boolean_default_property(
            "warmup",
            true,
            "Index in the background after startup instead of waiting for the first query.",
        ),
        integer_property(
            "max-live-buffer-events",
            1,
            Some(1_000_000),
            10_000,
            "Searchable live events one session buffers before falling back to persistence reads.",
        ),
        integer_property(
            "compress-doc-bytes",
            0,
            Some(1_048_576),
            2048,
            "Minimum UTF-8 byte length of stored doc text compressed as Zstandard.",
        ),
        integer_property(
            "busy-timeout-ms",
            0,
            Some(60_000),
            5_000,
            "Milliseconds SQLite waits on a concurrent index lock before failing.",
        ),
    ]
}
