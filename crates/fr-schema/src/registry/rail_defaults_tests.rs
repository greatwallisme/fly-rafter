use super::lookup;
use crate::schema::{Schema, to_json_schema, validate};

fn violations(schema: &Schema, value: &serde_json::Value) -> usize {
    validate(schema, value).len()
}

fn defaults(schema: &Schema) -> serde_json::Value {
    let projected = to_json_schema(schema);
    projected
        .pointer("/anyOf/0/properties")
        .cloned()
        .expect("the projection carries properties")
}

fn default_of(schema: &Schema, key: &str) -> serde_json::Value {
    defaults(schema)
        .get(key)
        .unwrap_or_else(|| panic!("projection carries {key}"))
        .get("default")
        .cloned()
        .unwrap_or(serde_json::Value::Null)
}

fn names(schema: &Schema) -> Vec<String> {
    let Schema::Object { properties, .. } = schema else {
        panic!("the rail declaration is an object");
    };
    properties
        .iter()
        .map(|property| property.name.clone())
        .collect()
}

#[test]
fn agent_loop_config_pins_the_parallel_cap() {
    let schema = lookup("fr-agent-loop").expect("the agent-loop declaration");
    assert_eq!(
        names(schema),
        vec![
            "max-parallel-tool-calls",
            "agents",
            "configured-agent-identities"
        ]
    );
    assert_eq!(
        default_of(schema, "max-parallel-tool-calls"),
        serde_json::json!(10)
    );
    assert_eq!(violations(schema, &serde_json::json!({})), 0);
    assert!(
        violations(schema, &serde_json::json!({"max-parallel-tool-calls": 0})) > 0,
        "a zero cap is below the minimum"
    );
    assert!(
        violations(schema, &serde_json::json!({"maxParallelToolCalls": 4})) > 0,
        "the rail spells keys in kebab-case"
    );
}

#[test]
fn agent_loop_config_pins_the_agents_row() {
    let schema = lookup("fr-agent-loop").expect("the agent-loop declaration");
    assert_eq!(default_of(schema, "agents"), serde_json::json!([]));
    let full = serde_json::json!({
        "agents": [{
            "id": "worker",
            "session-id": "exact-1",
            "provider": "deepseek-official",
            "model": "deepseek-flash",
            "reasoning-effort": "high",
            "max-tokens": 8192,
            "cwd": "/tmp/w",
            "resume-session-id": "other"
        }]
    });
    assert_eq!(
        violations(schema, &full),
        0,
        "the full entry shape conforms"
    );
    assert!(
        violations(
            schema,
            &serde_json::json!({"agents": [{"session-id": "x"}]})
        ) > 0,
        "id is the one required entry key"
    );
    assert!(
        violations(
            schema,
            &serde_json::json!({"agents": [{"id": "w", "sessionId": "x"}]})
        ) > 0,
        "entry keys stay kebab-case"
    );
    assert!(
        violations(
            schema,
            &serde_json::json!({"agents": [{"id": "w", "extra": 1}]})
        ) > 0,
        "unknown entry keys are rejected"
    );
    assert!(
        violations(
            schema,
            &serde_json::json!({"agents": [{"id": "w", "max-tokens": 0}]})
        ) > 0,
        "max-tokens keeps the positive-safe-integer floor"
    );
    assert!(
        violations(
            schema,
            &serde_json::json!({"agents": [{"id": "w", "max-tokens": 1.5}]})
        ) > 0,
        "max-tokens is an integer"
    );
    assert!(
        violations(schema, &serde_json::json!({"agents": {}})) > 0,
        "agents is an array"
    );
    let identities = serde_json::json!({
        "configured-agent-identities": {"worker": {"id": "exact-1", "resume": true}}
    });
    assert_eq!(violations(schema, &identities), 0);
    assert!(
        violations(
            schema,
            &serde_json::json!({"configured-agent-identities": {"worker": {"id": "e"}}})
        ) > 0,
        "resume is required on every launcher identity"
    );
    assert!(
        violations(
            schema,
            &serde_json::json!({"configured-agent-identities": {"worker": {"resume": false}}})
        ) > 0,
        "the exact session id is required"
    );
}

