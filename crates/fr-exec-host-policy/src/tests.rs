use crate::plugin_shell::{
    AllowedHost, BodyError, Config, ShellState, descriptor_json, join_host_path, resolve_config,
    tool_rows,
};
use fr_host_link::HostLink;
use serde_json::{Value, json};

fn state() -> ShellState {
    ShellState::new(
        HostLink::new(fr_wire::vtable::inert_host_exports()),
        Config::default(),
        Vec::new(),
    )
}

#[test]
fn descriptor_provides_and_injects_the_policy_plugin() {
    let descriptor: Value = serde_json::from_str(&descriptor_json()).expect("descriptor JSON");
    assert_eq!(descriptor["name"], json!("fr-exec-host-policy"));
    assert_eq!(descriptor["provide"], json!(["execHostPolicy"]));
    assert_eq!(
        descriptor["inject"],
        json!([
            "agent",
            "execHosts",
            "fs",
            "tools",
            "working-directory",
            "session-persistence",
            "system-prompt",
        ])
    );
    assert_eq!(
        descriptor["listen"],
        json!({
            "agent/created": 1,
            "session/event": 2,
            "session/disposed": 3,
            "working-directory/access": 4,
        })
    );
}

#[test]
fn config_defaults_to_switch_style_and_local_alias() {
    let config = resolve_config(&json!({})).expect("defaults");
    assert_eq!(config.style, "switch");
    assert_eq!(config.local_alias, "local");
    assert!(
        resolve_config(&json!({ "style": "parameter" }))
            .expect_err("parameter style")
            .contains("switch style only")
    );
    resolve_config(&json!({ "local-alias": "" })).expect_err("empty alias");
}

#[test]
fn tool_rows_carry_the_dsh_names_and_schemas() {
    let rows = tool_rows();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["name"], json!("list_host"));
    assert_eq!(rows[0]["conditional"], json!(true));
    assert_eq!(rows[1]["name"], json!("change_host"));
    assert_eq!(rows[1]["parameters"]["required"], json!(["host"]));
    assert_eq!(
        rows[1]["description"],
        json!(
            "Select the host that your following tool calls run on; tool names and parameters stay the same. Tools that do not support the selected host fail; select a host that supports them. Called from a run_code program, the selection applies from the next run_code call, and the program's tool calls stay on its current host."
        )
    );
}

#[test]
fn allowed_hosts_validate_machine_uniqueness() {
    let state = state();
    let local = AllowedHost::Local;
    assert_eq!(local.to_value(), json!({ "kind": "local" }));
    assert_eq!(
        AllowedHost::from_value(&local.to_value()),
        Some(local.clone())
    );
    let exec = AllowedHost::ExecHost {
        id: "build".to_owned(),
        cwd: "/srv".to_owned(),
    };
    assert!(local.same_machine(&AllowedHost::Local));
    assert!(!local.same_machine(&exec));
    assert!(exec.same_machine(&AllowedHost::ExecHost {
        id: "build".to_owned(),
        cwd: "/other".to_owned(),
    }));
    assert!(exec.holds(Some("build")));
    assert!(!exec.holds(None));
    let error = state
        .set_allowed_hosts("s1", &[local.clone(), local])
        .expect_err("duplicate local");
    assert!(error.contains("listed more than once"), "{error}");
    let error = state.set_allowed_hosts("s1", &[]).expect_err("empty");
    assert!(error.contains("at least one host"), "{error}");
}

#[test]
fn render_and_present_call_match_the_dsh_text() {
    let state = state();
    let render: Value = serde_json::from_slice(
        &state
            .serve(
                fr_wire::services::exec_host_policy::METHOD_CHANGE_HOST_RENDER,
                &serde_json::to_vec(&json!({
                    "args": { "host": "dev" },
                    "value": {
                        "host": "dev",
                        "displayName": "Dev machine",
                        "cwd": "/srv/app",
                        "deferred": false,
                    },
                }))
                .unwrap(),
            )
            .expect("render"),
    )
    .expect("render JSON");
    assert_eq!(
        render[0]["text"],
        json!("Tool calls now run on \"dev\" (Dev machine) in \"/srv/app\".")
    );
    let card: Value = serde_json::from_slice(
        &state
            .serve(
                fr_wire::services::exec_host_policy::METHOD_CHANGE_HOST_PRESENT_CALL,
                br#"{"args":{"host":"dev"}}"#,
            )
            .expect("present"),
    )
    .expect("present JSON");
    assert_eq!(card["title"], json!("Change host to dev"));
    let list_render: Value = serde_json::from_slice(
        &state
            .serve(
                fr_wire::services::exec_host_policy::METHOD_LIST_HOST_RENDER,
                &serde_json::to_vec(&json!({
                    "args": {},
                    "value": [{ "host": "local", "displayName": "Local machine" }],
                }))
                .unwrap(),
            )
            .expect("list render"),
    )
    .expect("list render JSON");
    assert_eq!(
        list_render[0]["text"],
        json!("Available hosts:\n\"local\" (\"Local machine\")")
    );
}

#[test]
fn body_error_envelopes_carry_name_code_and_message() {
    let args = BodyError::args("unknown host \"x\"; available hosts: \"local\"");
    assert_eq!(
        args.envelope()["error"],
        json!({
            "name": "ToolArgsError",
            "code": "INVALID_ARGS",
            "message": "invalid arguments: unknown host \"x\"; available hosts: \"local\"",
        })
    );
    let context = BodyError::context_unavailable("change_host requires an owning agent session");
    assert_eq!(
        context.envelope()["error"]["code"],
        json!("TOOL_CONTEXT_UNAVAILABLE")
    );
}

#[test]
fn relative_host_paths_join_and_normalize() {
    assert_eq!(join_host_path("/srv/app", "src"), "/srv/app/src");
    assert_eq!(join_host_path("/srv/app", "../other"), "/srv/other");
    assert_eq!(join_host_path("/srv/app", "."), "/srv/app");
    assert_eq!(join_host_path("/srv/app", ""), "/srv/app");
    assert_eq!(join_host_path("/srv/app", "/abs"), "/abs");
}

#[test]
fn set_current_host_refuses_a_relative_cwd() {
    let state = state();
    let error = state
        .serve(
            fr_wire::services::exec_host_policy::METHOD_SET_CURRENT_HOST,
            br#"{"agent":"s1","host":{"id":"h1","cwd":"relative/dir"}}"#,
        )
        .expect_err("relative cwd");
    assert!(error.contains("absolute path"), "{error}");
}
