use super::{
    MAX_SAFE_INTEGER, MAX_TIMER_DELAY_MS_I64, boolean_default_property, integer_property,
    number_property, object, optional_string_property, required_string_property, string_property,
};
use crate::schema::Property;
use crate::schema::Schema;

/// The `fr-working-directory` declaration (dsh
/// `session/working-directory` Config 1:1): the one optional
/// deployment fallback directory (dsh `defaultDirectory`, kebab-case;
/// the dsh constructor validates absolute at runtime). The activation
/// row reaches `setup` since ABI v7; the plugin currently reads only
/// the omitted-value default (`process.cwd()`), so this rail documents
/// the surface and rejects foreign keys at assembly until the row
/// reader lands (historical storage-working-directory review P1 #11).
pub(super) fn working_directory_row() -> Schema {
    object(vec![
        optional_string_property(
            "default-directory",
            "Absolute execution-world fallback directory; omitted values use the launch directory.",
        ),
        boolean_default_property(
            "required",
            true,
            "Keep the directory context when optional runtime context is suppressed. Defaults to true.",
        ),
    ])
}

/// The `fr-time-context` declaration (the dsh `dsh-time-context` Config
/// 1:1, `packages/context/time-context/src/index.ts`): the fallback display
/// zone and the durable-injection interval. Both keys are optional; the
/// defaults live in the row so a composed row without a config still
/// resolves to the dsh behaviour (process zone, ten minutes).
///
/// `refresh-interval-ms` is declared as a number with a `0` floor: dsh
/// accepts any non-negative safe integer, and `0` is the documented
/// "inject at every eligible step" value. The safe-integer ceiling is
/// enforced by the activation (the dsh `Number.isSafeInteger` check),
/// not by the rail, because the rail's number domain is f64.
pub(super) fn time_context_row() -> Schema {
    object(vec![
        optional_string_property(
            "time-zone",
            "Fallback display zone when the open turn has no unique browser zone; omitted uses the process zone.",
        ),
        number_property(
            "refresh-interval-ms",
            Some(0.0),
            None,
            600_000.0,
            "Minimum milliseconds between durable injections in one session; 0 injects at every eligible step.",
        ),
    ])
}

/// The `fr-tools` row (dsh `dsh-tools` Config): the presentation mode and
/// the PTC sub-call concurrency cap.
pub(super) fn tools_row() -> Schema {
    object(vec![
        string_property(
            "mode",
            &["native", "ptc"],
            "native",
            "Model presentation: every visible schema, or only run_code plus the generated SDK prompt.",
        ),
        integer_property(
            "max-parallel-sub-calls",
            1,
            Some(MAX_SAFE_INTEGER),
            10,
            "Concurrency cap for a run_code program's overlapping sub-calls.",
        ),
    ])
}

/// The `fr-attachment` row (dsh `dsh-attachment-local` Config): the local
/// backend home, the image admission limits, and the normalized-image
/// store bounds the compression pipeline consumes.
pub(super) fn attachment_row() -> Schema {
    object(vec![
        optional_string_property(
            "home",
            "Explicit harness home; omitted follows FR_HOME, then ~/.fly-rafter.",
        ),
        integer_property(
            "max-image-bytes",
            1,
            Some(MAX_SAFE_INTEGER),
            20_971_520,
            "Maximum encoded bytes accepted for one submitted image.",
        ),
        integer_property(
            "max-images-per-message",
            1,
            Some(MAX_SAFE_INTEGER),
            20,
            "Maximum image count accepted in one submitted message.",
        ),
        integer_property(
            "max-message-image-bytes",
            1,
            Some(MAX_SAFE_INTEGER),
            209_715_200,
            "Maximum aggregate encoded image bytes accepted in one submitted message.",
        ),
        integer_property(
            "max-image-pixels",
            1,
            Some(MAX_SAFE_INTEGER),
            64_000_000,
            "Maximum intrinsic width multiplied by height accepted for one submitted image.",
        ),
        integer_property(
            "max-image-dimension",
            1,
            Some(MAX_SAFE_INTEGER),
            8_192,
            "Maximum intrinsic width and maximum intrinsic height accepted for one submitted image.",
        ),
        integer_property(
            "normalized-image-max-pixels",
            1,
            Some(MAX_SAFE_INTEGER),
            4_194_304,
            "Total-pixel budget of the stored normalized image.",
        ),
        integer_property(
            "normalized-image-max-dimension",
            1,
            Some(MAX_SAFE_INTEGER),
            8_192,
            "Long-edge cap of the stored normalized image.",
        ),
        integer_property(
            "normalized-image-max-bytes",
            1,
            Some(MAX_SAFE_INTEGER),
            4_194_304,
            "Encoded-byte target of the stored normalized image.",
        ),
        integer_property(
            "image-compression-concurrency",
            1,
            Some(8),
            2,
            "Maximum simultaneous native image transformations per store.",
        ),
        number_property(
            "request-image-min-shrink-factor",
            Some(1.0),
            None,
            1.1,
            "Minimum divisor of the long edge after an oversized request-image encoding; greater than one.",
        ),
        number_property(
            "request-image-byte-headroom",
            Some(0.0),
            Some(1.0),
            0.95,
            "Fraction of the hard byte limit used to estimate the next request-image size; greater than zero and at most one.",
        ),
    ])
}

