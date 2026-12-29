/// The five session-query tables pin their catalog rows (Q97-A:
/// one full-schema pin per tool, the key sets, the required rows,
/// and the enum item lists verbatim).
#[test]
fn session_query_pins_the_catalog_tables() {
    // session_search: 11 keys, `query` required, the semantic-field
    // enum verbatim (dsh 0.4.0: `fields` replaces availability and
    // event_types/event_surfaces).
    let search = super::session_search_parameters();
    let keys = search
        .pointer("/properties")
        .and_then(Value::as_object)
        .expect("session_search properties");
    assert_eq!(keys.len(), 11);
    assert_eq!(
        search["required"],
        serde_json::json!(["query"]),
        "query is the one required row"
    );
    assert_eq!(
        keys.get("query").and_then(|row| row.get("type")),
        Some(&serde_json::json!("string"))
    );
    assert_eq!(
        keys.get("fields")
            .and_then(|row| row.pointer("/items/enum"))
            .and_then(Value::as_array)
            .map(std::vec::Vec::as_slice),
        Some(
            &[
                serde_json::json!("title"),
                serde_json::json!("prompt"),
                serde_json::json!("response"),
                serde_json::json!("thinking"),
                serde_json::json!("tool-call"),
                serde_json::json!("tool-result"),
            ][..]
        ),
    );
    assert!(keys.get("availability").is_none());
    assert!(keys.get("event_types").is_none());
    assert!(keys.get("event_surfaces").is_none());
    assert_eq!(
        keys.get("include_root_sessions")
            .and_then(|row| row.get("type")),
        Some(&serde_json::json!("boolean"))
    );

    // session_event_search: 7 keys, `query` required, the same
    // semantic-field enum.
    let event_search = super::session_event_search_parameters();
    let event_keys = event_search
        .pointer("/properties")
        .and_then(Value::as_object)
        .expect("session_event_search properties");
    assert_eq!(event_keys.len(), 7);
    assert_eq!(event_search["required"], serde_json::json!(["query"]));
    assert_eq!(
        event_keys
            .get("fields")
            .and_then(|row| row.pointer("/items/enum"))
            .and_then(Value::as_array)
            .map(std::vec::Vec::len),
        Some(6)
    );
    assert!(event_keys.get("surfaces").is_none());
    assert!(event_keys.get("event_types").is_none());

    // session_trace: the one optional session_id row, no required.
    let trace = super::session_trace_parameters();
    let trace_keys = trace
        .pointer("/properties")
        .and_then(Value::as_object)
        .expect("session_trace properties");
    assert_eq!(trace_keys.len(), 1);
    assert!(trace.get("required").is_none());

    // session_event_trace: session_id + required seq.
    let event_trace = super::session_event_trace_parameters();
    let event_trace_keys = event_trace
        .pointer("/properties")
        .and_then(Value::as_object)
        .expect("session_event_trace properties");
    assert_eq!(event_trace_keys.len(), 2);
    assert_eq!(event_trace["required"], serde_json::json!(["seq"]));
    assert_eq!(
        event_trace_keys.get("seq").and_then(|row| row.get("type")),
        Some(&serde_json::json!("integer"))
    );

    // session_event_read: session_id + required seq + before/after.
    let event_read = super::session_event_read_parameters();
    let event_read_keys = event_read
        .pointer("/properties")
        .and_then(Value::as_object)
        .expect("session_event_read properties");
    assert_eq!(event_read_keys.len(), 4);
    assert_eq!(event_read["required"], serde_json::json!(["seq"]));
    for key in ["before", "after"] {
        assert_eq!(
            event_read_keys.get(key).and_then(|row| row.get("type")),
            Some(&serde_json::json!("integer")),
            "{key} rides the integer row"
        );
    }
}

use super::*;

/// The bash table pins the nine-sentence description and the
/// full-properties foreground composition.
#[test]
fn bash_table_pins_the_description_and_full_properties() {
    let description = bash_description();
    assert!(description.starts_with("Execute a bash command (`bash -c`)"));
    assert!(description.contains("Managed `$FR_*` variables"));
    assert!(description.ends_with("do not retry another way."));
    let parameters = bash_parameters(true, true, true);
    let keys: Vec<&str> = parameters["properties"]
        .as_object()
        .expect("properties")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        vec![
            "description",
            "command",
            "timeoutMs",
            "workdir",
            "run_in_background",
            "sandbox_permissions",
            "justification"
        ]
    );
    assert_eq!(
        parameters["properties"]["sandbox_permissions"]["enum"],
        json!(["workspace-write", "danger-full-access"])
    );
    assert_eq!(parameters["required"], json!(["description", "command"]));
}

