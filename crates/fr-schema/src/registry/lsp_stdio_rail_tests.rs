use super::*;
use crate::schema::validate;

/// Whether one value validates clean against the schema (the main
/// test module's `violations_empty` twin).
fn violations_empty(schema: &Schema, value: &serde_json::Value) -> bool {
    validate(schema, value).is_empty()
}

/// The `fr-lsp-stdio` rail pins the servers table: required keys,
/// defaults, timer bound, and unknown-key rejection (the config spec's
/// `lsp_stdio_rail_pins_the_servers`).
#[test]
fn lsp_stdio_rail_pins_the_servers() {
    let schema = lookup("fr-lsp-stdio").expect("the lsp-stdio declaration");
    let Schema::Object { properties, .. } = schema else {
        panic!("the lsp-stdio row is an object");
    };
    let servers = properties
        .iter()
        .find(|property| property.name == "servers")
        .expect("the servers row");
    assert!(servers.required, "servers is required");
    let Schema::Dict { values, .. } = &servers.schema else {
        panic!("servers is a provider-id map");
    };
    let Schema::Object {
        properties: fields,
        additional_properties,
        ..
    } = values.as_ref()
    else {
        panic!("each server entry is an object");
    };
    assert!(!additional_properties, "server entries refuse unknown keys");
    let field = |name: &str| {
        fields
            .iter()
            .find(|property| property.name == name)
            .unwrap_or_else(|| panic!("the {name} field"))
    };
    assert!(field("command").required);
    assert!(field("extension-to-language").required);
    assert!(matches!(
        field("max-message-bytes").schema,
        Schema::Integer {
            default: Some(16_000_000),
            ..
        }
    ));
    assert!(matches!(
        field("max-stderr-bytes").schema,
        Schema::Integer {
            default: Some(1_000_000),
            ..
        }
    ));
    assert!(matches!(
        field("max-document-bytes").schema,
        Schema::Integer {
            default: Some(4_000_000),
            ..
        }
    ));
    assert!(matches!(
        field("shutdown-timeout-ms").schema,
        Schema::Integer {
            default: Some(5_000),
            max: Some(2_147_483_647),
            ..
        }
    ));
    assert!(matches!(
        field("kill-grace-ms").schema,
        Schema::Integer {
            default: Some(2_000),
            max: Some(2_147_483_647),
            ..
        }
    ));
    assert!(matches!(
        field("initialization-options").schema,
        Schema::Any { .. }
    ));
    // A valid dsh-shaped entry passes; an unknown server key fails.
    let good = serde_json::json!({"servers": {"ts": {
        "command": "typescript-language-server",
        "extension-to-language": {".ts": "typescript"}
    }}});
    assert!(validate(schema, &good).is_empty(), "a valid entry passes");
    let bad = serde_json::json!({"servers": {"ts": {
        "command": "x",
        "extension-to-language": {".ts": "typescript"},
        "bogus": 1
    }}});
    assert!(!validate(schema, &bad).is_empty(), "an unknown key fails");
    // An empty table is refused by the plugin, not the rail.
    let empty = serde_json::json!({"servers": {}});
    assert!(
        validate(schema, &empty).is_empty(),
        "the rail accepts the empty table"
    );
}

