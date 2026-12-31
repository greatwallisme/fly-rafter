//! The sdk-preset profile's built-in layer composition: the profile layer
//! overlays the sdk entry bundle and switches the SDK entry onto the agent
//! preset roster.

use fr_config::{
    EntryKind, EvalContext, builtin_bundle_extras, builtin_bundle_yaml, compose, parse_patch_lines,
    profile_template_bundles,
};
use std::path::Path;

#[test]
fn sdk_preset_profile_layers_the_preset_bundle_over_the_sdk_entry() {
    assert_eq!(EntryKind::for_profile("sdk-preset"), EntryKind::SdkPreset);
    assert_eq!(EntryKind::SdkPreset.bundle_name(), "sdk");
    assert!(profile_template_bundles("sdk-preset").is_some());
    assert_eq!(builtin_bundle_extras("sdk-preset"), &["sdk-preset"]);
    let entry = parse_patch_lines(
        builtin_bundle_yaml("sdk").expect("sdk bundle"),
        &EvalContext::neutral(),
        Path::new("sdk"),
        "patches",
        "fr",
    )
    .expect("sdk bundle");
    let preset = parse_patch_lines(
        builtin_bundle_yaml("sdk-preset").expect("sdk-preset bundle"),
        &EvalContext::neutral(),
        Path::new("sdk-preset"),
        "patches",
        "fr",
    )
    .expect("sdk-preset layer");
    let outcome = compose(&[entry, preset]);
    let row = outcome
        .rows
        .iter()
        .rev()
        .find(|row| row.id == "sdk-entry")
        .expect("sdk-entry row");
    assert_eq!(row.config["agent-presets"], serde_json::json!(true));
    assert_eq!(row.config["max-tokens-as-success"], serde_json::json!(true));
}
