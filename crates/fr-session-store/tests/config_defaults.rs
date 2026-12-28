//! The full PRD 6.4 default table (REQ-FR-CONFIG-6): the session-store
//! path, the repeat ladder, and the glob/todo switches.

use serde_json::json;
use std::path::PathBuf;

fn default_composition() -> fr_config::ComposeOutcome {
    let outcome = fr_config::load_stack(
        "fr",
        std::path::Path::new("/nonexistent-fr-home"),
        fr_config::StackRequest {
            entry: fr_config::EntryKind::Headless,
            profile: None,
            overlays: &[],
            from_default_profile: None,
        },
        &|_| {},
        &fr_config::EvalContext::neutral(),
    )
    .expect("the default stack loads");
    fr_config::compose(&outcome.layers)
}

fn rail_default(plugin: &str, key: &str) -> serde_json::Value {
    let schema = fr_schema::lookup(plugin).expect("the rail declaration");
    let projected = fr_schema::to_json_schema(schema);
    projected
        .pointer(&format!("/anyOf/0/properties/{key}/default"))
        .cloned()
        .unwrap_or_else(|| panic!("the projection carries {plugin}.{key}.default"))
}

#[test]
fn unconfigured_startup_resolves_the_full_default_table() {
    let composed = default_composition();
    assert_eq!(
        fr_session_store::plugin_shell::baked_sessions_root_from(
            None,
            Some("/srv/fr-home"),
            Some("/home/user")
        ),
        PathBuf::from("/srv/fr-home/sessions"),
        "the session store lives under FR_HOME"
    );
    assert_eq!(
        rail_default("fr-guard-repeat-reminder", "thresholds"),
        json!([3, 5, 8])
    );
    let builtin = composed
        .rows
        .iter()
        .find(|row| row.id == "tools-builtin")
        .expect("the builtin-tools row");
    assert_eq!(
        builtin.config["sample-over-cap-glob-results"],
        json!(false),
        "glob over-cap sampling stays off"
    );
    assert_eq!(
        builtin.config["allow-parallel-in-progress"],
        json!(true),
        "todo allows parallel in-progress items"
    );
}