#[test]
fn credentials_local_config_pins_the_document_and_watch_rows() {
    let schema = lookup("fr-credentials-local").expect("the credentials-local declaration");
    assert_eq!(
        names(schema),
        vec![
            "path",
            "dsh-home",
            "watch",
            "debounce-ms",
            "launch-environment"
        ]
    );
    assert_eq!(default_of(schema, "watch"), serde_json::json!(true));
    assert_eq!(default_of(schema, "debounce-ms"), serde_json::json!(100));
    assert_eq!(violations(schema, &serde_json::json!({})), 0);
    let full = serde_json::json!({
        "path": "/home/u/.fly-rafter/.credentials.yaml",
        "dsh-home": "/home/u/.fly-rafter",
        "watch": false,
        "debounce-ms": 250,
        "launch-environment": {
            "process": {"A": "x"},
            "project": {"B": "y"},
            "user": {"C": "z"}
        }
    });
    assert_eq!(violations(schema, &full), 0, "the full row shape conforms");
    assert!(
        violations(schema, &serde_json::json!({"debounce-ms": -1})) > 0,
        "the settle window keeps the zero floor"
    );
    assert!(
        violations(schema, &serde_json::json!({"debounceMs": 100})) > 0,
        "the rail spells keys in kebab-case"
    );
    assert!(
        violations(
            schema,
            &serde_json::json!({"launch-environment": {"process": {"A": 1}}})
        ) > 0,
        "layer values are strings"
    );
    assert!(
        violations(
            schema,
            &serde_json::json!({"launch-environment": {"foreign": {}}})
        ) > 0,
        "the launch snapshot has exactly three layers"
    );
}

#[test]
fn system_prompt_config_pins_the_presentation_and_instruction_bounds() {
    let schema = lookup("fr-system-prompt").expect("the system-prompt declaration");
    assert_eq!(
        names(schema),
        vec![
            "include-harness-identity",
            "include-runtime-context",
            "persona-prefix",
            "persona-suffix",
            "tool-order",
            "project-root-markers",
            "max-bytes",
            "max-source-bytes",
        ]
    );
    assert_eq!(
        violations(
            schema,
            &serde_json::json!({
                "persona-prefix": "P: ",
                "persona-suffix": " :S",
                "tool-order": ["read_file", "<unlisted-tools>"],
            })
        ),
        0,
        "the presentation keys validate"
    );
    assert_eq!(
        default_of(schema, "include-harness-identity"),
        serde_json::json!(true)
    );
    assert_eq!(
        default_of(schema, "include-runtime-context"),
        serde_json::json!(true)
    );
    assert_eq!(default_of(schema, "max-bytes"), serde_json::json!(65_536.0));
    assert_eq!(
        violations(
            schema,
            &serde_json::json!({
                "project-root-markers": [".git"],
                "max-bytes": 4_096,
                "max-source-bytes": 1_024,
            })
        ),
        0
    );
    assert!(violations(schema, &serde_json::json!({"project-root-markers": ".git"})) > 0);
    assert!(
        violations(
            schema,
            &serde_json::json!({"includeHarnessIdentity": false})
        ) > 0,
        "the rail spells keys in kebab-case"
    );
}

#[test]
fn tools_config_pins_mode_and_sub_call_cap() {
    let schema = lookup("fr-tools").expect("the tools declaration");
    assert_eq!(names(schema), vec!["mode", "max-parallel-sub-calls"]);
    assert_eq!(default_of(schema, "mode"), serde_json::json!("native"));
    assert_eq!(
        default_of(schema, "max-parallel-sub-calls"),
        serde_json::json!(10)
    );
    assert_eq!(
        violations(schema, &serde_json::json!({})),
        0,
        "the omitted presentation defaults to native"
    );
    assert_eq!(
        violations(
            schema,
            &serde_json::json!({"mode": "ptc", "max-parallel-sub-calls": 1})
        ),
        0
    );
    assert!(violations(schema, &serde_json::json!({"mode": "other"})) > 0);
    assert!(violations(schema, &serde_json::json!({"max-parallel-sub-calls": 0})) > 0);
}