/// The pwsh description carries the Windows appendix only when a
/// confining executor is mounted.
#[test]
fn pwsh_description_gates_the_windows_appendix() {
    let base = pwsh_description(false);
    assert!(base.starts_with("Execute a PowerShell command (`pwsh -Command`)"));
    assert!(base.contains("Managed `$env:FR_*` variables"));
    assert!(!base.contains("ConstrainedLanguage"));
    let full = pwsh_description(true);
    assert!(full.contains("ConstrainedLanguage"));
    assert!(full.ends_with("avoid capturing output."));
}

/// The two web tables pin their catalog rows (Q97-A: one full-schema
/// pin per tool, the key sets, the required rows, and the optional
/// fields verbatim).
#[test]
fn web_tools_pin_the_catalog_tables() {
    // web_search: the one `queries` array row, required, string
    // items, the baked cap inside the catalog description.
    let search = super::web_search_parameters();
    let search_keys = search
        .pointer("/properties")
        .and_then(Value::as_object)
        .expect("web_search properties");
    assert_eq!(search_keys.len(), 1);
    assert_eq!(search["required"], serde_json::json!(["queries"]));
    assert_eq!(search_keys["queries"]["type"], serde_json::json!("array"));
    assert_eq!(
        search_keys["queries"]["items"],
        serde_json::json!({ "type": "string" })
    );
    assert_eq!(
        search_keys["queries"]["description"],
        serde_json::json!(catalog_gen::WEB_SEARCH_QUERIES_TEXT)
    );
    let search_out = super::web_search_output_schema();
    assert_eq!(search_out["additionalProperties"], serde_json::json!(false));
    let sources = &search_out["properties"]["sources"];
    assert_eq!(sources["required"], serde_json::json!(true));
    assert_eq!(sources["type"], serde_json::json!("array"));
    let source_keys = sources
        .pointer("/items/properties")
        .and_then(Value::as_object)
        .expect("source item properties");
    assert_eq!(
        source_keys.keys().collect::<Vec<_>>(),
        vec!["url", "title", "snippet", "publishedAt"]
    );
    assert_eq!(source_keys["url"]["required"], serde_json::json!(true));
    for optional in ["publishedAt", "snippet", "title"] {
        assert!(
            source_keys[optional].get("required").is_none(),
            "{optional} stays optional"
        );
    }
    assert_eq!(
        search_out["properties"]["truncated"],
        serde_json::json!({ "type": "boolean", "required": true })
    );
    assert_eq!(
        search_out["properties"]["content"],
        serde_json::json!({ "type": "string" })
    );

    // web_fetch: the one `url` row, required; the body union's two
    // kind arms; the status integer; the truncation flag.
    let fetch = super::web_fetch_parameters();
    let fetch_keys = fetch
        .pointer("/properties")
        .and_then(Value::as_object)
        .expect("web_fetch properties");
    assert_eq!(fetch_keys.len(), 1);
    assert_eq!(fetch["required"], serde_json::json!(["url"]));
    assert_eq!(fetch_keys["url"]["type"], serde_json::json!("string"));
    assert_eq!(
        fetch_keys["url"]["description"],
        serde_json::json!(catalog_gen::WEB_FETCH_URL_TEXT)
    );
    let fetch_out = super::web_fetch_output_schema();
    assert_eq!(fetch_out["additionalProperties"], serde_json::json!(false));
    let fetch_fields = fetch_out["properties"].as_object().expect("fetch fields");
    assert_eq!(
        fetch_fields.keys().collect::<Vec<_>>(),
        vec!["url", "statusCode", "body", "truncated"]
    );
    assert_eq!(fetch_fields["url"]["required"], serde_json::json!(true));
    assert_eq!(
        fetch_fields["statusCode"]["type"],
        serde_json::json!("integer")
    );
    assert_eq!(
        fetch_fields["statusCode"]["required"],
        serde_json::json!(true)
    );
    let arms = fetch_fields["body"]["oneOf"]
        .as_array()
        .expect("body oneOf");
    assert_eq!(arms.len(), 2);
    for (arm, kind) in arms.iter().zip(["html", "text"]) {
        assert_eq!(arm["additionalProperties"], serde_json::json!(false));
        let arm_keys = arm["properties"].as_object().expect("arm properties");
        assert_eq!(arm_keys.keys().collect::<Vec<_>>(), vec!["kind", "content"]);
        assert_eq!(arm_keys["kind"]["const"], serde_json::json!(kind));
        assert_eq!(arm_keys["kind"]["required"], serde_json::json!(true));
        assert_eq!(arm_keys["content"]["required"], serde_json::json!(true));
    }
    assert_eq!(fetch_fields["body"]["required"], serde_json::json!(true));
    assert_eq!(
        fetch_fields["truncated"],
        serde_json::json!({ "type": "boolean", "required": true })
    );
}

