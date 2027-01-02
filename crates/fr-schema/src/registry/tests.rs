use super::{auto_generate, lookup};
use crate::schema::{Schema, to_json_schema, validate};

fn violations_empty(schema: &Schema, value: &serde_json::Value) -> bool {
    validate(schema, value).is_empty()
}

fn integer_default(schema: &Schema, key: &str) -> Option<i64> {
    let schema = match schema {
        Schema::Union { alternatives, .. } => alternatives.first()?,
        other => other,
    };
    let Schema::Object { properties, .. } = schema else {
        return None;
    };
    properties
        .iter()
        .find(|property| property.name == key)
        .and_then(|property| {
            let Schema::Integer { default, .. } = &property.schema else {
                return None;
            };
            *default
        })
}

fn first_message(schema: &Schema, value: &serde_json::Value) -> String {
    let violations = validate(schema, value);
    assert!(!violations.is_empty(), "the probe must violate: {value}");
    violations[0].message.clone()
}

#[test]
fn working_directory_config_pins_the_single_optional_key() {
    let schema = lookup("fr-working-directory").expect("the working-directory declaration");
    let Schema::Object {
        properties,
        additional_properties,
        ..
    } = schema
    else {
        panic!("the working-directory declaration is an object");
    };
    assert!(!additional_properties);
    let names: Vec<_> = properties
        .iter()
        .map(|property| property.name.as_str())
        .collect();
    assert_eq!(names, vec!["default-directory", "required"]);
    assert!(violations_empty(schema, &serde_json::json!({})));
    assert!(violations_empty(
        schema,
        &serde_json::json!({ "default-directory": "/repo", "required": false })
    ));
    assert!(
        first_message(schema, &serde_json::json!({ "unknown": true })).contains("unknown"),
        "a foreign key names the rail"
    );
}

#[test]
fn time_context_rail_pins_the_zone_and_interval_keys() {
    let schema = lookup("fr-time-context").expect("the time-context declaration");
    let Schema::Object {
        properties,
        additional_properties,
        ..
    } = schema
    else {
        panic!("the time-context declaration is an object");
    };
    assert!(!additional_properties);
    let names: Vec<_> = properties
        .iter()
        .map(|property| property.name.as_str())
        .collect();
    assert_eq!(names, ["time-zone", "refresh-interval-ms"]);
    // Both keys are optional: the bare row resolves to the dsh
    // behaviour (process zone, ten minutes).
    assert!(violations_empty(schema, &serde_json::json!({})));
    assert!(violations_empty(
        schema,
        &serde_json::json!({ "time-zone": "Asia/Shanghai", "refresh-interval-ms": 0 })
    ));
    // `0` is the documented every-step value, so the floor admits it.
    let interval_default = properties
        .iter()
        .find(|property| property.name == "refresh-interval-ms")
        .and_then(|property| match &property.schema {
            Schema::Number { default, min, .. } => Some((*default, *min)),
            _ => None,
        })
        .expect("the interval is a number property");
    assert_eq!(
        interval_default.0.map(crate::schema::Finite::get),
        Some(600_000.0)
    );
    assert_eq!(interval_default.1, Some(0.0));
    // A negative interval is refused by the rail floor (the dsh
    // activation check narrows the same domain further).
    assert!(!violations_empty(
        schema,
        &serde_json::json!({ "refresh-interval-ms": -1 })
    ));
    assert!(
        first_message(schema, &serde_json::json!({ "unknown": true })).contains("unknown"),
        "a foreign key names the rail"
    );
}

#[test]
fn sdk_rail_pins_the_max_tokens_deployment_key() {
    let schema = lookup("fr-sdk").expect("the sdk rail declaration");
    let Schema::Object {
        properties,
        additional_properties,
        ..
    } = schema
    else {
        panic!("the sdk declaration is an object");
    };
    assert!(!additional_properties);
    let names: Vec<_> = properties
        .iter()
        .map(|property| property.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "max-tokens-as-success",
            "startup-wait-ms",
            "agent-presets",
            "profile"
        ]
    );
    // The schema default stays false (the dsh Schema.default(false)
    // twin); the shipped sdk bundle maps the environment variable the
    // Q1A way on top.
    let Schema::Boolean { default, .. } = &properties
        .iter()
        .find(|p| p.name == "max-tokens-as-success")
        .expect("the key")
        .schema
    else {
        panic!("the sdk key is a boolean");
    };
    assert_eq!(*default, Some(false));
    let violations = validate(schema, &serde_json::json!({"max-tokens-as-success": "yes"}));
    assert_eq!(violations.len(), 1, "{violations:?}");
    let violations = validate(schema, &serde_json::json!({"max-tokens-as-success": true}));
    assert_eq!(violations.len(), 0, "{violations:?}");
    let violations = validate(
        schema,
        &serde_json::json!({"startup-wait-ms": 2_147_483_648_u64}),
    );
    assert_eq!(violations.len(), 1, "{violations:?}");
    let violations = validate(schema, &serde_json::json!({"startup-wait-ms": 0}));
    assert_eq!(violations.len(), 0, "{violations:?}");
    let Schema::Boolean { default, .. } = &properties
        .iter()
        .find(|p| p.name == "agent-presets")
        .expect("the agent-presets key")
        .schema
    else {
        panic!("the agent-presets key is a boolean");
    };
    assert_eq!(*default, Some(false));
    let violations = validate(schema, &serde_json::json!({"agent-presets": "yes"}));
    assert_eq!(violations.len(), 1, "{violations:?}");
    let violations = validate(schema, &serde_json::json!({"agent-presets": true}));
    assert_eq!(violations.len(), 0, "{violations:?}");
}

#[test]
fn sdk_rail_declares_the_agent_presets_key() {
    let schema = lookup("fr-sdk").expect("the sdk rail declaration");
    let names: Vec<_> = match schema {
        Schema::Object { properties, .. } => properties
            .iter()
            .map(|property| property.name.as_str())
            .collect(),
        _ => panic!("the sdk declaration is an object"),
    };
    assert!(names.contains(&"agent-presets"), "missing: {names:?}");
    let violations = validate(schema, &serde_json::json!({"agent-presets": "yes"}));
    assert_eq!(violations.len(), 1, "{violations:?}");
    let violations = validate(schema, &serde_json::json!({"agent-presets": true}));
    assert_eq!(violations.len(), 0, "{violations:?}");
}

#[test]
fn sandbox_rail_declares_the_additional_writable_roots_key() {
    let schema = lookup("fr-sandbox").expect("the sandbox rail declaration");
    let roots: Vec<_> = match schema {
        Schema::Object { properties, .. } => properties
            .iter()
            .filter(|property| property.name == "additional-writable-roots")
            .collect(),
        _ => panic!("the sandbox declaration is an object"),
    };
    assert_eq!(roots.len(), 1, "exactly one additional-writable-roots key");
    let violations = validate(
        schema,
        &serde_json::json!({"additional-writable-roots": ["/tmp/shared"]}),
    );
    assert_eq!(violations.len(), 0, "{violations:?}");
    let violations = validate(
        schema,
        &serde_json::json!({"additional-writable-roots": null}),
    );
    assert_eq!(violations.len(), 0, "{violations:?}");
    let violations = validate(
        schema,
        &serde_json::json!({"additional-writable-roots": [1]}),
    );
    assert_eq!(violations.len(), 1, "{violations:?}");
}

#[test]
fn sdk_rail_declares_the_profile_key() {
    let schema = lookup("fr-sdk").expect("the sdk rail declaration");
    let profiles: Vec<_> = match schema {
        Schema::Object { properties, .. } => properties
            .iter()
            .filter(|property| property.name == "profile")
            .collect(),
        _ => panic!("the sdk declaration is an object"),
    };
    assert_eq!(profiles.len(), 1, "exactly one profile key");
    let Schema::String { default, .. } = &profiles[0].schema else {
        panic!("the profile key is a string");
    };
    assert_eq!(default.as_deref(), Some("sdk"));
    let violations = validate(schema, &serde_json::json!({"profile": "sdk-preset"}));
    assert_eq!(violations.len(), 0, "{violations:?}");
    let violations = validate(schema, &serde_json::json!({"profile": 1}));
    assert_eq!(violations.len(), 1, "{violations:?}");
}