#[test]
fn agent_preset_declares_the_default_and_the_selected_default() {
    let schema = lookup("fr-agent-preset").expect("the registry declaration");
    // One plugin name carries two row shapes: the registry row and
    // the declaration rows (the union's either arm).
    let Schema::Union { alternatives, .. } = schema else {
        panic!("the agent-preset declaration is the two-shape union");
    };
    assert_eq!(alternatives.len(), 2);
    let [registry_arm, declaration_arm] = alternatives.as_slice() else {
        panic!("the union carries exactly the two arms");
    };
    let Schema::Object {
        properties,
        additional_properties,
        ..
    } = registry_arm
    else {
        panic!("the registry arm is an object");
    };
    assert!(!additional_properties);
    let names: Vec<_> = properties
        .iter()
        .map(|property| property.name.as_str())
        .collect();
    assert_eq!(names, ["default", "selected-default"]);
    // `default` is required; the selected default rides the settings
    // write and stays optional.
    let deployment = serde_json::json!({"default": "standard"});
    assert!(
        violations_empty(schema, &deployment),
        "the deployment default alone passes: {}",
        validate(schema, &deployment).len()
    );
    let with_selected = serde_json::json!({"default": "standard", "selected-default": "ptc"});
    assert!(violations_empty(schema, &with_selected));
    let missing_default = serde_json::json!({"selected-default": "ptc"});
    assert!(
        !violations_empty(schema, &missing_default),
        "the deployment default is required"
    );
    let unknown_key = serde_json::json!({"default": "standard", "bogus": 1});
    assert!(!violations_empty(schema, &unknown_key));
    // The declaration arm: the preset rows' {id, order, plugins} shape.
    let declared = serde_json::json!({
        "id": "standard", "order": 1,
        "plugins": [{"id": "time-context", "name": "fr-time-context"}],
    });
    assert!(
        violations_empty(schema, &declared),
        "a declaration row passes the union: {:?}",
        validate(schema, &declared)
    );
    let Schema::Object {
        properties: declared_props,
        additional_properties: declared_closed,
        ..
    } = declaration_arm
    else {
        panic!("the declaration arm is an object");
    };
    assert!(!declared_closed);
    let declared_names: Vec<_> = declared_props
        .iter()
        .map(|property| property.name.as_str())
        .collect();
    assert_eq!(
        declared_names,
        ["id", "name", "description", "order", "plugins"]
    );
    let missing_id = serde_json::json!({"order": 1});
    assert!(
        !violations_empty(schema, &missing_id),
        "the declaration id is required"
    );
}
#[test]
fn hook_bridge_rows_declare_the_dsh_keys_and_defaults() {
    let claude = lookup("fr-hooks-claude-code").expect("claude hooks schema");
    let Schema::Object {
        properties,
        additional_properties,
        ..
    } = claude
    else {
        panic!("the hooks schema is an object");
    };
    assert!(!additional_properties);
    let names: Vec<_> = properties
        .iter()
        .map(|property| property.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "config-path",
            "plugin-root",
            "project-dir",
            "default-timeout-ms",
            "stderr-summary-max-chars",
        ]
    );
    assert!(
        violations_empty(
            claude,
            &serde_json::json!({ "config-path": "/tmp/hooks.json" })
        ),
        "required config-path alone passes"
    );
    assert!(
        !violations_empty(claude, &serde_json::json!({})),
        "config-path is required"
    );
    let defaults: Vec<_> = properties
        .iter()
        .filter_map(|property| match &property.schema {
            Schema::Number { default, .. } => {
                default.map(|value| (property.name.clone(), value.get()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        defaults,
        vec![
            ("default-timeout-ms".to_owned(), 600_000.0),
            ("stderr-summary-max-chars".to_owned(), 500.0),
        ]
    );

    let codex = lookup("fr-hooks-codex").expect("codex hooks schema");
    let Schema::Object { properties, .. } = codex else {
        panic!("the codex hooks schema is an object");
    };
    let names: Vec<_> = properties
        .iter()
        .map(|property| property.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "config-path",
            "model",
            "default-timeout-ms",
            "stderr-summary-max-chars",
        ]
    );
    let model = properties
        .iter()
        .find(|property| property.name == "model")
        .expect("model property");
    let Schema::String { default, .. } = &model.schema else {
        panic!("model is a string");
    };
    assert_eq!(default.as_deref(), Some(""));
}

#[test]
fn webhook_rows_declare_the_dsh_keys_and_bounds() {
    let empty = lookup("fr-webhook").expect("webhook runtime schema");
    let Schema::Object {
        properties,
        additional_properties,
        ..
    } = empty
    else {
        panic!("fr-webhook is an object");
    };
    assert!(properties.is_empty(), "fr-webhook accepts no config keys");
    assert!(!additional_properties, "unknown keys are rejected");
    assert!(violations_empty(empty, &serde_json::json!({})));
    assert!(!violations_empty(empty, &serde_json::json!({"x": 1})));

    let github = lookup("fr-webhook-github").expect("webhook github schema");
    let Schema::Object {
        properties,
        additional_properties,
        ..
    } = github
    else {
        panic!("fr-webhook-github is an object");
    };
    assert!(!additional_properties);
    let names: Vec<_> = properties
        .iter()
        .map(|property| property.name.as_str())
        .collect();
    assert_eq!(names, ["source", "path", "secret-env", "max-body-bytes"]);
    assert!(properties.iter().all(|property| property.required));
    let valid = serde_json::json!({
        "source": "primary-github",
        "path": "/github",
        "secret-env": "FR_WEBHOOK_GITHUB_SECRET",
        "max-body-bytes": 1024,
    });
    assert!(violations_empty(github, &valid));
    assert!(!violations_empty(
        github,
        &serde_json::json!({
            "source": "primary-github",
            "path": "/github",
            "secret-env": "FR_WEBHOOK_GITHUB_SECRET",
            "max-body-bytes": 0,
        })
    ));
    let bound = properties
        .iter()
        .find(|property| property.name == "max-body-bytes")
        .expect("max-body-bytes property");
    let Schema::Integer { min, max, .. } = &bound.schema else {
        panic!("max-body-bytes is an integer");
    };
    assert_eq!(*min, Some(1));
    assert_eq!(*max, Some(9_007_199_254_740_991));
    assert!(!violations_empty(
        github,
        &serde_json::json!({
            "source": "primary-github",
            "path": "/github",
            "secret-env": "FR_WEBHOOK_GITHUB_SECRET",
            "max-body-bytes": 1.5,
        })
    ));
}
#[test]
fn workflow_rows_declare_the_dsh_keys_and_defaults() {
    let engine = lookup("fr-workflow-ptc").expect("workflow-ptc schema");
    let Schema::Object {
        properties,
        additional_properties,
        ..
    } = engine
    else {
        panic!("fr-workflow-ptc is an object");
    };
    assert!(!additional_properties);
    let names: Vec<_> = properties
        .iter()
        .map(|property| property.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "provider",
            "max-concurrent-agents",
            "max-total-agents",
            "max-items-per-call",
            "sync-timeout-ms"
        ]
    );
    assert!(violations_empty(engine, &serde_json::json!({})));
    assert!(violations_empty(
        engine,
        &serde_json::json!({"provider":"fork","max-total-agents":10})
    ));
    assert!(!violations_empty(
        engine,
        &serde_json::json!({"max-total-agents":0})
    ));

    let tool = lookup("fr-tool-workflow").expect("workflow tool schema");
    let Schema::Object { properties, .. } = tool else {
        panic!("fr-tool-workflow is an object");
    };
    let names: Vec<_> = properties
        .iter()
        .map(|property| property.name.as_str())
        .collect();
    assert_eq!(
        names,
        ["tool-name", "max-result-chars", "enable-run-in-background"]
    );
    assert!(violations_empty(
        tool,
        &serde_json::json!({"tool-name":"wf","max-result-chars":12,"enable-run-in-background":false})
    ));
    assert!(!violations_empty(
        tool,
        &serde_json::json!({"max-result-chars":0})
    ));
}
/// The SSH connection rail pins required keys, launch union and timer
/// bounds; provider rails are closed empty objects (PRD 19.2 entry 141).
#[test]
fn ssh_rails_pin_the_connection_and_provider_surfaces() {
    let schema = lookup("fr-ssh").expect("the ssh declaration");
    let Schema::Object { properties, .. } = schema else {
        panic!("the ssh declaration is an object");
    };
    let names: Vec<&str> = properties
        .iter()
        .map(|property| property.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "host",
            "launch",
            "helper",
            "helper-hash",
            "workspace",
            "request-timeout-ms",
            "max-frame-bytes",
            "max-pending",
            "lease-ms",
        ]
    );
    assert!(violations_empty(
        schema,
        &serde_json::json!({
            "host": "dev@build-01",
            "launch": { "kind": "executable" },
            "helper": "/opt/fr/fr-ssh-helper",
            "helper-hash": "a".repeat(64),
            "workspace": "/srv/work"
        })
    ));
    assert!(!violations_empty(schema, &serde_json::json!({})));
    assert!(!violations_empty(
        schema,
        &serde_json::json!({
            "host": "build",
            "launch": { "kind": "node-script" },
            "helper": "/opt/fr/helper",
            "helper-hash": "a".repeat(64),
            "workspace": "/srv/work"
        })
    ));
    assert!(!violations_empty(
        schema,
        &serde_json::json!({
            "host": "build",
            "launch": { "kind": "executable" },
            "helper": "/opt/fr/helper",
            "helper-hash": "a".repeat(64),
            "workspace": "/srv/work",
            "max-pending": 129
        })
    ));
    for plugin in ["fr-fs-ssh", "fr-subprocess-ssh", "fr-sandbox-ssh"] {
        let provider = lookup(plugin).expect("provider rail");
        assert!(violations_empty(provider, &serde_json::json!({})));
        assert!(!violations_empty(
            provider,
            &serde_json::json!({"extra": true})
        ));
    }
}