/// The workspace-dependencies tables pin their catalog rows
/// (Q97-A: the empty parameter object and the six-field output
/// union with its absent-arm descriptions).
#[test]
fn load_workspace_dependencies_pins_the_catalog_tables() {
    let parameters = super::load_workspace_dependencies_parameters();
    assert_eq!(
        parameters,
        serde_json::json!({ "type": "object", "properties": {} })
    );
    let output = super::load_workspace_dependencies_output_schema();
    let fields = output["properties"].as_object().expect("output fields");
    assert_eq!(
        fields.keys().collect::<Vec<_>>(),
        vec![
            "python",
            "node",
            "pnpm",
            "pythonPackages",
            "nodePackages",
            "pythonDistributions"
        ]
    );
    for required in ["python", "pythonPackages", "pythonDistributions"] {
        assert_eq!(
            fields[required]["required"],
            serde_json::json!(true),
            "{required}"
        );
    }
    for optional in ["node", "pnpm", "nodePackages"] {
        assert!(
            fields[optional].get("required").is_none(),
            "{optional} stays optional"
        );
    }
    assert_eq!(
        fields["pythonDistributions"]["additionalProperties"],
        serde_json::json!(true)
    );
}

/// The `plugin_manager` tables pin their catalog rows (Q97-A:
/// the ten rows, the required action enum, and the string output).
#[test]
fn plugin_manager_pins_the_catalog_table() {
    let parameters = super::plugin_manager_parameters();
    let keys = parameters
        .pointer("/properties")
        .and_then(Value::as_object)
        .expect("plugin_manager properties");
    assert_eq!(
        keys.keys().collect::<Vec<_>>(),
        vec![
            "action",
            "target",
            "enabled",
            "runtimeVersion",
            "acceptRisk",
            "approvedBuilds",
            "registry",
            "offset",
            "limit",
        ]
    );
    assert_eq!(
        keys["action"]["enum"],
        serde_json::json!([
            "list_plugins",
            "list_bundles",
            "set_plugin",
            "set_bundle",
            "install_bundle",
            "remove_bundle",
            "list_version_exemptions",
            "set_version_exemption",
        ])
    );
    assert_eq!(keys["action"]["required"], serde_json::json!(true));
    assert_eq!(keys["action"]["type"], serde_json::json!("string"));
    assert_eq!(keys["target"]["type"], serde_json::json!("string"));
    assert!(keys["target"].get("required").is_none());
    assert_eq!(keys["enabled"]["type"], serde_json::json!("boolean"));
    assert_eq!(keys["runtimeVersion"]["type"], serde_json::json!("string"));
    assert_eq!(keys["acceptRisk"]["type"], serde_json::json!("boolean"));
    assert_eq!(keys["approvedBuilds"]["type"], serde_json::json!("array"));
    assert_eq!(
        keys["approvedBuilds"]["items"],
        serde_json::json!({ "type": "string" })
    );
    assert_eq!(keys["registry"]["type"], serde_json::json!("string"));
    assert_eq!(keys["offset"]["type"], serde_json::json!("number"));
    assert_eq!(keys["limit"]["type"], serde_json::json!("number"));
    for row in [
        "target",
        "enabled",
        "runtimeVersion",
        "acceptRisk",
        "approvedBuilds",
        "registry",
        "offset",
        "limit",
    ] {
        assert!(keys[row].get("required").is_none(), "optional: {row}");
        assert_ne!(keys[row]["description"].as_str().expect("text"), "");
    }
    assert_eq!(
        super::plugin_manager_output_schema(),
        serde_json::json!({ "type": "string" })
    );
}