#[test]
fn web_rail_declares_the_listener_and_runtime_keys() {
    let schema = lookup("fr-web").expect("the web rail declaration");
    let Schema::Object {
        properties,
        additional_properties,
        ..
    } = schema
    else {
        panic!("the web declaration is an object");
    };
    assert!(!additional_properties);
    let names: Vec<_> = properties
        .iter()
        .map(|property| property.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "host",
            "port",
            "tls",
            "compression",
            "compression-level",
            "compression-threshold-bytes",
            "open-browser",
            "print-url",
            "public-url",
            "surface-context",
        ]
    );
    // Host and port are required (the web bundle supplies defaults).
    let host = properties.iter().find(|p| p.name == "host").expect("host");
    assert!(host.required);
    let port = properties.iter().find(|p| p.name == "port").expect("port");
    assert!(port.required);

    // A wildcard host is a *value* the plugin refuses, not a schema
    // violation: the schema accepts the literal and the row parser rejects
    // the wildcard. The schema still refuses an undeclared key.
    let violations = validate(
        schema,
        &serde_json::json!({"host": "127.0.0.1", "port": 3080, "extra": 1}),
    );
    assert!(
        violations
            .iter()
            .any(|v| v.message.contains("unknown key `extra`")),
        "{violations:?}"
    );
    let valid = validate(
        schema,
        &serde_json::json!({
            "host": "127.0.0.1",
            "port": 3080,
            "compression": "gzip",
            "compression-level": 1,
            "compression-threshold-bytes": 1024,
            "tls": {"cert-file": "c.pem", "key-file": "k.pem"},
        }),
    );
    assert!(valid.is_empty(), "{valid:?}");
    // A partial tls pair is a schema violation (both fields required).
    let partial = validate(
        schema,
        &serde_json::json!({
            "host": "127.0.0.1",
            "port": 3080,
            "tls": {"cert-file": "c.pem"},
        }),
    );
    assert!(!partial.is_empty(), "a partial tls pair refuses");
}

#[test]
fn tui_rail_declares_show_reasoning_default_true() {
    let schema = lookup("fr-tui").expect("the tui rail declaration");
    let Schema::Object {
        properties,
        additional_properties,
        ..
    } = schema
    else {
        panic!("the tui declaration is an object");
    };
    assert!(!additional_properties);
    let names: Vec<_> = properties
        .iter()
        .map(|property| property.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "show-reasoning",
            "theme",
            "alternate-screen",
            "tui-mode",
            "exit-transcript",
            "fullscreen-exit-output",
            "editor-padding-x",
            "output-pad",
            "show-hardware-cursor",
            "autocomplete-max-visible",
            "terminal-scrollback",
            "keybindings"
        ]
    );
    // The schema default stays true (the dsh
    // `z.boolean().default(true)` twin); the plugin applies the same
    // fallback when the key is absent.
    let Schema::Boolean { default, .. } = &properties[0].schema else {
        panic!("the show-reasoning key is a boolean");
    };
    assert_eq!(*default, Some(true));
    // An absent key is legal; both boolean values are legal; a
    // non-boolean violates.
    let violations = validate(schema, &serde_json::json!({}));
    assert_eq!(violations.len(), 0, "{violations:?}");
    let violations = validate(schema, &serde_json::json!({"show-reasoning": false}));
    assert_eq!(violations.len(), 0, "{violations:?}");
    let violations = validate(schema, &serde_json::json!({"show-reasoning": "yes"}));
    assert_eq!(violations.len(), 1, "{violations:?}");
    let Schema::String {
        default,
        candidates,
        ..
    } = &properties[1].schema
    else {
        panic!("the theme key is a string");
    };
    assert_eq!(default.as_deref(), Some("auto"));
    assert_eq!(candidates, &["auto", "dark", "light"]);
    let Schema::String {
        default,
        candidates,
        ..
    } = &properties[5].schema
    else {
        panic!("the fullscreen-exit-output key is a string");
    };
    assert_eq!(default.as_deref(), None, "absent prints no exit output");
    assert_eq!(candidates, &["transcript", "resume-hint"]);
    assert_eq!(
        validate(schema, &serde_json::json!({"theme": "light"})).len(),
        0
    );
    assert_eq!(
        validate(schema, &serde_json::json!({"theme": "neon"})).len(),
        1
    );
    assert_eq!(
        validate(
            schema,
            &serde_json::json!({"alternate-screen": false, "exit-transcript": true})
        )
        .len(),
        0
    );
    assert_eq!(
        validate(schema, &serde_json::json!({"alternate-screen": "yes"})).len(),
        1
    );
    assert_eq!(
        validate(
            schema,
            &serde_json::json!({"keybindings": {"search": "ctrl+s"}})
        )
        .len(),
        0
    );
    assert_eq!(
        validate(schema, &serde_json::json!({"keybindings": {"search": 1}})).len(),
        1
    );
}

#[test]
fn tui_rail_declares_display_padding_and_cursor_keys() {
    let schema = lookup("fr-tui").expect("the tui rail declaration");
    let Schema::Object { properties, .. } = schema else {
        panic!("the tui declaration is an object");
    };
    let property = |name: &str| {
        properties
            .iter()
            .find(|property| property.name == name)
            .map(|property| &property.schema)
            .expect("the display property is declared")
    };
    let Schema::Integer {
        min, max, default, ..
    } = property("editor-padding-x")
    else {
        panic!("editor-padding-x is an integer");
    };
    assert_eq!((*min, *max, *default), (Some(0), Some(3), Some(0)));
    let Schema::Integer {
        min, max, default, ..
    } = property("output-pad")
    else {
        panic!("output-pad is an integer");
    };
    assert_eq!((*min, *max, *default), (Some(0), Some(1), Some(1)));
    let Schema::Boolean { default, .. } = property("show-hardware-cursor") else {
        panic!("show-hardware-cursor is a boolean");
    };
    assert_eq!(*default, Some(false));
    assert_eq!(
        validate(
            schema,
            &serde_json::json!({
                "editor-padding-x": 3,
                "output-pad": 0,
                "show-hardware-cursor": true
            })
        )
        .len(),
        0
    );
    assert_eq!(
        validate(schema, &serde_json::json!({"editor-padding-x": 4})).len(),
        1
    );
    assert_eq!(
        validate(schema, &serde_json::json!({"output-pad": 2})).len(),
        1
    );
    assert_eq!(
        validate(schema, &serde_json::json!({"show-hardware-cursor": "yes"})).len(),
        1
    );
    let Schema::Integer {
        min, max, default, ..
    } = property("autocomplete-max-visible")
    else {
        panic!("autocomplete-max-visible is an integer");
    };
    assert_eq!((*min, *max, *default), (Some(3), Some(20), Some(5)));
    assert_eq!(
        validate(schema, &serde_json::json!({"autocomplete-max-visible": 2})).len(),
        1
    );
    assert_eq!(
        validate(schema, &serde_json::json!({"autocomplete-max-visible": 20})).len(),
        0
    );
    let Schema::Integer {
        min, max, default, ..
    } = property("terminal-scrollback")
    else {
        panic!("terminal-scrollback is an integer");
    };
    assert_eq!((*min, *max, *default), (Some(500), Some(50000), Some(4000)));
    assert_eq!(
        validate(schema, &serde_json::json!({"terminal-scrollback": 499})).len(),
        1
    );
}

