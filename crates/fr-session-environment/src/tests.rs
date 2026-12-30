use crate::plugin_shell::{
    ShellState, context_text, descriptor_json, is_execution_absolute, other_directories,
    usable_from, within,
};
use fr_host_link::HostLink;
use serde_json::json;

#[test]
fn descriptor_provides_and_injects_the_environment_plugin() {
    let descriptor: serde_json::Value =
        serde_json::from_str(&descriptor_json()).expect("descriptor JSON");
    assert_eq!(descriptor["name"], json!("fr-session-environment"));
    assert_eq!(descriptor["provide"], json!(["session-environment"]));
    assert_eq!(
        descriptor["inject"],
        json!([
            "fs",
            "sandbox-policy",
            "system-prompt",
            "session-persistence",
            "workspace"
        ])
    );
    assert_eq!(
        descriptor["listen"],
        json!({
            "agent/created": 1,
            "agent/pre-step": 2,
            "session/disposed": 3,
        })
    );
}

#[test]
fn other_directories_exclude_the_header_cwd_in_order() {
    let resources = vec![
        "/repo".to_owned(),
        "/shared".to_owned(),
        "/extra".to_owned(),
    ];
    assert_eq!(
        other_directories(&resources, Some("/repo")),
        vec!["/shared".to_owned(), "/extra".to_owned()]
    );
    assert_eq!(other_directories(&resources, None), resources);
}

#[test]
fn usable_directories_filter_missing_nested_and_main_roots() {
    let roots = vec![
        "/ws".to_owned(),
        "/ws/sub".to_owned(),
        "/shared".to_owned(),
        "/shared/child".to_owned(),
        "/missing".to_owned(),
        "relative".to_owned(),
    ];
    let mut inspect = |path: &str| match path {
        "/ws" | "/shared" | "/shared/child" | "/ws/sub" => Some(path.to_owned()),
        _ => None,
    };
    let usable = usable_from(&roots, Some("/ws"), &mut inspect);
    assert_eq!(usable, vec!["/shared".to_owned()]);
    let mut inspect = |path: &str| Some(path.to_owned());
    assert_eq!(
        usable_from(
            &["/main".to_owned(), "/main/sub".to_owned()],
            Some("/main"),
            &mut inspect
        ),
        Vec::<String>::new()
    );
}

#[test]
fn within_and_absolute_helpers_match_the_lexical_rules() {
    assert!(within("/a/b", "/a/b"));
    assert!(within("/a/b", "/a/b/c"));
    assert!(!within("/a/b", "/a/bc"));
    assert!(within("/", "/anything"));
    assert!(is_execution_absolute("/a"));
    assert!(is_execution_absolute("C:/a"));
    assert!(is_execution_absolute("c:\\a"));
    assert!(!is_execution_absolute("a:b"));
    assert!(!is_execution_absolute("relative"));
}

#[test]
fn context_text_names_exactly_the_registered_directories() {
    assert_eq!(context_text(&[]), "");
    assert_eq!(
        context_text(&["/shared".to_owned(), "/extra".to_owned()]),
        "Other directories of this session: [\"/shared\",\"/extra\"]."
    );
}

#[test]
fn context_text_without_a_session_is_empty() {
    let host = fr_wire::vtable::inert_host_exports();
    let state = ShellState::new(HostLink::new(host));
    assert_eq!(state.context_text_for(None), "");
    assert_eq!(state.context_text_for(Some("s1")), "");
}
