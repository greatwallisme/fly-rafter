use super::{
    MAX_SAFE_INTEGER, integer_property, object, optional_string_property,
    required_integer_property, required_string_property, string_property,
};
use crate::schema::Property;
use crate::schema::Schema;

/// One optional integer property with an explicit default and no upper bound
/// helper (the dsh `z.natural().min(...).default(...)` rows).
fn natural_property(name: &str, min: i64, default: i64, description: &str) -> Property {
    integer_property(name, min, Some(MAX_SAFE_INTEGER), default, description)
}

/// The `fr-office-kit` declaration (dsh `dsh-office-kit` Config 1:1,
/// kebab-case keys): admission, output store, deadline, input/output,
/// archive/font bounds, renderer order, and Poppler executables.
pub(super) fn office_kit_row() -> Schema {
    let renderer_enum = Schema::String {
        candidates: vec!["libreoffice".to_owned(), "poppler".to_owned()],
        default: None,
        description: None,
    };
    let renderer_array = |name: &str, default: serde_json::Value, description: &str| Property {
        name: name.to_owned(),
        required: false,
        schema: Schema::Array {
            items: Box::new(renderer_enum.clone()),
            default: Some(default),
            description: Some(description.to_owned()),
        },
    };
    let mut properties = office_kit_limits();
    properties.extend(office_kit_media_limits());
    properties.extend([
        Property {
            name: "font-directories".to_owned(),
            required: false,
            schema: Schema::Array {
                items: Box::new(Schema::String {
                    candidates: Vec::new(),
                    default: None,
                    description: None,
                }),
                default: None,
                description: Some(
                    "Absolute font roots; omission uses the Kit platform defaults.".to_owned(),
                ),
            },
        },
        Property {
            name: "font-fallbacks".to_owned(),
            required: false,
            schema: Schema::Array {
                items: Box::new(font_fallback_group()),
                default: None,
                description: Some(
                    "Ordered font-family preference groups; each group needs at least two names."
                        .to_owned(),
                ),
            },
        },
    ]);
    properties.extend(office_kit_font_limits());
    properties.extend([
        Property {
            name: "renderers".to_owned(),
            required: false,
            schema: object(vec![
                renderer_array(
                    "office",
                    serde_json::json!(["libreoffice"]),
                    "Renderer order for non-PDF inputs; excludes poppler.",
                ),
                renderer_array(
                    "pdf",
                    serde_json::json!(["poppler", "libreoffice"]),
                    "Renderer order for PDF inputs.",
                ),
            ]),
        },
        Property {
            name: "poppler".to_owned(),
            required: false,
            schema: object(vec![
                Property {
                    name: "pdftoppm".to_owned(),
                    required: false,
                    schema: Schema::String {
                        candidates: Vec::new(),
                        default: Some("pdftoppm".to_owned()),
                        description: Some(
                            "`pdftoppm` executable: a bare PATH name or an absolute path."
                                .to_owned(),
                        ),
                    },
                },
                Property {
                    name: "pdfinfo".to_owned(),
                    required: false,
                    schema: Schema::String {
                        candidates: Vec::new(),
                        default: Some("pdfinfo".to_owned()),
                        description: Some(
                            "`pdfinfo` executable: a bare PATH name or an absolute path."
                                .to_owned(),
                        ),
                    },
                },
            ]),
        },
    ]);
    object(properties)
}

/// Admission, cache, deadline and size limits of `office-kit`.
fn office_kit_limits() -> Vec<Property> {
    vec![
        natural_property(
            "max-concurrent-conversions",
            1,
            2,
            "Maximum simultaneous conversions.",
        ),
        natural_property(
            "max-queued-jobs",
            1,
            8,
            "Maximum metadata-only jobs awaiting admission.",
        ),
        natural_property(
            "max-readers",
            1,
            32,
            "Maximum outstanding conversion readers.",
        ),
        natural_property(
            "max-source-bytes",
            1,
            104_857_600,
            "Maximum reserved bytes across admitted source reads.",
        ),
        natural_property(
            "max-background-conversions",
            0,
            1,
            "Maximum concurrent background jobs; zero refuses speculative work.",
        ),
        natural_property(
            "max-cached-entries",
            1,
            8,
            "Maximum retained content-addressed outputs.",
        ),
        natural_property(
            "max-cached-bytes",
            1,
            134_217_728,
            "Maximum retained output bytes.",
        ),
        natural_property(
            "max-source-entries",
            1,
            64,
            "Maximum retained source-version aliases.",
        ),
        optional_string_property(
            "output-directory",
            "Absolute directory for converted and recalculated files; omitted uses `<FR_HOME>/office-kit/outputs`.",
        ),
        natural_property(
            "output-retention-ms",
            1,
            86_400_000,
            "Milliseconds a converted or recalculated file is kept.",
        ),
        natural_property(
            "max-output-store-bytes",
            1,
            536_870_912,
            "Maximum bytes across retained converted and recalculated files.",
        ),
        natural_property(
            "timeout-ms",
            1,
            60_000,
            "Conversion deadline in milliseconds.",
        ),
        natural_property(
            "max-input-bytes",
            1,
            52_428_800,
            "Maximum authorized source bytes.",
        ),
        natural_property(
            "max-output-bytes",
            1,
            104_857_600,
            "Maximum complete PDF, converted, or recalculated file bytes.",
        ),
    ]
}

