// Rust guideline compliant 2026-12-30
//! Tests for the bundled office skill provider: frontmatter parsing,
//! config validation, the packaged asset, and the appended Python
//! environment section.

use serde_json::json;

use crate::plugin_shell::{
    PACKAGED_SKILL, PROVIDER_NAME, Provider, PythonEnvironment, SKILL_NAME, descriptor_json,
    parse_skill, resolve_config,
};

#[test]
fn descriptor_provides_the_callback_face_and_injects_skills() {
    let descriptor: serde_json::Value =
        serde_json::from_str(&descriptor_json()).expect("descriptor");
    assert_eq!(descriptor["name"], json!("fr-skill-office"));
    assert_eq!(descriptor["provide"], json!(["skill-office"]));
    assert_eq!(descriptor["inject"], json!(["skills"]));
    assert_eq!(descriptor["listen"], json!({}));
}

#[test]
fn config_defaults_and_refuses_relative_roots_and_unknown_environments() {
    let config = resolve_config(&json!({})).expect("defaults");
    assert_eq!(config.asset_root, None);
    assert_eq!(
        config.python_environment,
        PythonEnvironment::WorkspaceDependencies
    );
    let config = resolve_config(&json!({ "python-environment": "user" })).expect("user");
    assert_eq!(config.python_environment, PythonEnvironment::User);
    let error = resolve_config(&json!({ "asset-root": "relative/dir" })).expect_err("relative");
    assert_eq!(
        error,
        "skill-office: assetRoot must be an absolute directory"
    );
    resolve_config(&json!({ "python-environment": "system" })).expect_err("unknown");
}

#[test]
fn packaged_skill_parses_with_its_description_and_body() {
    let skill = parse_skill(PACKAGED_SKILL, "packaged:office/SKILL.md").expect("parsed");
    assert!(skill.description.contains("document_render"));
    assert!(skill.content.starts_with("# Office tasks"));
    assert!(skill.content.contains("document_recalculate"));
    let error = parse_skill("no frontmatter", "x").expect_err("no frontmatter");
    assert_eq!(error, "skill-office: x has no YAML frontmatter");
    let error = parse_skill("---\nname: office\n---\nbody", "x").expect_err("no description");
    assert_eq!(error, "skill-office: x has no description");
}

#[test]
fn provider_lists_and_loads_the_office_skill_with_the_environment_section() {
    let provider =
        Provider::new(resolve_config(&json!({ "python-environment": "user" })).expect("cfg"));
    let list = provider.list_skills().expect("list");
    let candidates = list["candidates"].as_array().expect("candidates");
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0]["name"], json!(SKILL_NAME));
    assert_eq!(candidates[0]["provider"], json!(PROVIDER_NAME));
    assert_eq!(candidates[0]["source"], json!("bundled"));
    assert_eq!(candidates[0]["rank"], json!(600));
    assert_eq!(
        candidates[0]["invocation"],
        json!({"modelInvocable": true, "userInvocable": true})
    );
    let skill = provider.load_skill().expect("load").expect("skill");
    assert_eq!(skill["name"], json!("office"));
    assert_eq!(skill["provider"], json!("dsh-office"));
    let content = skill["content"].as_str().expect("content");
    assert!(content.contains("## Python environment"));
    assert!(content.contains("existing Python, such as `python3`"));
    assert!(!content.contains("load_workspace_dependencies"));
}

#[test]
fn provider_reads_an_absolute_asset_root_and_treats_a_missing_skill_as_persistent() {
    let root = std::env::temp_dir().join(format!("fr-skill-office-{}", uuid::Uuid::new_v4()));
    let skill_dir = root.join("office");
    std::fs::create_dir_all(&skill_dir).expect("dir");
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: office\ndescription: Custom office skill.\n---\n\n# Custom body\n",
    )
    .expect("write");
    let provider = Provider::new(
        resolve_config(&json!({ "asset-root": root.display().to_string() })).expect("cfg"),
    );
    let list = provider.list_skills().expect("list");
    assert_eq!(
        list["candidates"][0]["description"],
        json!("Custom office skill.")
    );
    assert_eq!(
        list["candidates"][0]["resourceBase"],
        json!({ "kind": "directory", "path": skill_dir.display().to_string() })
    );
    let skill = provider.load_skill().expect("load").expect("skill");
    assert!(
        skill["content"]
            .as_str()
            .expect("content")
            .contains("# Custom body")
    );
    std::fs::remove_file(skill_dir.join("SKILL.md")).expect("remove");
    let list = provider.list_skills().expect("list after remove");
    assert_eq!(list["candidates"], json!([]));
    assert_eq!(list["complete"], json!(true));
    assert!(provider.load_skill().expect("load after remove").is_none());
    let _ = std::fs::remove_dir_all(&root);
}
