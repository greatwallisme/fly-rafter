use super::{
    MAX_SAFE_INTEGER, boolean_default_property, integer_property, number_property, object,
    optional_string_array_property, optional_string_property, required_string_property,
    string_property,
};
use crate::schema::Properties;
use crate::schema::Property;
use crate::schema::Schema;

/// The `fr-web` declaration (appendix v3 §3/§9.2): the listener keys plus the
/// runtime keys. `host` and `port` are required (the web profile bundle
/// supplies defaults `127.0.0.1`/`3080`); an omitted `tls` serves plain HTTP,
/// and an explicit `tls` carries both material paths.
pub(super) fn web_row() -> Schema {
    let tls = Schema::Object {
        properties: Properties::try_from(vec![
            required_string_property(
                "cert-file",
                "Certificate chain file, leaf certificate first, PEM.",
            ),
            required_string_property(
                "key-file",
                "Private key file for the chain's leaf certificate, unencrypted PEM.",
            ),
        ])
        .expect("the tls group carries unique keys"),
        additional_properties: false,
        description: Some("TLS material; an explicit pair serves HTTPS.".to_owned()),
    };
    object(vec![
        required_string_property(
            "host",
            "Listen address: one concrete IPv4 or IPv6 literal of a local interface (a domain name and a wildcard address are refused).",
        ),
        Property {
            name: "port".to_owned(),
            required: true,
            schema: Schema::Integer {
                min: Some(0),
                max: Some(65_535),
                default: None,
                description: Some("Listen port; zero requests an OS-assigned port.".to_owned()),
            },
        },
        Property {
            name: "tls".to_owned(),
            required: false,
            schema: tls,
        },
        string_property(
            "compression",
            &["none", "gzip"],
            "none",
            "Response compression for socket-backed HTTP responses.",
        ),
        integer_property(
            "compression-level",
            0,
            Some(9),
            1,
            "Gzip DEFLATE level from 0 through 9.",
        ),
        integer_property(
            "compression-threshold-bytes",
            0,
            Some(MAX_SAFE_INTEGER),
            1024,
            "Minimum known response length eligible for gzip; unknown-length streams are eligible.",
        ),
        boolean_default_property(
            "open-browser",
            true,
            "Open a browser at the listening URL on startup.",
        ),
        boolean_default_property(
            "print-url",
            true,
            "Print the URL line after the composition settles.",
        ),
        optional_string_property(
            "public-url",
            "Advertised root URL; absent uses the listener's origin.",
        ),
        boolean_default_property(
            "surface-context",
            true,
            "Contribute the runtime surface context.",
        ),
    ])
}

/// The `fr-web-connection` declaration (appendix v3 §9.2): the trust fence's
/// `trusted-hosts`, the cookie lifetime, the `/api` body cap, and the recovery
/// timing injected into the served page.
pub(super) fn web_gateway_row() -> Schema {
    object(vec![
        integer_property(
            "websocket-heartbeat-interval-ms",
            1,
            Some(MAX_SAFE_INTEGER),
            2_000,
            "Interval between WebSocket Ping control frames in milliseconds.",
        ),
        integer_property(
            "stream-inbox-bytes",
            1,
            Some(MAX_SAFE_INTEGER),
            262_144,
            "Buffered uplink frame bytes one logical stream may hold before it fails with gateway/uplink-overflow.",
        ),
    ])
}