/// The `fr-tool-workflow` row (dsh
/// `packages/workflow/tool-workflow` Config 1:1, keys kebab-case).
pub(super) fn tool_workflow_row() -> Schema {
    object(vec![
        string_property(
            "tool-name",
            &[],
            "workflow",
            "The model-facing tool name to register.",
        ),
        integer_property(
            "max-result-chars",
            1,
            Some(MAX_SAFE_INTEGER),
            50_000,
            "Rendered-result ceiling in characters; longer JSON is truncated with a notice.",
        ),
        boolean_default_property(
            "enable-run-in-background",
            true,
            "Expose run_in_background; disabled calls are also rejected.",
        ),
    ])
}

/// The `fr-tool-lsp` row (dsh `dsh-tool-lsp` Config): the result caps and
/// the tool-call timeout budget (the lsp tool moved to its own plugin, so
/// its config leaves the `fr-tools-builtin` namespace).
pub(super) fn tool_lsp_row() -> Schema {
    object(vec![
        number_property(
            "max-locations",
            None,
            None,
            100.0,
            "Largest number of rendered locations before an omission marker.",
        ),
        number_property(
            "max-result-chars",
            None,
            None,
            16_000.0,
            "Largest complete rendered result in characters.",
        ),
        number_property(
            "timeout-ms",
            None,
            Some(2_147_483_647.0),
            60_000.0,
            "Tool-call timeout budget in ms.",
        ),
    ])
}

/// The `fr-lsp-stdio` row (dsh `dsh-lsp-stdio` Config): the provider table,
/// each entry one local language server plus its host bounds. Kebab-case
/// keys are the dsh camelCase config keys under the naming rule; the
/// plugin re-validates at setup (dual-side check) and rejects an empty
/// table at load (the schema cannot express non-emptiness).
pub(super) fn lsp_stdio_row() -> Schema {
    let string_map = |description: &str| Schema::Dict {
        values: Box::new(Schema::String {
            candidates: Vec::new(),
            default: None,
            description: None,
        }),
        description: Some(description.to_owned()),
    };
    let server = object(vec![
        required_string_property(
            "command",
            "Executable to spawn (absolute, or resolved on PATH at load).",
        ),
        Property {
            name: "extension-to-language".to_owned(),
            required: true,
            schema: string_map("Lowercase leading-dot extension to LSP language id."),
        },
        Property {
            name: "args".to_owned(),
            required: false,
            schema: Schema::Array {
                items: Box::new(Schema::String {
                    candidates: Vec::new(),
                    default: None,
                    description: None,
                }),
                default: Some(serde_json::Value::Array(Vec::new())),
                description: Some("Arguments passed to the executable (no shell).".to_owned()),
            },
        },
        Property {
            name: "env".to_owned(),
            required: false,
            schema: string_map("Extra env vars merged on top of the scrubbed ambient env."),
        },
        Property {
            name: "initialization-options".to_owned(),
            required: false,
            schema: Schema::Any {
                description: Some("Static initialize options forwarded to the server.".to_owned()),
            },
        },
        Property {
            name: "configuration".to_owned(),
            required: false,
            schema: Schema::Any {
                description: Some(
                    "Static answer to every workspace/configuration item.".to_owned(),
                ),
            },
        },
        integer_property(
            "max-message-bytes",
            1,
            None,
            16_000_000,
            "Largest single framed message accepted from the server (bytes).",
        ),
        integer_property(
            "max-stderr-bytes",
            1,
            None,
            1_000_000,
            "Largest stderr tail retained for diagnostics (bytes).",
        ),
        integer_property(
            "max-document-bytes",
            1,
            None,
            4_000_000,
            "Largest source file this host will open (bytes).",
        ),
        integer_property(
            "shutdown-timeout-ms",
            1,
            Some(MAX_TIMER_DELAY_MS_I64),
            5_000,
            "Graceful shutdown/exit budget before escalation (ms).",
        ),
        integer_property(
            "kill-grace-ms",
            1,
            Some(MAX_TIMER_DELAY_MS_I64),
            2_000,
            "Request-cancel and SIGTERM to SIGKILL grace (ms).",
        ),
    ]);
    object(vec![Property {
        name: "servers".to_owned(),
        required: true,
        schema: Schema::Dict {
            values: Box::new(server),
            description: Some(
                "Non-empty provider-id to local server table (an empty table fails at load)."
                    .to_owned(),
            ),
        },
    }])
}
