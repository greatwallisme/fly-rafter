// Rust guideline compliant 2027-01-02
//! Tests for the live `plugin_manager` tool face: bundle-shipped rows are
//! addressable before the profile patch names them, and the no-link path
//! keeps the restart-required result.

use serde_json::json;

use crate::plugin_manager_live::set_plugin;
use crate::plugin_manager_tools::ProfilePaths;

fn web_profile(label: &str) -> (std::path::PathBuf, ProfilePaths) {
    let root = std::env::temp_dir().join(format!(
        "fr-plugin-live-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos())
    ));
    let dir = root.join("profiles").join("web");
    std::fs::create_dir_all(&dir).expect("profile dir");
    let patch = dir.join("fr.patch.yml");
    std::fs::write(&patch, "[]\n").expect("patch");
    let manifest = dir.join("profile.yml");
    std::fs::write(&manifest, "bundles: []\n").expect("manifest");
    (
        root.clone(),
        ProfilePaths {
            home_patch: root.join("fr.patch.yml"),
            patch,
            manifest,
            dir,
        },
    )
}

#[test]
fn bundle_shipped_row_is_addressable_and_written_by_the_tool() {
    let (root, profile) = web_profile("bundle-row");
    let reply = set_plugin(&profile, "session-auto-resume", true, None).expect("set answer");
    assert_eq!(reply["changed"], json!(true), "{reply}");
    assert_eq!(reply["application"], json!("restart-required"), "{reply}");
    let text = std::fs::read_to_string(&profile.patch).expect("patch read");
    assert!(text.contains("session-auto-resume"), "{text}");
    assert!(text.contains("disabled: false"), "{text}");
    let unknown = set_plugin(&profile, "no-such-row", true, None).expect("unknown answer");
    assert_eq!(
        unknown["error"]["code"],
        json!("unknown-plugin"),
        "{unknown}"
    );
    std::fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn a_home_layer_override_reports_overridden_and_skips_apply() {
    let (root, profile) = web_profile("overridden");
    std::fs::write(
        &profile.home_patch,
        "- id: session-auto-resume\n  disabled: true\n",
    )
    .expect("home patch");
    let reply = set_plugin(&profile, "session-auto-resume", true, None).expect("set answer");
    assert_eq!(reply["application"], json!("overridden"), "{reply}");
    assert!(reply.get("restartReason").is_none(), "{reply}");
    assert!(
        reply["nextStep"]
            .as_str()
            .is_some_and(|text| text.contains("higher-priority layer")),
        "{reply}"
    );
    std::fs::remove_dir_all(root).expect("cleanup");
}