#[test]
fn acp_rail_pins_the_deployment_route_and_page_size() {
    let schema = lookup("fr-acp").expect("the acp rail declaration");
    let Schema::Object {
        properties,
        additional_properties,
        ..
    } = schema
    else {
        panic!("the acp declaration is an object");
    };
    assert!(!additional_properties);
    let names: Vec<_> = properties
        .iter()
        .map(|property| property.name.as_str())
        .collect();
    assert_eq!(names, ["provider", "model", "session-list-page-size"]);
    assert_eq!(integer_default(schema, "session-list-page-size"), Some(100));
    let violations = validate(schema, &serde_json::json!({"session-list-page-size": 0}));
    assert_eq!(violations.len(), 1, "{violations:?}");
    let violations = validate(schema, &serde_json::json!({"provider": "p", "model": "m"}));
    assert_eq!(violations.len(), 0, "{violations:?}");
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one rail pin per declared key keeps the frozen surface in one place"
)]
fn subagent_config_pins_the_dsh_capacity_defaults() {
    let schema = lookup("fr-subagent").expect("the subagent declaration");
    let Schema::Union { alternatives, .. } = schema else {
        panic!("the subagent declaration is a union of the service and settings rows");
    };
    let Schema::Object {
        properties,
        additional_properties,
        ..
    } = &alternatives[0]
    else {
        panic!("the subagent service arm is an object");
    };
    assert!(
        violations_empty(
            &alternatives[1],
            &serde_json::json!({
                "enabled": false, "allowed-models": []
            })
        ),
        "the settings arm accepts the shipped settings row"
    );
    assert!(
        !violations_empty(&alternatives[1], &serde_json::json!({})),
        "the settings arm requires enabled"
    );
    assert!(!additional_properties);
    let names: Vec<_> = properties
        .iter()
        .map(|property| property.name.as_str())
        .collect();
    assert_eq!(
        names,
        vec![
            "provider",
            "tool-name",
            "model-selection",
            "model-discovery",
            "interrupt",
            "agent-preset",
            "allowed-agent-presets",
            "agent-options",
            "max-depth",
            "max-active-subagents"
        ]
    );
    // The provider binding is required and accepts any registered
    // name (Q7A); a non-string refuses.
    assert!(
        !violations_empty(schema, &serde_json::json!({})),
        "the provider is required"
    );
    assert!(
        violations_empty(schema, &serde_json::json!({"provider": "acp"})),
        "an external provider name binds the subagent tool"
    );
    assert!(
        !violations_empty(schema, &serde_json::json!({"provider": 7})),
        "a non-string provider refuses"
    );
    let projected = to_json_schema(schema);
    // The projected union nests null/expression alternatives around the
    // service arm; walk to the first object carrying the property map.
    let mut node = &projected;
    let rows = loop {
        if let Some(properties) = node.get("properties") {
            break properties;
        }
        node = node
            .get("anyOf")
            .and_then(|alternatives| alternatives.get(0))
            .expect("projection properties reachable");
    };
    assert_eq!(
        rows.get("tool-name").and_then(|row| row.get("default")),
        Some(&serde_json::json!("subagent"))
    );
    // The dsh defaults: maxDepth 1, maxActiveSubagents 8
    // (subagent/src/index.ts `static Config`).
    assert!(violations_empty(
        schema,
        &serde_json::json!({"provider": "spawn"})
    ));
    let max_depth = properties
        .iter()
        .find(|property| property.name == "max-depth");
    assert!(max_depth.is_some(), "the max-depth key is declared");
    if let Some(max_depth) = max_depth {
        assert!(
            matches!(&max_depth.schema, Schema::Union { .. }),
            "max-depth is an integer|provider-managed union"
        );
        if let Schema::Union {
            alternatives,
            default,
            ..
        } = &max_depth.schema
        {
            assert_eq!(*default, Some(serde_json::json!(1)));
            assert!(matches!(&alternatives[0], Schema::Integer { .. }));
            assert!(matches!(
                &alternatives[1],
                Schema::String { candidates, .. }
                    if candidates == &vec!["provider-managed".to_owned()]
            ));
        }
    }
    assert!(violations_empty(
        schema,
        &serde_json::json!({"provider": "spawn", "max-depth": "provider-managed"})
    ));
    assert!(violations_empty(
        schema,
        &serde_json::json!({"provider": "spawn", "max-depth": 3})
    ));
    assert!(!violations_empty(
        schema,
        &serde_json::json!({"provider": "spawn", "max-depth": "managed"})
    ));
    assert_eq!(integer_default(schema, "max-active-subagents"), Some(8));
    assert!(
        first_message(
            schema,
            &serde_json::json!({ "provider": "spawn", "maxDepth": 2 })
        )
        .contains("unknown"),
        "a camelCase key names the rail (kebab-case is the wire spelling)"
    );
    assert_eq!(
        first_message(
            schema,
            &serde_json::json!({ "provider": "spawn", "max-depth": -1 })
        ),
        "below minimum",
        "below the dsh min refuses on the key"
    );
    assert_eq!(
        first_message(
            schema,
            &serde_json::json!({ "provider": "spawn", "max-active-subagents": 0 })
        ),
        "below minimum",
        "below the dsh min refuses on the key"
    );
}

#[test]
fn subagent_acp_config_pins_the_bridge_surface() {
    let schema = lookup("fr-subagent-acp").expect("the bridge declaration");
    assert!(
        violations_empty(schema, &serde_json::json!({"command": "/bin/agent"})),
        "the command alone satisfies the rail (the defaults fill the rest)"
    );
    assert!(
        !violations_empty(schema, &serde_json::json!({})),
        "the command is required"
    );
    assert!(
        !violations_empty(
            schema,
            &serde_json::json!({"command": "/bin/agent", "permission": "maybe"})
        ),
        "the permission vocabulary is closed"
    );
    assert!(
        !violations_empty(
            schema,
            &serde_json::json!({"command": "/bin/agent", "env": { "KEY": 7 }})
        ),
        "the env values are strings"
    );
    assert!(
        !violations_empty(
            schema,
            &serde_json::json!({"command": "/bin/agent", "extra": 1})
        ),
        "unknown keys refuse"
    );
}

#[test]
fn shell_config_pins_jobs_local_group() {
    let schema = lookup("fr-shell").expect("the jobs-local declaration");
    let Schema::Object {
        properties,
        additional_properties,
        ..
    } = schema
    else {
        panic!("the jobs-local declaration is an object");
    };
    assert!(!additional_properties);
    let names: Vec<_> = properties
        .iter()
        .map(|property| property.name.as_str())
        .collect();
    assert_eq!(
        names,
        vec![
            "max-concurrent-jobs-per-owner",
            "retain-bytes",
            "settled-retain-bytes",
            "pump-poll-ms",
            "backend-type",
            "shell-dialect",
            "shell-path",
            "shell-args",
            "terminal-backend",
            "execution-backend",
            "rows",
            "cols",
            "scrollback-lines",
            "scrollback-max-bytes",
            "max-read-bytes",
            "poll-interval-ms",
            "exact-probe-after-ms",
            "idle-silence-ms",
            "handoff-grace-ms",
            "prompt-tail-grace-ms",
            "timeout-ms",
            "dispose-grace-ms",
            "bash-local",
        ]
    );
    // Defaults project and an empty config validates against them.
    let projected = to_json_schema(schema);
    let projected_properties = projected
        .pointer("/anyOf/0/properties")
        .expect("projection properties");
    for (key, expected) in [
        ("max-concurrent-jobs-per-owner", 10),
        ("retain-bytes", 262_144),
        ("settled-retain-bytes", 16_384),
    ] {
        let row = projected_properties
            .get(key)
            .unwrap_or_else(|| panic!("projection carries {key}"));
        assert_eq!(row.get("default"), Some(&serde_json::json!(expected)));
    }
    assert!(
        violations_empty(schema, &serde_json::json!({})),
        "an empty config validates against the defaults"
    );
    // The integer face and the bounds reject their probes.
    assert_eq!(
        first_message(
            schema,
            &serde_json::json!({"max-concurrent-jobs-per-owner": 0})
        ),
        "below minimum"
    );
    assert_eq!(
        first_message(
            schema,
            &serde_json::json!({"retain-bytes": 9_007_199_254_740_992i64})
        ),
        "above maximum"
    );
    assert_eq!(
        first_message(schema, &serde_json::json!({"pump-poll-ms": 1.5})),
        "expected integer"
    );
    // The closed face rejects undeclared keys.
    assert_eq!(
        first_message(schema, &serde_json::json!({"unknown": true})),
        "unknown key `unknown`"
    );
}