/// Image and archive bounds of `office-kit`.
fn office_kit_media_limits() -> Vec<Property> {
    vec![
        natural_property(
            "max-image-resolution",
            1,
            192,
            "Image resolution in DPI of PDF exports.",
        ),
        natural_property(
            "max-archive-entries",
            1,
            10_000,
            "Maximum OOXML ZIP entries.",
        ),
        natural_property(
            "max-uncompressed-bytes",
            1,
            262_144_000,
            "Maximum total declared uncompressed OOXML bytes.",
        ),
    ]
}

/// Font bounds of `office-kit`.
fn office_kit_font_limits() -> Vec<Property> {
    vec![
        natural_property(
            "max-font-files",
            1,
            20_000,
            "Maximum physical font files indexed by each converter.",
        ),
        natural_property(
            "max-font-file-bytes",
            1,
            268_435_456,
            "Maximum individual font-file bytes.",
        ),
        natural_property(
            "max-loaded-font-bytes",
            1,
            536_870_912,
            "Maximum original font bytes loaded for a conversion.",
        ),
    ]
}

/// One font-family fallback group (array of names).
fn font_fallback_group() -> Schema {
    Schema::Array {
        items: Box::new(Schema::String {
            candidates: Vec::new(),
            default: None,
            description: None,
        }),
        default: None,
        description: None,
    }
}

/// The `fr-tool-document` declaration (dsh `dsh-tool-document` Config 1:1,
/// kebab-case keys): activation skills and render bounds.
pub(super) fn tool_document_row() -> Schema {
    object(vec![
        Property {
            name: "activation-skills".to_owned(),
            required: false,
            schema: Schema::Array {
                items: Box::new(Schema::String {
                    candidates: Vec::new(),
                    default: None,
                    description: None,
                }),
                default: Some(serde_json::json!(["office"])),
                description: Some(
                    "Skill names whose successful loading admits the three Office tools."
                        .to_owned(),
                ),
            },
        },
        natural_property("max-images", 1, 20, "Maximum images one render returns."),
        natural_property(
            "max-image-pixels",
            1,
            8_388_608,
            "Maximum pixels of each image.",
        ),
        natural_property(
            "max-image-dimension",
            1,
            8192,
            "Maximum width and height of each image.",
        ),
        natural_property(
            "max-image-bytes",
            1,
            33_554_432,
            "Maximum PNG bytes across all images of one render.",
        ),
    ])
}

/// The `fr-skill-office` declaration (dsh `dsh-skill-office` Config 1:1,
/// kebab-case keys): the asset root override and Python environment.
pub(super) fn skill_office_row() -> Schema {
    object(vec![
        optional_string_property(
            "asset-root",
            "Absolute assets directory containing the `office` skill folder; omitted uses the packaged asset.",
        ),
        string_property(
            "python-environment",
            &["workspace-dependencies", "user"],
            "workspace-dependencies",
            "Python environment named at the end of the office skill.",
        ),
    ])
}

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
            3_000,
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

/// The `fr-exec-host-policy` declaration (dsh `dsh-exec-host-policy`
/// Config subset implemented by the fr switch-style carrier).
pub(super) fn exec_host_policy_row() -> Schema {
    object(vec![
        string_property(
            "style",
            &["switch"],
            "switch",
            "Host-selection style (the fr carrier implements switch only).",
        ),
        optional_string_property(
            "local-alias",
            "Model-facing alias of the local machine; defaults to local.",
        ),
    ])
}
