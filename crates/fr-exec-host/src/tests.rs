use crate::plugin_shell::{ShellState, descriptor_json};
use fr_host_link::HostLink;
use serde_json::{Value, json};

fn state() -> ShellState {
    ShellState::new(HostLink::new(fr_wire::vtable::inert_host_exports()))
}

#[test]
fn descriptor_provides_the_registry_service() {
    let descriptor: Value = serde_json::from_str(&descriptor_json()).expect("descriptor JSON");
    assert_eq!(descriptor["name"], json!("fr-exec-host"));
    assert_eq!(descriptor["provide"], json!(["execHosts"]));
    assert_eq!(descriptor["inject"], json!([]));
}

#[test]
fn register_list_get_and_unregister_round_trip() {
    let state = state();
    let reply: Value = serde_json::from_slice(
        &state
            .serve(
                fr_wire::services::exec_host::METHOD_REGISTER,
                br#"{"handle":"build","displayName":"Build box"}"#,
            )
            .expect("register"),
    )
    .expect("register JSON");
    let token = reply["token"].as_u64().expect("token");
    let list: Value = serde_json::from_slice(
        &state
            .serve(fr_wire::services::exec_host::METHOD_LIST, b"{}")
            .expect("list"),
    )
    .expect("list JSON");
    assert_eq!(
        list["hosts"],
        json!([{ "handle": "build", "displayName": "Build box" }])
    );
    let error = state
        .serve(
            fr_wire::services::exec_host::METHOD_REGISTER,
            br#"{"handle":"build","displayName":"Again"}"#,
        )
        .expect_err("duplicate");
    assert!(error.contains("already registered"), "{error}");
    let removed: Value = serde_json::from_slice(
        &state
            .serve(
                fr_wire::services::exec_host::METHOD_UNREGISTER,
                format!(r#"{{"token":{token}}}"#).as_bytes(),
            )
            .expect("unregister"),
    )
    .expect("unregister JSON");
    assert_eq!(removed["removed"], json!(true));
    let list: Value = serde_json::from_slice(
        &state
            .serve(fr_wire::services::exec_host::METHOD_LIST, b"{}")
            .expect("list"),
    )
    .expect("list JSON");
    assert_eq!(list["hosts"], json!([]));
}