/// The 16e terminal-bash group rides the fr-shell row: the 16 keys
/// project their dsh defaults, the optional faces validate, and the
/// closed face rejects undeclared keys.
#[test]
fn shell_config_pins_terminal_bash_group() {
    let schema = lookup("fr-shell").expect("the terminal-bash declaration");
    let projected = to_json_schema(schema);
    let rows = projected
        .pointer("/anyOf/0/properties")
        .expect("projection properties");
    for (key, expected) in [
        ("backend-type", serde_json::json!("shell")),
        ("shell-dialect", serde_json::json!("bash")),
        ("rows", serde_json::json!(40.0)),
        ("cols", serde_json::json!(160.0)),
        ("scrollback-lines", serde_json::json!(10_000.0)),
        ("scrollback-max-bytes", serde_json::json!(4_194_304.0)),
        ("max-read-bytes", serde_json::json!(262_144.0)),
        ("poll-interval-ms", serde_json::json!(50.0)),
        ("exact-probe-after-ms", serde_json::json!(150.0)),
        ("idle-silence-ms", serde_json::json!(3_000.0)),
        ("handoff-grace-ms", serde_json::json!(500.0)),
        ("prompt-tail-grace-ms", serde_json::json!(0.0)),
        ("timeout-ms", serde_json::json!(30_000.0)),
        ("dispose-grace-ms", serde_json::json!(3_000.0)),
    ] {
        let row = rows
            .get(key)
            .unwrap_or_else(|| panic!("projection carries {key}"));
        assert_eq!(row.get("default"), Some(&expected));
    }
    // The optional faces validate (absent stays absent; present
    // validates).
    assert!(violations_empty(
        schema,
        &serde_json::json!({
            "shell-path": "/bin/zsh",
            "shell-args": ["--norc"],
        })
    ));
    // The closed face rejects undeclared keys.
    assert_eq!(
        first_message(schema, &serde_json::json!({"backend": "shell"})),
        "unknown key `backend`"
    );
}

#[test]
fn builtin_config_pins_todo_switch() {
    let schema = lookup("fr-tools-builtin").expect("the builtin-tools declaration");
    assert!(
        violations_empty(
            schema,
            &serde_json::json!({"allow-parallel-in-progress": true, "sample-over-cap-glob-results": false})
        ),
        "the true choice validates"
    );
    assert!(
        violations_empty(
            schema,
            &serde_json::json!({"allow-parallel-in-progress": false, "sample-over-cap-glob-results": false})
        ),
        "the false choice validates"
    );
    assert_eq!(
        first_message(schema, &serde_json::json!({})),
        "missing required key `allow-parallel-in-progress`"
    );
    assert_eq!(
        first_message(
            schema,
            &serde_json::json!({"allow-parallel-in-progress": "true"})
        ),
        "expected boolean"
    );
}

#[test]
fn builtin_config_pins_tool_jobs_group() {
    let schema = lookup("fr-tools-builtin").expect("the builtin-tools declaration");
    // The three catalog-documented facts project their defaults.
    let projected = to_json_schema(schema);
    let rows = projected
        .pointer("/anyOf/0/properties")
        .expect("projection properties");
    assert_eq!(
        rows.get("wait-timeout-ms").expect("row").get("default"),
        Some(&serde_json::json!(30_000.0))
    );
    assert_eq!(
        rows.get("max-wait-timeout-ms").expect("row").get("default"),
        Some(&serde_json::json!(600_000.0))
    );
    assert_eq!(
        rows.get("completion-delivery").expect("row").get("default"),
        Some(&serde_json::json!("wakeup"))
    );
    // The wait bounds reject zero; the enum rejects other words; the
    // optional wake cap accepts absence and rejects zero.
    assert_eq!(
        first_message(schema, &serde_json::json!({"wait-timeout-ms": 0})),
        "below minimum"
    );
    assert_eq!(
        first_message(schema, &serde_json::json!({"completion-delivery": "later"})),
        "value not in candidates"
    );
    assert!(
        violations_empty(
            schema,
            &serde_json::json!({"allow-parallel-in-progress": true, "sample-over-cap-glob-results": false})
        ),
        "absence of the optional wake cap validates"
    );
    assert_eq!(
        first_message(schema, &serde_json::json!({"max-consecutive-wakes": 0})),
        "below minimum"
    );
}

#[test]
fn builtin_config_pins_job_inline_and_todo_reminder_rows() {
    let schema = lookup("fr-tools-builtin").expect("the builtin-tools declaration");
    let Schema::Object { properties, .. } = schema else {
        panic!("the builtin-tools declaration is an object");
    };
    let property = |name: &str| {
        properties
            .iter()
            .find(|property| property.name == name)
            .unwrap_or_else(|| panic!("missing row {name}"))
    };
    let Schema::Integer { min, default, .. } = &property("inline-output-bytes").schema else {
        panic!("inline-output-bytes is an integer row");
    };
    assert_eq!(*min, Some(0));
    assert_eq!(*default, Some(2048));
    let Schema::Object {
        properties: reminder_rows,
        additional_properties,
        ..
    } = &property("reminder").schema
    else {
        panic!("reminder is a nested group");
    };
    assert!(!additional_properties);
    let names: Vec<_> = reminder_rows
        .iter()
        .map(|property| property.name.as_str())
        .collect();
    assert_eq!(
        names,
        vec!["enabled", "interval-steps", "max-reminder-chars"]
    );
    assert!(violations_empty(
        schema,
        &serde_json::json!({"allow-parallel-in-progress": true, "sample-over-cap-glob-results": false})
    ));
    assert!(violations_empty(
        schema,
        &serde_json::json!({
            "allow-parallel-in-progress": true,
            "sample-over-cap-glob-results": false,
            "inline-output-bytes": 0,
            "reminder": {
                "enabled": true,
                "interval-steps": 3,
                "max-reminder-chars": 702,
            },
        })
    ));
    assert!(!violations_empty(
        schema,
        &serde_json::json!({"allow-parallel-in-progress": true, "sample-over-cap-glob-results": false, "inline-output-bytes": -1})
    ));
    assert!(!violations_empty(
        schema,
        &serde_json::json!({
            "allow-parallel-in-progress": true,
            "sample-over-cap-glob-results": false,
            "reminder": { "interval-steps": 0 },
        })
    ));
    assert!(!violations_empty(
        schema,
        &serde_json::json!({
            "allow-parallel-in-progress": true,
            "sample-over-cap-glob-results": false,
            "reminder": { "max-reminder-chars": 701 },
        })
    ));
    assert!(!violations_empty(
        schema,
        &serde_json::json!({
            "allow-parallel-in-progress": true,
            "sample-over-cap-glob-results": false,
            "reminder": { "enabled": "yes" },
        })
    ));
}

#[test]
fn builtin_config_pins_goal_and_threshold_groups() {
    let schema = lookup("fr-tools-builtin").expect("the builtin-tools declaration");
    let projected = to_json_schema(schema);
    let rows = projected
        .pointer("/anyOf/0/properties")
        .expect("projection properties");
    assert_eq!(
        rows.get("default-max-goal-rounds")
            .expect("row")
            .get("default"),
        Some(&serde_json::json!(256.0))
    );
    assert_eq!(
        rows.get("blocked-after-consecutive-rounds")
            .expect("row")
            .get("default"),
        Some(&serde_json::json!(3))
    );
    assert_eq!(
        first_message(
            schema,
            &serde_json::json!({"blocked-after-consecutive-rounds": 0})
        ),
        "below minimum"
    );
    assert_eq!(
        first_message(
            schema,
            &serde_json::json!({"blocked-after-consecutive-rounds": 1.5})
        ),
        "expected integer"
    );
    assert_eq!(
        first_message(
            schema,
            &serde_json::json!({"default-max-goal-rounds": "many"})
        ),
        "expected number"
    );
}