/// The `skill` tables pin their catalog rows (Q97-A: the one
/// required name row with its description verbatim, the three-arm
/// resource-base oneOf with `const` discriminators, and the
/// additionalProperties faces).
#[test]
fn skill_pins_the_catalog_table() {
    let parameters = super::skill_parameters();
    let keys = parameters
        .pointer("/properties")
        .and_then(Value::as_object)
        .expect("skill properties");
    assert_eq!(
        keys.keys().collect::<Vec<_>>(),
        vec!["name"],
        "the name row is the only parameter"
    );
    assert_eq!(keys["name"]["type"], serde_json::json!("string"));
    assert_eq!(keys["name"]["required"], serde_json::json!(true));
    assert_eq!(
        keys["name"]["description"],
        serde_json::json!("The exact skill name from the available skills list.")
    );
    let output = super::skill_output_schema();
    assert_eq!(output["type"], serde_json::json!("object"));
    assert_eq!(output["additionalProperties"], serde_json::json!(false));
    let fields = output
        .pointer("/properties")
        .and_then(Value::as_object)
        .expect("skill output properties");
    assert_eq!(
        fields.keys().collect::<Vec<_>>(),
        vec!["name", "provider", "resourceBase", "content"],
    );
    for row in ["name", "provider", "content"] {
        assert_eq!(fields[row]["type"], serde_json::json!("string"), "{row}");
        assert_eq!(fields[row]["required"], serde_json::json!(true), "{row}");
    }
    let arms = fields["resourceBase"]
        .get("oneOf")
        .and_then(Value::as_array)
        .expect("resourceBase oneOf");
    assert_eq!(arms.len(), 3);
    let expects = [
        ("directory", "path"),
        ("url", "url"),
        ("opaque", "description"),
    ];
    for (arm, (kind, field)) in arms.iter().zip(expects) {
        assert_eq!(arm["type"], serde_json::json!("object"));
        assert_eq!(arm["additionalProperties"], serde_json::json!(false));
        assert_eq!(arm["properties"]["kind"]["const"], serde_json::json!(kind));
        assert_eq!(
            arm["properties"]["kind"]["required"],
            serde_json::json!(true)
        );
        assert_eq!(
            arm["properties"][field]["type"],
            serde_json::json!("string")
        );
        assert_eq!(
            arm["properties"][field]["required"],
            serde_json::json!(true)
        );
        assert_eq!(arm["properties"].as_object().expect("arm fields").len(), 2);
    }
}

/// The working-directory tables pin their catalog rows (Q97-A: the
/// full-schema pin — the one optional `cd` row and the one
/// required `cwd` output row, verbatim texts included).
#[test]
fn working_directory_tools_pin_the_catalog_tables() {
    let parameters = super::working_directory_parameters();
    assert_eq!(parameters["type"], serde_json::json!("object"));
    assert!(parameters.get("required").is_none());
    let keys = parameters
        .pointer("/properties")
        .and_then(Value::as_object)
        .expect("working_directory properties");
    assert_eq!(keys.len(), 1);
    assert_eq!(keys["cd"]["type"], serde_json::json!("string"));
    assert_eq!(
        keys["cd"]["description"],
        serde_json::json!(catalog_gen::WORKING_DIRECTORY_CD_TEXT)
    );
    let output = super::working_directory_output_schema();
    assert_eq!(output["additionalProperties"], serde_json::json!(false));
    let fields = output["properties"].as_object().expect("cwd fields");
    assert_eq!(fields.keys().collect::<Vec<_>>(), vec!["cwd"]);
    assert_eq!(fields["cwd"]["type"], serde_json::json!("string"));
    assert_eq!(fields["cwd"]["required"], serde_json::json!(true));
    assert_eq!(
        fields["cwd"]["description"],
        serde_json::json!(catalog_gen::WORKING_DIRECTORY_CWD_TEXT)
    );
}

