//! The critical PRD 6.4 defaults (REQ-FR-CONFIG-6): the values the
//! unconfigured headless composition resolves across the config tree and
//! the shell executor table.

use serde_json::json;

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

#[test]
fn unconfigured_startup_resolves_the_critical_defaults() {
    let composed = default_composition();
    // The provider and model defaults are the llm-deepseek rail's
    // declared defaults (the llm-primary row carries the model only).
    assert_eq!(
        fr_schema::string_default("fr-llm-deepseek", "provider").as_deref(),
        Some("deepseek-official")
    );
    assert_eq!(
        fr_schema::string_default("fr-llm-deepseek", "model").as_deref(),
        Some("deepseek-flash")
    );
    let sandbox = composed
        .rows
        .iter()
        .find(|row| row.id == "sandbox")
        .expect("the sandbox row");
    assert_eq!(
        sandbox.config["mode"],
        json!("workspace-write"),
        "the neutral context resolves the bundle expression"
    );
    assert_eq!(
        fr_shell::executors::ExecutorConfigs::bundle()
            .bash
            .timeout_ms,
        60_000.0,
        "the bundle's bash row overrides the package timeout"
    );
}