#[test]
fn builtin_config_pins_delivery_history_group() {
    let schema = lookup("fr-schedule").expect("the schedule declaration");
    let projected = to_json_schema(schema);
    let rows = projected
        .pointer("/anyOf/0/properties")
        .expect("projection properties");
    assert_eq!(
        rows.get("delivery-history-days")
            .expect("row")
            .get("default"),
        Some(&serde_json::json!(30))
    );
    assert_eq!(
        rows.get("new-session-interval-seconds")
            .expect("row")
            .get("default"),
        Some(&serde_json::json!(60))
    );
    assert_eq!(
        first_message(schema, &serde_json::json!({"delivery-history-days": 3_651})),
        "above maximum"
    );
    assert_eq!(
        first_message(
            schema,
            &serde_json::json!({"delivery-history-records": 10_001})
        ),
        "above maximum"
    );
    assert_eq!(
        first_message(
            schema,
            &serde_json::json!({"new-session-interval-seconds": 59})
        ),
        "below minimum"
    );
    assert!(
        violations_empty(
            schema,
            &serde_json::json!({
                "delivery-history-days": 3_650,
                "delivery-history-records": 10_000,
                "new-session-interval-seconds": 604_800,
            })
        ),
        "the boundary values validate"
    );
    assert!(
        lookup("fr-tools-builtin")
            .and_then(|schema| to_json_schema(schema)
                .pointer("/anyOf/0/properties/delivery-history-days")
                .cloned())
            .is_none(),
        "the builtin row no longer declares the schedule delivery-history keys"
    );
}

#[test]
fn builtin_config_pins_session_query_defaults() {
    let schema = lookup("fr-tools-builtin").expect("the builtin-tools declaration");
    let projected = to_json_schema(schema);
    let rows = projected
        .pointer("/anyOf/0/properties")
        .expect("projection properties");
    for (key, expected) in [("max-search-results", 100), ("search-timeout-ms", 30_000)] {
        let row = rows
            .get(key)
            .unwrap_or_else(|| panic!("projection carries {key}"));
        assert_eq!(row.get("default"), Some(&serde_json::json!(expected)));
    }
    // The 0.2.1 session-query/search-index keys left the row: the search
    // provider has its own schema row and the session-query engine runs
    // the baked defaults.
    for key in [
        "journal-mode",
        "default-limit",
        "max-limit",
        "snippet-chars",
        "persisted-read-concurrency",
        "prepared-session-cache-size",
    ] {
        assert!(
            rows.get(key).is_none(),
            "the builtin row no longer declares {key}"
        );
    }
}

/// The 16f web groups ride as the seven nested package sections
/// (the nested-groups ruling: the new groups nest while the
/// 16c-16e keys stay flat). The defaults are the dsh schema
/// defaults, never the deployed bakes — the search budget's
/// schema default stays 30000 while the deployed 60000 rides the
/// baked constant.
#[test]
fn builtin_config_pins_web_groups() {
    let schema = lookup("fr-tools-builtin").expect("the builtin-tools declaration");
    let Schema::Object { properties, .. } = schema else {
        panic!("the builtin-tools declaration is an object");
    };
    let group = |name: &str| {
        let property = properties
            .iter()
            .find(|property| property.name == name)
            .unwrap_or_else(|| panic!("the {name} group declaration"));
        let Schema::Object {
            properties,
            additional_properties,
            ..
        } = &property.schema
        else {
            panic!("the {name} group is an object");
        };
        assert!(!additional_properties, "{name} refuses unknown keys");
        properties
            .iter()
            .map(|property| (property.name.as_str(), &property.schema))
            .collect::<Vec<_>>()
    };
    let web = group("web");
    assert_eq!(
        web.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
        vec!["search-provider", "fetch-provider"]
    );
    let tool_web = group("tool-web");
    let tool_web_names: Vec<_> = tool_web.iter().map(|(name, _)| *name).collect();
    assert_eq!(
        tool_web_names,
        vec![
            "search",
            "fetch",
            "search-max-results",
            "search-max-queries",
            "search-summary-max-chars",
            "fetch-timeout-ms",
            "search-timeout-ms",
            "fetch-max-output-chars",
        ]
    );
    for key in [
        "search-max-results",
        "search-max-queries",
        "search-summary-max-chars",
        "fetch-timeout-ms",
        "search-timeout-ms",
        "fetch-max-output-chars",
    ] {
        let row = tool_web
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, schema)| schema)
            .expect(key);
        assert!(
            matches!(
                row,
                Schema::Number {
                    default: Some(_),
                    ..
                }
            ),
            "{key} is a defaulted number row"
        );
    }
    let api = group("web-deepseek-api");
    assert_eq!(
        api.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
        vec![
            "api-key",
            "api-key-env",
            "base-url",
            "count",
            "search-requests-per-second",
            "send-original-question",
        ]
    );
    let count = api
        .iter()
        .find(|(name, _)| *name == "count")
        .map(|(_, schema)| schema)
        .expect("count");
    let Schema::Integer {
        min, max, default, ..
    } = count
    else {
        panic!("count is an integer row");
    };
    assert_eq!((min, max), (&Some(1), &Some(50)));
    assert_eq!(default, &Some(10));
}

/// The four provider groups ride their dsh package sections with
/// their declared key sets (the nested-groups ruling; the enum
/// candidates verbatim).
#[test]
fn tool_lsp_config_pins_the_caps() {
    let schema = lookup("fr-tool-lsp").expect("the tool-lsp declaration");
    let Schema::Object { properties, .. } = schema else {
        panic!("the tool-lsp declaration is an object");
    };
    let names: Vec<_> = properties.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["max-locations", "max-result-chars", "timeout-ms"]
    );
    for row in properties.iter() {
        assert!(
            matches!(
                &row.schema,
                Schema::Number {
                    default: Some(_),
                    ..
                }
            ),
            "{} is a defaulted number row",
            row.name
        );
    }
    let projected = to_json_schema(schema);
    let rows = projected
        .pointer("/anyOf/0/properties")
        .expect("the plugin projection");
    assert_eq!(
        rows.get("max-locations").and_then(|row| row.get("default")),
        Some(&serde_json::json!(100.0))
    );
    assert_eq!(
        rows.get("timeout-ms").and_then(|row| row.get("default")),
        Some(&serde_json::json!(60000.0))
    );
    assert_eq!(
        rows.get("max-result-chars")
            .and_then(|row| row.get("default")),
        Some(&serde_json::json!(16000.0))
    );
}

#[test]
fn builtin_config_pins_web_provider_groups() {
    let schema = lookup("fr-tools-builtin").expect("the builtin-tools declaration");
    let Schema::Object { properties, .. } = schema else {
        panic!("the builtin-tools declaration is an object");
    };
    let group = |name: &str| {
        let property = properties
            .iter()
            .find(|property| property.name == name)
            .unwrap_or_else(|| panic!("the {name} group declaration"));
        let Schema::Object {
            properties,
            additional_properties,
            ..
        } = &property.schema
        else {
            panic!("the {name} group is an object");
        };
        assert!(!additional_properties, "{name} refuses unknown keys");
        properties
            .iter()
            .map(|property| (property.name.as_str(), &property.schema))
            .collect::<Vec<_>>()
    };
    let official = group("web-search-deepseek");
    assert_eq!(
        official.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
        vec![
            "api-key",
            "api-key-env",
            "base-url",
            "model",
            "api-version",
            "max-tokens",
            "max-uses",
        ]
    );
    let http = group("web-fetch-http");
    assert_eq!(
        http.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
        vec![
            "max-response-bytes",
            "max-body-chars",
            "timeout-ms",
            "max-redirects",
            "user-agent",
        ]
    );
    let exa = group("web-search-exa");
    assert_eq!(
        exa.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
        vec![
            "api-key",
            "base-url",
            "search-type",
            "num-results",
            "highlights-per-result",
        ]
    );
    let search_type = exa
        .iter()
        .find(|(name, _)| *name == "search-type")
        .map(|(_, schema)| schema)
        .expect("search-type");
    let Schema::String { candidates, .. } = search_type else {
        panic!("search-type is a string row");
    };
    assert_eq!(
        candidates,
        &["auto".to_owned(), "keyword".to_owned(), "neural".to_owned()]
    );
    let perplexity = group("web-search-perplexity");
    assert_eq!(
        perplexity.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
        vec![
            "api-key",
            "base-url",
            "model",
            "max-tokens",
            "search-recency",
        ]
    );
}