pub(super) fn web_connection_row() -> Schema {
    let recovery = Schema::Object {
        properties: Properties::try_from(vec![
            integer_property(
                "backoff-base-ms",
                0,
                Some(MAX_SAFE_INTEGER),
                500,
                "Initial reconnect backoff in milliseconds.",
            ),
            integer_property(
                "backoff-factor",
                1,
                Some(100),
                2,
                "Exponential backoff factor between reconnect attempts.",
            ),
            integer_property(
                "backoff-max-ms",
                0,
                Some(MAX_SAFE_INTEGER),
                10_000,
                "Ceiling for the reconnect backoff in milliseconds.",
            ),
            integer_property(
                "generation-ready-warn-ms",
                0,
                Some(MAX_SAFE_INTEGER),
                3_000,
                "Delay before warning that a new client generation is not ready (it never cancels).",
            ),
            integer_property(
                "generation-ready-timeout-ms",
                0,
                Some(MAX_SAFE_INTEGER),
                15_000,
                "Deadline for a new client generation to become ready before aborting.",
            ),
        ])
        .expect("the recovery group carries unique keys"),
        additional_properties: false,
        description: Some("Browser reconnect timing injected into the served page.".to_owned()),
    };
    object(vec![
        optional_string_array_property(
            "trusted-hosts",
            "Non-loopback authorities this deployment serves (exact host:port, or port-less host on any port); loopback and the bind literal are always accepted.",
        ),
        integer_property(
            "cookie-max-age-days",
            1,
            Some(MAX_SAFE_INTEGER),
            30,
            "Absolute browser and API cookie lifetime in days.",
        ),
        integer_property(
            "max-request-body-bytes",
            1,
            Some(MAX_SAFE_INTEGER),
            314_572_800,
            "Maximum buffered JSON body for every /api request (300 MiB default).",
        ),
        Property {
            name: "recovery".to_owned(),
            required: false,
            schema: recovery,
        },
    ])
}

/// The `fr-webhook` row: dsh `WebhookRuntime` has no Config schema; the fr
/// rail accepts only the empty object so the loader's config validation and
/// catalog both carry the row without inventing keys.
pub(super) fn webhook_row() -> Schema {
    object(vec![])
}

/// The `fr-webhook-github` row (dsh
/// `@deepseek-ai/dsh-webhook-github` Config 1:1, keys kebab-case).
pub(super) fn webhook_github_row() -> Schema {
    object(vec![
        required_string_property(
            "source",
            "Non-empty trimmed adapter instance name carried to rules.",
        ),
        required_string_property(
            "path",
            "Exact absolute non-root route pathname without trailing slash, query, or fragment.",
        ),
        required_string_property(
            "secret-env",
            "Credential reference holding the GitHub webhook secret.",
        ),
        Property {
            name: "max-body-bytes".to_owned(),
            required: true,
            schema: Schema::Integer {
                min: Some(1),
                max: Some(9_007_199_254_740_991),
                default: None,
                description: Some(
                    "Positive raw request-body byte ceiling (safe-integer maximum).".to_owned(),
                ),
            },
        },
    ])
}

/// The `fr-hooks-claude-code` row (dsh
/// `@deepseek-ai/dsh-hooks-claude-code` Config 1:1, keys kebab-case).
pub(super) fn hooks_claude_code_row() -> Schema {
    object(vec![
        required_string_property(
            "config-path",
            "Path to a Claude Code hooks.json or a settings file whose hooks key holds the config.",
        ),
        optional_string_property(
            "plugin-root",
            "Replaces ${CLAUDE_PLUGIN_ROOT} in command strings.",
        ),
        optional_string_property(
            "project-dir",
            "Replaces ${CLAUDE_PROJECT_DIR} in command strings and is exported as CLAUDE_PROJECT_DIR.",
        ),
        number_property(
            "default-timeout-ms",
            None,
            None,
            600_000.0,
            "Default per-hook timeout in milliseconds when a hook sets none.",
        ),
        number_property(
            "stderr-summary-max-chars",
            None,
            None,
            500.0,
            "Character cap for the hook/result event's persisted stderr summary.",
        ),
    ])
}

/// The `fr-hooks-codex` row (dsh `@deepseek-ai/dsh-hooks-codex` Config 1:1,
/// keys kebab-case).
pub(super) fn hooks_codex_row() -> Schema {
    object(vec![
        required_string_property("config-path", "Path to a Codex hooks.json."),
        string_property(
            "model",
            &[],
            "",
            "The model name stamped on every hook payload.",
        ),
        number_property(
            "default-timeout-ms",
            None,
            None,
            600_000.0,
            "Default per-hook timeout in milliseconds when a hook sets none.",
        ),
        number_property(
            "stderr-summary-max-chars",
            None,
            None,
            500.0,
            "Character cap for the hook/result event's persisted stderr summary.",
        ),
    ])
}