/// The inspect pair pins their catalog rows (Q97-A: the query's
/// four rows and the list's empty object, verbatim texts
/// included). The query table is compiled from the author DSL: the
/// per-property required flags fold into the root `required` array
/// and the `input` `json` row lowers to the annotation-only form
/// (no bogus `"type": "json"`, which the provider rejects).
#[test]
fn cordis_inspect_tools_pin_the_catalog_tables() {
    let list = super::cordis_inspect_list_parameters();
    assert_eq!(
        list,
        serde_json::json!({ "type": "object", "properties": {} })
    );
    let query = super::cordis_inspect_query_parameters();
    let keys = query
        .pointer("/properties")
        .and_then(Value::as_object)
        .expect("query properties");
    assert_eq!(
        keys.keys().collect::<Vec<_>>(),
        vec!["platform", "provider", "method", "input"]
    );
    assert_eq!(
        keys["platform"]["enum"],
        serde_json::json!(["host", "client"])
    );
    // The per-property requireds fold into the root required array
    // (the compiled parameter table never carries a nested
    // `required: true`).
    assert_eq!(
        query["required"],
        serde_json::json!(["platform", "provider", "method"])
    );
    for key in ["platform", "provider", "method", "input"] {
        assert_eq!(
            keys[key].get("required"),
            None,
            "{key} must not carry a nested required flag"
        );
    }
    assert_eq!(
        keys["platform"]["description"],
        serde_json::json!(catalog_gen::CORDIS_INSPECT_QUERY_PLATFORM_TEXT)
    );
    // The `input` row is any JSON value: the compiled form carries no
    // `type` keyword (annotation-only), never the author `"json"`
    // spelling the provider rejects.
    assert_eq!(
        keys["input"].get("type"),
        None,
        "the input row must compile to the annotation-only form"
    );
    assert_eq!(
        keys["input"]["description"],
        serde_json::json!(catalog_gen::CORDIS_INSPECT_QUERY_INPUT_TEXT)
    );
    // The whole table passes the raw-schema gate the registration and
    // provider faces enforce.
    fr_tools::json_schema::assert_supported_json_schema(&query)
        .expect("the query parameter table is a valid schema");
}

/// The output contract's three union arms carry the exact key sets.
#[test]
fn output_schema_pins_the_three_union_arms() {
    let schema = shell_output_schema();
    let arms = schema["oneOf"].as_array().expect("oneOf");
    assert_eq!(arms.len(), 3);
    let background = arms[0]["properties"].as_object().expect("background");
    assert_eq!(
        background.keys().collect::<Vec<_>>(),
        vec!["kind", "jobId", "cwd"]
    );
    let promoted = arms[1]["properties"].as_object().expect("promoted");
    assert_eq!(
        promoted.keys().collect::<Vec<_>>(),
        vec!["kind", "cwd", "jobId", "timeoutMs", "output"]
    );
    let foreground = arms[2]["properties"].as_object().expect("foreground");
    assert_eq!(foreground.len(), 11);
    assert_eq!(
        arms[2]["properties"]["stdout"]["properties"]["text"]["required"],
        true
    );
    assert_eq!(arms[0]["additionalProperties"], false);
}