/// The dump-config projection carries the nested groups one level
/// down, with the schema defaults riding the group rows.
#[test]
fn builtin_config_projects_web_groups() {
    let schema = lookup("fr-tools-builtin").expect("the builtin-tools declaration");
    let projected = to_json_schema(schema);
    let rows = projected
        .pointer("/anyOf/0/properties/tool-web/anyOf/0/properties")
        .expect("nested tool-web projection");
    assert_eq!(
        rows.get("search-timeout-ms").expect("row").get("default"),
        Some(&serde_json::json!(30_000.0))
    );
    let api_rows = projected
        .pointer("/anyOf/0/properties/web-deepseek-api/anyOf/0/properties")
        .expect("nested api projection");
    assert_eq!(
        api_rows.get("count").expect("row").get("default"),
        Some(&serde_json::json!(10))
    );
    assert_eq!(
        api_rows.get("base-url").expect("row").get("default"),
        Some(&serde_json::json!("https://api.deepseek.com/v1/tools"))
    );
}

/// The nested-group probes: the enum and range constraints refuse
/// inside the sub-objects, unknown nested keys refuse, and the
/// flat legacy keys stay untouched alongside.
#[test]
fn builtin_config_rejects_bad_web_group_values() {
    let schema = lookup("fr-tools-builtin").expect("the builtin-tools declaration");
    let out_of_range = validate(
        schema,
        &serde_json::json!({
            "allow-parallel-in-progress": true, "sample-over-cap-glob-results": false,
            "web-deepseek-api": { "count": 51 },
        }),
    );
    assert!(
        out_of_range
            .iter()
            .any(|violation| violation.path.contains("count")),
        "{out_of_range:?}"
    );
    let bad_enum = validate(
        schema,
        &serde_json::json!({
            "allow-parallel-in-progress": true, "sample-over-cap-glob-results": false,
            "web-search-perplexity": { "search-recency": "hour" },
        }),
    );
    assert!(
        bad_enum
            .iter()
            .any(|violation| violation.path.contains("search-recency")),
        "{bad_enum:?}"
    );
    let unknown_key = validate(
        schema,
        &serde_json::json!({
            "allow-parallel-in-progress": true, "sample-over-cap-glob-results": false,
            "web": { "searchProvider": "exa" },
        }),
    );
    assert!(
        unknown_key
            .iter()
            .any(|violation| violation.message.contains("unknown key")),
        "{unknown_key:?}"
    );
    // The search budget accepts the deployed override shape.
    let accepted = validate(
        schema,
        &serde_json::json!({
            "allow-parallel-in-progress": true, "sample-over-cap-glob-results": false,
            "tool-web": { "search-timeout-ms": 60_000.0 },
        }),
    );
    assert!(accepted.is_empty(), "{accepted:?}");
}

/// The search-bounds and enum probes over the flat row.
#[test]
fn builtin_config_pins_session_query_probes() {
    let schema = lookup("fr-tools-builtin").expect("the builtin-tools declaration");
    assert_eq!(
        first_message(
            schema,
            &serde_json::json!({
                "allow-parallel-in-progress": true, "sample-over-cap-glob-results": false,
                "allow-parallel-in-progress": true, "sample-over-cap-glob-results": false,
                "max-search-results": 0,
            })
        ),
        "below minimum"
    );
    assert_eq!(
        first_message(
            schema,
            &serde_json::json!({
                "allow-parallel-in-progress": true, "sample-over-cap-glob-results": false,
                "allow-parallel-in-progress": true, "sample-over-cap-glob-results": false,
                "search-timeout-ms": 0,
            })
        ),
        "below minimum"
    );
    assert_eq!(
        first_message(
            schema,
            &serde_json::json!({
                "allow-parallel-in-progress": true, "sample-over-cap-glob-results": false,
                "allow-parallel-in-progress": true, "sample-over-cap-glob-results": false,
                "search-timeout-ms": 2_147_483_648i64,
            })
        ),
        "above maximum"
    );
    assert_eq!(
        first_message(
            schema,
            &serde_json::json!({
                "allow-parallel-in-progress": true, "sample-over-cap-glob-results": false,
                "allow-parallel-in-progress": true, "sample-over-cap-glob-results": false,
                "max-search-results": 1.5,
            })
        ),
        "expected integer"
    );
    assert!(
        violations_empty(
            schema,
            &serde_json::json!({
                "allow-parallel-in-progress": true, "sample-over-cap-glob-results": false,
                "allow-parallel-in-progress": true, "sample-over-cap-glob-results": false,
                "max-search-results": 1,
                "search-timeout-ms": 30_000,
            })
        ),
        "the boundary values validate"
    );
}

#[test]
fn builtin_config_pins_session_query_boundaries() {
    let schema = lookup("fr-tools-builtin").expect("the builtin-tools declaration");
    for key in [
        "journal-mode",
        "default-limit",
        "max-limit",
        "snippet-chars",
        "persisted-read-concurrency",
        "prepared-session-cache-size",
    ] {
        let mut value = serde_json::json!({
            "allow-parallel-in-progress": true, "sample-over-cap-glob-results": false,
        });
        value
            .as_object_mut()
            .expect("object")
            .insert(key.to_owned(), serde_json::json!(1));
        let violations = validate(schema, &value);
        assert!(
            violations
                .iter()
                .any(|violation| violation.message.contains("unknown key")),
            "the stale key {key} is refused as unknown: {violations:?}"
        );
    }
}

/// The dsh-tool-ask-user and dsh-plan-mode rows plus the two
/// session-read bound probes the earlier session-query tests leave
/// uncovered (the 16d batch-3 binding surface).
#[test]
fn builtin_config_pins_ask_user_plan_mode_and_read_bounds() {
    let schema = lookup("fr-tools-builtin").expect("the builtin-tools declaration");
    let projected = to_json_schema(schema);
    let rows = projected
        .pointer("/anyOf/0/properties")
        .expect("projection properties");
    assert_eq!(
        rows.get("mode").expect("row").get("default"),
        Some(&serde_json::json!("legacy"))
    );
    assert_eq!(
        rows.get("timeout").expect("row").get("default"),
        Some(&serde_json::json!(120.0))
    );
    // The mode enum refuses unknown selections; the timeout row is
    // a plain number (the dsh config-catalog row; the timed
    // -1|1..2147483 union rides the tool body validation).
    assert_eq!(
        first_message(
            schema,
            &serde_json::json!({
                "allow-parallel-in-progress": true, "sample-over-cap-glob-results": false,
                "allow-parallel-in-progress": true, "sample-over-cap-glob-results": false,
                "mode": "fast",
            })
        ),
        "value not in candidates"
    );
    assert_eq!(
        first_message(
            schema,
            &serde_json::json!({
                "allow-parallel-in-progress": true, "sample-over-cap-glob-results": false,
                "allow-parallel-in-progress": true, "sample-over-cap-glob-results": false,
                "timeout": "120s",
            })
        ),
        "expected number"
    );
    assert!(
        violations_empty(
            schema,
            &serde_json::json!({
                "allow-parallel-in-progress": true, "sample-over-cap-glob-results": false,
            })
        ),
        "the minimal builtin row validates (the plan-mode section is baked, not configured)"
    );
    // The session-read bound keys moved out of this row: the search
    // provider declares its own limits and the session-query engine runs
    // the baked defaults.
    for key in ["snippet-chars", "persisted-read-concurrency"] {
        let mut value = serde_json::json!({
            "allow-parallel-in-progress": true, "sample-over-cap-glob-results": false,
        });
        value
            .as_object_mut()
            .expect("object")
            .insert(key.to_owned(), serde_json::json!(0));
        let message = first_message(schema, &value);
        assert!(
            message.contains("unknown key"),
            "the stale key {key} is refused as unknown: {message}"
        );
    }
}