#[test]
fn attachment_config_pins_the_image_limits() {
    let schema = lookup("fr-attachment").expect("the attachment declaration");
    assert_eq!(
        names(schema),
        vec![
            "home",
            "max-image-bytes",
            "max-images-per-message",
            "max-message-image-bytes",
            "max-image-pixels",
            "max-image-dimension",
            "normalized-image-max-pixels",
            "normalized-image-max-dimension",
            "normalized-image-max-bytes",
            "image-compression-concurrency",
        ]
    );
    for (key, expected) in [
        ("max-image-bytes", 20_971_520),
        ("max-images-per-message", 20),
        ("max-message-image-bytes", 209_715_200),
        ("max-image-pixels", 64_000_000),
        ("max-image-dimension", 8_192),
        ("normalized-image-max-pixels", 4_194_304),
        ("normalized-image-max-dimension", 8_192),
        ("normalized-image-max-bytes", 4_194_304),
        ("image-compression-concurrency", 2),
    ] {
        assert_eq!(
            default_of(schema, key),
            serde_json::json!(expected),
            "{key}"
        );
    }
    assert_eq!(
        violations(
            schema,
            &serde_json::json!({
                "home": "/srv/frhome",
                "max-image-bytes": 1_024,
            })
        ),
        0
    );
    assert!(violations(schema, &serde_json::json!({"max-image-bytes": 0})) > 0);
    assert!(violations(schema, &serde_json::json!({"maxImageBytes": 1_024})) > 0);
}

#[test]
fn approval_config_pins_the_policy() {
    let schema = lookup("fr-approval").expect("the approval declaration");
    assert_eq!(names(schema), vec!["policy"]);
    assert_eq!(violations(schema, &serde_json::json!({})), 0);
    assert_eq!(
        violations(schema, &serde_json::json!({"policy": "never"})),
        0
    );
    assert!(
        violations(schema, &serde_json::json!({"policy": "sometimes"})) > 0,
        "the policy vocabulary is closed"
    );
    assert!(
        violations(schema, &serde_json::json!({"unknown": true})) > 0,
        "the row is a closed object"
    );
}

#[test]
fn permission_presets_config_pins_the_table() {
    let schema = lookup("fr-permission-presets").expect("the permission-presets declaration");
    assert_eq!(names(schema), vec!["presets", "default-preset"]);
    assert_eq!(
        violations(
            schema,
            &serde_json::json!({
                "presets": {
                    "workspace-write": {"sandbox": "workspace-write", "approval": "ask"},
                    "danger-full-access": {"sandbox": "danger-full-access", "approval": "never"},
                },
                "default-preset": "workspace-write",
            })
        ),
        0
    );
    assert!(
        violations(
            schema,
            &serde_json::json!({
                "presets": {"broken": {"sandbox": "workspace-write"}}
            })
        ) > 0,
        "a preset without its approval bundle refuses"
    );
    assert!(
        violations(
            schema,
            &serde_json::json!({
                "presets": {"broken": {"sandbox": "read-everything", "approval": "ask"}}
            })
        ) > 0,
        "an unknown sandbox mode refuses"
    );
}

#[test]
fn sandbox_config_pins_the_default_mode() {
    let schema = lookup("fr-sandbox").expect("the sandbox declaration");
    assert_eq!(names(schema), vec!["mode", "workspace-root", "backend"]);
    assert_eq!(default_of(schema, "mode"), serde_json::json!("read-only"));
    assert_eq!(
        violations(
            schema,
            &serde_json::json!({"mode": "workspace-write", "workspace-root": "/ws"})
        ),
        0
    );
    assert!(violations(schema, &serde_json::json!({"mode": "open"})) > 0);
    assert!(violations(schema, &serde_json::json!({"workspaceRoot": "/ws"})) > 0);
}