/// The six terminal tables pin their catalog rows (Q97-A) and the
/// persistent twins pin their single-command shape; the frozen
/// whole-table comparison and the eight-row scheduling faces ride
/// the same anchor set (splitting would hide the family
/// correspondence).
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the pin mirrors the eight dsh rows one anchor per row; splitting it would hide the family correspondence"
)]
fn terminal_family_pins_the_catalog_tables() {
    // terminal_open: `type` required; the three property rows.
    let open = super::terminal_open_parameters();
    assert_eq!(
        open["required"],
        serde_json::json!(["type"]),
        "type is the one required row"
    );
    assert_eq!(
        open.pointer("/properties/type/description")
            .and_then(Value::as_str),
        Some("Registered terminal backend type, usually \"shell\".")
    );
    // terminal_send: the catalog true-variant carries the
    // background row; the false variant strips it and the
    // description loses the background sentence.
    let send_true = super::terminal_send_parameters(true);
    assert_eq!(
        send_true
            .pointer("/properties")
            .and_then(Value::as_object)
            .expect("rows")
            .len(),
        4
    );
    assert_eq!(
        super::terminal_send_description(true),
        crate::catalog_gen::TERMINAL_SEND_DESCRIPTION
    );
    let send_false = super::terminal_send_parameters(false);
    assert_eq!(
        send_false
            .pointer("/properties")
            .and_then(Value::as_object)
            .expect("rows")
            .len(),
        3
    );
    assert_eq!(
        super::terminal_send_description(false),
        "Send text to a persistent terminal. By default Enter is submitted and the call waits for a prompt, stdin wait, output silence, timeout, or session exit."
    );
    // terminal_read: offset/count optional numbers.
    let read = super::terminal_read_parameters();
    assert_eq!(read["required"], serde_json::json!(["sessionId"]));
    assert!(read.pointer("/properties/offset").is_some());
    assert!(read.pointer("/properties/count").is_some());
    // terminal_signal: the five-signal enum verbatim.
    let signal = super::terminal_signal_parameters();
    assert_eq!(
        signal.pointer("/properties/signal/enum"),
        Some(&serde_json::json!([
            "SIGINT", "SIGTERM", "SIGKILL", "SIGTSTP", "SIGHUP"
        ]))
    );
    // terminal_close: the single session-id row.
    let close = super::terminal_close_parameters();
    assert_eq!(
        close
            .pointer("/properties")
            .and_then(Value::as_object)
            .expect("rows")
            .len(),
        1
    );
    // terminal_list: the empty table.
    let list = super::terminal_list_parameters();
    assert_eq!(
        list.pointer("/properties")
            .and_then(Value::as_object)
            .expect("rows")
            .len(),
        0
    );
    // The persistent twins: one required command row each.
    for parameters in [
        super::persistent_bash_parameters(),
        super::persistent_pwsh_parameters(),
    ] {
        assert_eq!(
            parameters["required"],
            serde_json::json!(["command"]),
            "command is the one required row"
        );
        assert_eq!(
            parameters
                .pointer("/properties")
                .and_then(Value::as_object)
                .expect("rows")
                .len(),
            1
        );
    }
    // The whole tables equal the frozen catalog JSON (the frozen
    // comparison clause; the send true variant carries the
    // background row).
    for (composed, frozen) in [
        (
            super::terminal_open_parameters(),
            crate::catalog_gen::TERMINAL_OPEN_PARAMETERS_JSON,
        ),
        (
            super::terminal_send_parameters(true),
            crate::catalog_gen::TERMINAL_SEND_PARAMETERS_JSON,
        ),
        (
            super::terminal_read_parameters(),
            crate::catalog_gen::TERMINAL_READ_PARAMETERS_JSON,
        ),
        (
            super::terminal_signal_parameters(),
            crate::catalog_gen::TERMINAL_SIGNAL_PARAMETERS_JSON,
        ),
        (
            super::terminal_close_parameters(),
            crate::catalog_gen::TERMINAL_CLOSE_PARAMETERS_JSON,
        ),
        (
            super::terminal_list_parameters(),
            crate::catalog_gen::TERMINAL_LIST_PARAMETERS_JSON,
        ),
        (
            super::persistent_bash_parameters(),
            crate::catalog_gen::BASH_PERSISTENT_PARAMETERS_JSON,
        ),
        (
            super::persistent_pwsh_parameters(),
            crate::catalog_gen::PWSH_PERSISTENT_PARAMETERS_JSON,
        ),
    ] {
        let frozen: Value = serde_json::from_str(frozen).expect("the frozen table parses");
        assert_eq!(composed, frozen);
    }
    // The scheduling faces: the eight registrations stay
    // exclusive (no isConcurrencySafe; fail-closed exclusive),
    // execute under the one service, and carry present-call
    // endpoints; the send row alone rides the full face
    // (presentResult and the output presentationMeta).
    for registration in [
        crate::plugin_shell::terminal_open_registration(),
        crate::plugin_shell::terminal_send_registration(),
        crate::plugin_shell::terminal_read_registration(),
        crate::plugin_shell::terminal_signal_registration(),
        crate::plugin_shell::terminal_close_registration(),
        crate::plugin_shell::terminal_list_registration(),
        crate::plugin_shell::persistent_bash_registration(),
        crate::plugin_shell::persistent_pwsh_registration(),
    ] {
        assert!(
            registration.get("isConcurrencySafe").is_none(),
            "the terminal family stays exclusive"
        );
        assert_eq!(
            registration["execute"]["service"],
            crate::service::SERVICE_NAME
        );
        assert!(registration.get("presentCall").is_some());
    }
    for registration in [
        crate::plugin_shell::terminal_open_registration(),
        crate::plugin_shell::terminal_read_registration(),
        crate::plugin_shell::terminal_signal_registration(),
        crate::plugin_shell::terminal_close_registration(),
        crate::plugin_shell::terminal_list_registration(),
        crate::plugin_shell::persistent_bash_registration(),
        crate::plugin_shell::persistent_pwsh_registration(),
    ] {
        assert!(registration.get("presentResult").is_none());
        assert!(
            registration
                .get("output")
                .expect("output")
                .get("presentationMeta")
                .is_none()
        );
    }
    let send = crate::plugin_shell::terminal_send_registration();
    assert!(send.get("presentResult").is_some());
    assert!(
        send.get("output")
            .expect("output")
            .get("presentationMeta")
            .is_some()
    );
    // The presentation families: the six pending-call card kinds
    // and the persistent terminal card (the presentation faces of
    // the 调度与呈现 clauses).
    assert_eq!(
        crate::terminal_tools::present_call_open(&json!({ "type": "shell" }))["kind"],
        json!("execute")
    );
    let foreground =
        crate::terminal_tools::present_call_send(&json!({ "sessionId": "s1", "text": "ls" }));
    assert_eq!(foreground["card"], json!("terminal"));
    let background = crate::terminal_tools::present_call_send(&json!(
        { "sessionId": "s1", "text": "ls", "run_in_background": true }
    ));
    assert_eq!(background["card"], json!("generic"));
    assert_eq!(background["kind"], json!("execute"));
    assert_eq!(
        crate::terminal_tools::present_call_read(&json!({ "sessionId": "s1" }))["kind"],
        json!("read")
    );
    assert_eq!(
        crate::terminal_tools::present_call_signal(
            &json!({ "sessionId": "s1", "signal": "SIGINT" })
        )["kind"],
        json!("execute")
    );
    assert_eq!(
        crate::terminal_tools::present_call_close(&json!({ "sessionId": "s1" }))["kind"],
        json!("delete")
    );
    assert_eq!(
        crate::terminal_tools::present_call_list()["kind"],
        json!("read")
    );
    let persistent_call =
        crate::persistent::present_call_persistent(&json!({ "command": "cargo test" }));
    assert_eq!(persistent_call["card"], json!("terminal"));
}