/// The 16e tool-terminal and merged persistent family ride the
/// fr-tools-builtin row: defaults project and the closed face
/// rejects undeclared keys.
#[test]
fn builtin_config_pins_terminal_tool_group() {
    let schema = lookup("fr-tools-builtin").expect("the builtin-tools declaration");
    let projected = to_json_schema(schema);
    let rows = projected
        .pointer("/anyOf/0/properties")
        .expect("projection properties");
    for (key, expected) in [
        ("enable-run-in-background", serde_json::json!(true)),
        ("max-result-bytes", serde_json::json!(262_144)),
        ("backend-type", serde_json::json!("shell")),
        ("timeout-ms", serde_json::json!(300_000.0)),
        ("max-output-chars", serde_json::json!(16_000.0)),
        (
            "description",
            serde_json::json!(
                "Run commands in a persistent bash shell. State, including the current directory and exported environment variables, persists across calls for this agent."
            ),
        ),
    ] {
        let row = rows
            .get(key)
            .unwrap_or_else(|| panic!("projection carries {key}"));
        assert_eq!(row.get("default"), Some(&expected));
    }
    assert!(violations_empty(
        schema,
        &serde_json::json!({"allow-parallel-in-progress": true, "sample-over-cap-glob-results": false, "backend-type": "pty-x", "timeout-ms": 1000.0, "max-output-chars": 100.0, "description": "x"})
    ));
    assert_eq!(
        first_message(
            schema,
            &serde_json::json!({"allow-parallel-in-progress": true, "sample-over-cap-glob-results": false, "max-result-bytes": 63})
        ),
        "below minimum"
    );
}
/// The 16f batch-2 skill family: the three groups pin their dsh
/// key sets, defaults, and range bounds (the tool-lsp judgment),
/// and the range bounds refuse inside the nested objects.
#[expect(
    clippy::too_many_lines,
    reason = "the pin mirrors the dsh skill-family configs one arm per group; splitting it would hide the correspondence"
)]
#[test]
fn builtin_config_pins_skill_groups() {
    let schema = lookup("fr-tools-builtin").expect("the builtin-tools declaration");
    let Schema::Object { properties, .. } = schema else {
        panic!("the builtin-tools declaration is an object");
    };
    let skill = properties
        .iter()
        .find(|property| property.name == "skill")
        .expect("the skill group declaration");
    let Schema::Object {
        properties: rows,
        additional_properties,
        ..
    } = &skill.schema
    else {
        panic!("the skill group is an object");
    };
    assert!(
        !additional_properties,
        "the skill group refuses unknown keys"
    );
    let names: Vec<_> = rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, vec!["collect-cache-max-entries"]);
    let Schema::Integer {
        min, max, default, ..
    } = &rows[0].schema
    else {
        panic!("collect-cache-max-entries is an integer row");
    };
    assert_eq!(
        (min, max, default),
        (&Some(1), &Some(super::MAX_SAFE_INTEGER), &Some(128))
    );

    let filesystem = properties
        .iter()
        .find(|property| property.name == "skill-filesystem")
        .expect("the skill-filesystem group declaration");
    let Schema::Object {
        properties: rows,
        additional_properties,
        ..
    } = &filesystem.schema
    else {
        panic!("the skill-filesystem group is an object");
    };
    assert!(
        !additional_properties,
        "the skill-filesystem group refuses unknown keys"
    );
    let names: Vec<_> = rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "provider-name",
            "include-default-roots",
            "fr-home",
            "agents-home",
            "custom-skill-dirs",
            "watch",
            "watch-use-polling",
            "watch-stability-threshold-ms",
            "watch-poll-interval-ms",
            "watch-max-projects",
            "watch-follow-symlinks",
            "bundled-skill-dir",
        ]
    );
    let defaults: Vec<_> = rows
        .iter()
        .map(|row| match &row.schema {
            Schema::Integer { default, .. } => default.map(serde_json::Value::from),
            Schema::Number { default, .. } => default.map(serde_json::Value::from),
            Schema::Boolean { default, .. } => default.map(serde_json::Value::from),
            Schema::String { default, .. } => default.clone().map(serde_json::Value::from),
            _ => None,
        })
        .collect();
    assert_eq!(
        defaults,
        [
            Some(serde_json::json!("filesystem")),
            Some(serde_json::json!(true)),
            None,
            None,
            None,
            Some(serde_json::json!(true)),
            Some(serde_json::json!(false)),
            Some(serde_json::json!(200)),
            Some(serde_json::json!(100)),
            Some(serde_json::json!(128)),
            Some(serde_json::json!(true)),
            None,
        ]
    );

    let tool_skill = properties
        .iter()
        .find(|property| property.name == "tool-skill")
        .expect("the tool-skill group declaration");
    let Schema::Object {
        properties: rows,
        additional_properties,
        ..
    } = &tool_skill.schema
    else {
        panic!("the tool-skill group is an object");
    };
    assert!(
        !additional_properties,
        "the tool-skill group refuses unknown keys"
    );
    let names: Vec<_> = rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, vec!["catalog-description-max-length"]);
    let Schema::Integer { min, default, .. } = &rows[0].schema else {
        panic!("catalog-description-max-length is an integer row");
    };
    assert_eq!((min, default), (&Some(3), &Some(500)));

    let projected = to_json_schema(schema);
    let rows = projected
        .pointer("/anyOf/0/properties/tool-skill/anyOf/0/properties")
        .expect("nested tool-skill projection");
    assert_eq!(
        rows.get("catalog-description-max-length")
            .expect("row")
            .get("default"),
        Some(&serde_json::json!(500))
    );

    // The range bounds refuse inside the nested objects (the
    // web-groups judgment).
    let below_minimum = validate(
        schema,
        &serde_json::json!({
            "skill": { "collect-cache-max-entries": 0 },
        }),
    );
    assert!(
        below_minimum
            .iter()
            .any(|violation| violation.path.contains("collect-cache-max-entries")),
        "{below_minimum:?}"
    );
    let below_catalog_floor = validate(
        schema,
        &serde_json::json!({
            "tool-skill": { "catalog-description-max-length": 2 },
        }),
    );
    assert!(
        below_catalog_floor
            .iter()
            .any(|violation| violation.path.contains("catalog-description-max-length")),
        "{below_catalog_floor:?}"
    );
    let below_watch_floor = validate(
        schema,
        &serde_json::json!({
            "skill-filesystem": { "watch-stability-threshold-ms": 0 },
        }),
    );
    assert!(
        below_watch_floor
            .iter()
            .any(|violation| violation.path.contains("watch-stability-threshold-ms")),
        "{below_watch_floor:?}"
    );
    let unknown_nested_key = validate(
        schema,
        &serde_json::json!({
            "skill-filesystem": { "watchMaxProjects": 4 },
        }),
    );
    assert!(
        !unknown_nested_key.is_empty(),
        "the camelCase dsh key is not an fr key"
    );
}