#[test]
fn session_config_pins_root_backend_and_sqlite_settings() {
    let schema = lookup("fr-session-store").expect("the session declaration");
    assert_eq!(
        names(schema),
        vec![
            "root",
            "backend",
            "compression",
            "list-concurrency",
            "sqlite"
        ]
    );
    assert_eq!(default_of(schema, "backend"), serde_json::json!("zstd"));
    assert_eq!(default_of(schema, "compression"), serde_json::json!("zstd"));
    assert_eq!(default_of(schema, "list-concurrency"), serde_json::json!(3));
    assert_eq!(violations(schema, &serde_json::json!({})), 0);
    assert_eq!(
        violations(
            schema,
            &serde_json::json!({"root": "/srv/sessions", "list-concurrency": 1})
        ),
        0
    );
    assert_eq!(
        violations(
            schema,
            &serde_json::json!({
                "backend": "sqlite",
                "sqlite": {
                    "busy-timeout-ms": 1000,
                    "recovery": "report",
                    "cold-after-days": 0,
                    "compression": "none",
                    "list-concurrency": 2
                }
            })
        ),
        0
    );
    assert!(violations(schema, &serde_json::json!({"root": 7})) > 0);
    assert!(violations(schema, &serde_json::json!({"list-concurrency": 0})) > 0);
    assert!(violations(schema, &serde_json::json!({"backend": "turso"})) > 0);
    assert!(
        violations(
            schema,
            &serde_json::json!({"sqlite": {"recovery": "ignore"}})
        ) > 0
    );
    assert!(
        violations(
            schema,
            &serde_json::json!({"sqlite": {"cold-after-days": 40000}})
        ) > 0
    );
    assert!(violations(schema, &serde_json::json!({"sqlite": {"unknown": 1}})) > 0);
}

#[test]
fn repeat_reminder_config_pins_the_ladder() {
    let schema = lookup("fr-guard-repeat-reminder").expect("the repeat-reminder declaration");
    assert_eq!(names(schema), vec!["thresholds", "arguments-preview-chars"]);
    assert_eq!(
        default_of(schema, "thresholds"),
        serde_json::json!([3, 5, 8])
    );
    assert_eq!(
        default_of(schema, "arguments-preview-chars"),
        serde_json::json!(500)
    );
    assert_eq!(
        violations(
            schema,
            &serde_json::json!({"thresholds": [3, 5, 8], "arguments-preview-chars": 1})
        ),
        0
    );
    assert!(
        violations(schema, &serde_json::json!({"thresholds": [1]})) > 0,
        "a threshold below 2 refuses"
    );
    assert!(violations(schema, &serde_json::json!({"arguments-preview-chars": 0})) > 0);
}

#[test]
fn storage_config_pins_the_json_backend() {
    let schema = lookup("fr-storage").expect("the storage declaration");
    assert_eq!(names(schema), vec!["backend"]);
    assert_eq!(default_of(schema, "backend"), serde_json::json!("json"));
    assert_eq!(violations(schema, &serde_json::json!({})), 0);
    assert!(violations(schema, &serde_json::json!({"backend": "sqlite"})) > 0);
}

#[test]
fn ptc_config_pins_the_launch_object() {
    let schema = lookup("fr-ptc").expect("the ptc declaration");
    assert_eq!(
        violations(
            schema,
            &serde_json::json!({
                "launch": {
                    "kind": "node-script",
                    "executable": "/opt/node",
                    "bootstrap-path": "/opt/process.js",
                }
            })
        ),
        0
    );
    assert_eq!(
        violations(
            schema,
            &serde_json::json!({"launch": {"kind": "embedded", "executable": "/opt/worker"}})
        ),
        0
    );
    assert!(
        violations(
            schema,
            &serde_json::json!({"launch": {"kind": "node-script"}})
        ) > 0,
        "executable is required"
    );
    assert!(
        violations(
            schema,
            &serde_json::json!({"launch": {"kind": "pkg", "executable": "/opt/node"}})
        ) > 0,
        "only the two dsh carrier kinds are declared"
    );
    assert!(
        violations(
            schema,
            &serde_json::json!({
                "launch": {"kind": "embedded", "executable": "/opt/worker", "bootstrap-path": "/x.js"}
            })
        ) == 0,
        "the rail admits the shared union shape; the plugin owns the cross-field rule"
    );
}