/// The terminal output contracts pin the dsh shapes: the shared
/// status union, the snapshot spread with motd, the send oneOf,
/// and the plain-string persistent contract.
#[test]
fn terminal_family_pins_the_output_contracts() {
    // The status union: the two const discriminators.
    let status = super::terminal_session_status_schema();
    assert_eq!(
        status.pointer("/oneOf/0/properties/kind/const"),
        Some(&serde_json::json!("running"))
    );
    assert_eq!(
        status.pointer("/oneOf/1/properties/kind/const"),
        Some(&serde_json::json!("exited"))
    );
    // The open contract: five snapshot rows plus motd.
    let open = super::terminal_open_output_schema();
    let rows = open
        .pointer("/properties")
        .and_then(Value::as_object)
        .expect("rows");
    assert_eq!(rows.len(), 6);
    assert!(rows.contains_key("motd"));
    assert_eq!(
        open.pointer("/properties/sessionId/type"),
        Some(&serde_json::json!("string"))
    );
    // The send contract: the background and foreground arms.
    let send = super::terminal_send_output_schema();
    assert_eq!(
        send.pointer("/oneOf/0/properties/kind/const"),
        Some(&serde_json::json!("background"))
    );
    assert_eq!(
        send.pointer("/oneOf/1/properties/kind/const"),
        Some(&serde_json::json!("foreground"))
    );
    assert_eq!(
        send.pointer("/oneOf/1/properties/waitReason/enum"),
        Some(&serde_json::json!([
            "stdin_read",
            "inferred_idle",
            "timeout",
            "session_exit"
        ]))
    );
    // The read, signal, and close rows.
    let read = super::terminal_read_output_schema();
    assert_eq!(
        read.pointer("/properties")
            .and_then(Value::as_object)
            .expect("rows")
            .len(),
        5
    );
    let signal = super::terminal_signal_output_schema();
    assert_eq!(
        signal.pointer("/properties/delivered/const"),
        Some(&serde_json::json!(true))
    );
    let close = super::terminal_close_output_schema();
    assert_eq!(
        close.pointer("/properties/outcome/enum"),
        Some(&serde_json::json!(["closed", "already-closing"]))
    );
    // The list contract rides the snapshot items.
    let list = super::terminal_list_output_schema();
    assert_eq!(list["type"], serde_json::json!("array"));
    assert!(list.pointer("/items/properties/sessionId").is_some());
    // The persistent pair: the plain string.
    assert_eq!(
        super::persistent_output_schema(),
        serde_json::json!({ "type": "string" })
    );
}