/// The fr-compaction row pins the dsh compaction-basic schemastery
/// face: eleven optional top-level keys, the required provider/model
/// identity pair inside each policy entry, and the closed object faces.
#[test]
fn compaction_config_pins_the_policy_table() {
    let schema = lookup("fr-compaction").expect("the compaction declaration");
    let Schema::Object {
        properties,
        additional_properties,
        ..
    } = schema
    else {
        panic!("the compaction declaration is an object");
    };
    assert!(!additional_properties);
    let names: Vec<_> = properties
        .iter()
        .map(|property| property.name.as_str())
        .collect();
    assert_eq!(
        names,
        vec![
            "threshold-ratio",
            "headroom-tokens",
            "retain-tail",
            "retain-ratio",
            "retain-tokens",
            "quote-ratio",
            "quote-tokens",
            "quote-before-summary",
            "include-failed-tool-calls",
            "summarization-provider",
            "summarization-model",
            "max-tokens",
            "min-summary-tokens",
            "max-summary-omissions",
            "summary-tool-result-limits",
            "max-pressure-failures",
            "max-overflow-retries",
            "model-policies",
            "auto",
            "threshold-chars",
            "head-chars",
            "tail-chars",
            "max-inline-tokens",
            "spill-root",
            "cleanup-period-days",
        ]
    );
    // Every key is optional; the defaults live in resolution.
    assert!(
        violations_empty(schema, &serde_json::json!({})),
        "an empty config validates"
    );
    // The closed face rejects undeclared keys.
    assert_eq!(
        first_message(schema, &serde_json::json!({"models": {}})),
        "unknown key `models`"
    );
    // The integer and number faces reject their probes.
    assert_eq!(
        first_message(schema, &serde_json::json!({"headroom-tokens": -1})),
        "below minimum"
    );
    assert_eq!(
        first_message(schema, &serde_json::json!({"max-tokens": 0})),
        "below minimum"
    );
    assert_eq!(
        first_message(schema, &serde_json::json!({"max-summary-omissions": 1.5})),
        "expected integer"
    );
    // Each policy entry carries the required identity pair.
    assert!(violations_empty(
        schema,
        &serde_json::json!({"model-policies": [{"provider": "p", "model": "m"}]})
    ));
    assert_eq!(
        first_message(
            schema,
            &serde_json::json!({"model-policies": [{"model": "m"}]})
        ),
        "missing required key `provider`"
    );
    let below_headroom_floor = validate(
        schema,
        &serde_json::json!({"model-policies": [{"provider": "p", "model": "m", "headroom-tokens": -1}]}),
    );
    assert!(
        below_headroom_floor
            .iter()
            .any(|violation| violation.path.contains("headroom-tokens")),
        "{below_headroom_floor:?}"
    );
    // The nested policy object projects the closed face.
    let projected = to_json_schema(schema);
    assert_eq!(
        projected.pointer(
            "/anyOf/0/properties/model-policies/anyOf/0/items/anyOf/0/\
             additionalProperties"
        ),
        Some(&serde_json::json!(false))
    );
}
#[test]
fn llm_deepseek_rail_declares_the_defaults() {
    let schema = lookup("fr-llm-deepseek").expect("the rail declaration");
    // The declared defaults are the model selection rail's values the
    // host reads (the dsh base agent-default-model row twin).
    assert_eq!(
        crate::registry::string_default("fr-llm-deepseek", "provider").as_deref(),
        Some("deepseek-official")
    );
    assert_eq!(
        crate::registry::string_default("fr-llm-deepseek", "model").as_deref(),
        Some("deepseek-flash")
    );
    // The effort key declares no default (absent stays absent); the
    // endpoint key is a free-form string without candidates.
    assert_eq!(
        crate::registry::string_default("fr-llm-deepseek", "reasoning-effort"),
        None
    );
    let violations = validate(
        schema,
        &serde_json::json!({"model": "m", "reasoning-effort": "nope", "models": []}),
    );
    let messages: Vec<&str> = violations.iter().map(|v| v.message.as_str()).collect();
    assert!(
        messages.contains(&"value not in candidates"),
        "{messages:?}"
    );
    // The undeclared deployment keys stay open (additionalProperties).
    assert!(violations_empty(schema, &serde_json::json!({"models": []})));
}

#[test]
fn provider_rails_validate_the_providers_object() {
    let schema = lookup("fr-llm-openai").expect("the openai rail");
    assert!(violations_empty(
        schema,
        &serde_json::json!({
            "provider": "openai",
            "model": "mock-model",
            "providers": {"openai": {"api": "openai-completions"}}
        })
    ));
    assert!(violations_empty(
        schema,
        &serde_json::json!({"providers": {}})
    ));
    assert_eq!(
        first_message(schema, &serde_json::json!({"providers": []})),
        "expected object"
    );
    assert_eq!(
        first_message(schema, &serde_json::json!({"unknown": 1})),
        "unknown key `unknown`"
    );
    let anthropic = lookup("fr-llm-anthropic").expect("the anthropic rail");
    assert!(violations_empty(
        anthropic,
        &serde_json::json!({"providers": {"anthropic": {"api": "anthropic-messages"}}})
    ));
}
#[test]
fn projection_cache_config_requires_positive_throttles() {
    let schema = lookup("fr-session-projection-cache").expect("the cache rail");
    assert!(violations_empty(
        schema,
        &serde_json::json!({"write-every-events": 200, "write-interval-ms": 5000})
    ));
    assert_eq!(
        first_message(schema, &serde_json::json!({})),
        "missing required key `write-every-events`"
    );
    assert_eq!(
        first_message(
            schema,
            &serde_json::json!({"write-every-events": 0, "write-interval-ms": 5000})
        ),
        "below minimum"
    );
    assert_eq!(
        first_message(
            schema,
            &serde_json::json!({"write-every-events": 200, "write-interval-ms": 0})
        ),
        "below minimum"
    );
    assert_eq!(
        first_message(
            schema,
            &serde_json::json!({"write-every-events": "200", "write-interval-ms": 5000})
        ),
        "expected integer"
    );
}
// The session-title rail pins the three required fallback and
// accepted-title limits with no defaults (the bundle rows supply
// 5/40/80); the cross-field bound is the activation-time revalidation,
// not a schema clause.
#[test]
fn session_title_rail_pins_the_three_required_limits() {
    let schema = lookup("fr-session-title").expect("the session-title declaration");
    let Schema::Object {
        properties,
        additional_properties,
        ..
    } = schema
    else {
        panic!("the session-title declaration is an object");
    };
    assert!(!additional_properties);
    let names: Vec<_> = properties
        .iter()
        .map(|property| property.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "fallback-max-words",
            "fallback-max-bytes",
            "max-title-bytes"
        ]
    );
    for property in properties.iter() {
        let Schema::Integer {
            min, max, default, ..
        } = &property.schema
        else {
            panic!("{} is an integer", property.name);
        };
        assert!(property.required, "{} is required", property.name);
        assert_eq!(*min, Some(1), "{} floors at one", property.name);
        assert_eq!(*max, None, "{} has no ceiling", property.name);
        assert_eq!(*default, None, "{} has no default", property.name);
    }
    let full = serde_json::json!({
        "fallback-max-words": 5,
        "fallback-max-bytes": 40,
        "max-title-bytes": 80,
    });
    assert!(violations_empty(schema, &full));
    assert_eq!(validate(schema, &serde_json::json!({})).len(), 3);
    assert!(
        !validate(
            schema,
            &serde_json::json!({
                "fallback-max-words": 0,
                "fallback-max-bytes": 40,
                "max-title-bytes": 80,
            })
        )
        .is_empty(),
        "a zero limit refuses"
    );
}

// The first-prompt rail pins the two title-length targets plus the
// three shared execution controls, all required with the timeout ceiling
// at the shared timer bound; the route moved into the auxiliary-model
// slot rows.
#[test]
fn first_prompt_llm_rail_pins_targets_and_execution_controls() {
    let schema = lookup("fr-session-title-first-prompt-llm").expect("the first-prompt declaration");
    let Schema::Object {
        properties,
        additional_properties,
        ..
    } = schema
    else {
        panic!("the first-prompt declaration is an object");
    };
    assert!(!additional_properties);
    let names: Vec<_> = properties
        .iter()
        .map(|property| property.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "target-words",
            "target-cjk-characters",
            "max-input-bytes",
            "max-output-tokens",
            "timeout-ms",
        ]
    );
    let timeout = properties
        .iter()
        .find(|property| property.name == "timeout-ms")
        .expect("the timeout key");
    let Schema::Integer { min, max, .. } = &timeout.schema else {
        panic!("timeout-ms is an integer");
    };
    assert_eq!(*min, Some(1));
    assert_eq!(*max, Some(2_147_483_647));
    let full = serde_json::json!({
        "target-words": 5,
        "target-cjk-characters": 10,
        "max-input-bytes": 4096,
        "max-output-tokens": 4096,
        "timeout-ms": 60000,
    });
    assert!(violations_empty(schema, &full));
    assert_eq!(validate(schema, &serde_json::json!({})).len(), 5);
    assert!(
        !validate(
            schema,
            &serde_json::json!({
                "target-words": 5,
                "target-cjk-characters": 10,
                "max-input-bytes": 4096,
                "max-output-tokens": 4096,
                "timeout-ms": 2_147_483_648_u64,
            })
        )
        .is_empty(),
        "a ceiling overrun refuses"
    );
}

#[test]
fn auxiliary_model_rows_suppress_the_auto_generated_settings_form() {
    assert!(
        !auto_generate("fr-auxiliary-model"),
        "the auxiliary-model row renders its custom page"
    );
    assert!(
        !auto_generate("fr-auxiliary-model-slot"),
        "every auxiliary-model task row renders its custom page"
    );
    assert!(auto_generate("fr-web"), "other rows keep the schema form");
    assert!(
        auto_generate("fr-mcp-manager"),
        "other rows keep the schema form"
    );
}