#[test]
fn builtin_config_pins_search_and_background_defaults() {
    let schema = lookup("fr-tools-builtin").expect("the builtin-tools declaration");
    assert_eq!(
        default_of(schema, "enable-run-in-background"),
        serde_json::json!(true)
    );
    assert_eq!(
        default_of(schema, "promote-on-timeout"),
        serde_json::json!(true)
    );
    assert_eq!(
        default_of(schema, "max-output-chars"),
        serde_json::json!(16_000.0)
    );
    // The required search switch: absence refuses; both booleans pass.
    assert!(
        violations(
            schema,
            &serde_json::json!({"allow-parallel-in-progress": true})
        ) > 0,
        "sample-over-cap-glob-results is required"
    );
    assert_eq!(
        violations(
            schema,
            &serde_json::json!({
                "allow-parallel-in-progress": true,
                "sample-over-cap-glob-results": false,
                "promote-on-timeout": true,
            })
        ),
        0
    );
    assert!(
        violations(
            schema,
            &serde_json::json!({"sample-over-cap-glob-results": "yes"})
        ) > 0
    );
}

#[test]
fn compaction_config_pins_the_pruner_and_spill_defaults() {
    let schema = lookup("fr-compaction").expect("the compaction declaration");
    for (key, expected) in [
        ("threshold-chars", 8_192),
        ("head-chars", 4_096),
        ("tail-chars", 1_024),
        ("cleanup-period-days", 30),
    ] {
        assert_eq!(
            default_of(schema, key),
            serde_json::json!(expected),
            "{key}"
        );
    }
    assert_eq!(
        violations(
            schema,
            &serde_json::json!({"max-inline-tokens": 12_500, "spill-root": "/var/spill"})
        ),
        0
    );
    assert!(violations(schema, &serde_json::json!({"threshold-chars": 0})) > 0);
    assert!(violations(schema, &serde_json::json!({"max-inline-tokens": -1})) > 0);
}

#[test]
fn deepseek_config_pins_the_api_key_env_default() {
    let schema = lookup("fr-llm-deepseek").expect("the deepseek declaration");
    assert_eq!(
        default_of(schema, "api-key-env"),
        serde_json::json!("DEEPSEEK_API_KEY")
    );
    assert_eq!(
        violations(schema, &serde_json::json!({"api-key-env": "CUSTOM_KEY"})),
        0
    );
}

#[test]
fn session_search_config_pins_the_index_defaults() {
    let schema = lookup("fr-session-search-sqlite").expect("the session-search declaration");
    assert_eq!(default_of(schema, "journal-mode"), serde_json::json!("wal"));
    assert_eq!(
        default_of(schema, "index-thinking"),
        serde_json::json!(true)
    );
    assert_eq!(
        default_of(schema, "index-tool-results"),
        serde_json::json!(false)
    );
    assert_eq!(default_of(schema, "default-limit"), serde_json::json!(20));
    assert_eq!(default_of(schema, "max-limit"), serde_json::json!(100));
    assert_eq!(default_of(schema, "snippet-chars"), serde_json::json!(160));
    assert_eq!(
        default_of(schema, "default-fields"),
        serde_json::json!(["title", "prompt", "response", "thinking", "tool-call"])
    );
    assert_eq!(violations(schema, &serde_json::json!({})), 0);
    assert_eq!(
        violations(
            schema,
            &serde_json::json!({
                "index-path": ":memory:",
                "index-tool-results": true,
                "weights": { "title": 2.0, "tool-result": 0.25 },
                "default-fields": ["title", "tool-result"]
            })
        ),
        0
    );
    assert!(violations(schema, &serde_json::json!({"journal-mode": "memory"})) > 0);
    assert!(violations(schema, &serde_json::json!({"max-limit": 1001})) > 0);
    assert!(violations(schema, &serde_json::json!({"snippet-chars": 8})) > 0);
    assert!(violations(schema, &serde_json::json!({"weights": {"title": -1.0}})) > 0);
}
