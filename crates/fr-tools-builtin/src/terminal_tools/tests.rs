use super::{
    BAKED_ENABLE_RUN_IN_BACKGROUND, BAKED_MAX_RESULT_BYTES, MIN_MAX_RESULT_BYTES, TerminalConfig,
};

/// The baked composition carries the dsh defaults: the background
/// variant rides and the cap preserves registry-issued ids.
#[test]
fn baked_terminal_config_carries_the_dsh_defaults() {
    // The bake facts ride one table compare: the background
    // variant rides, and the cap preserves registry-issued ids.
    let facts = [
        BAKED_ENABLE_RUN_IN_BACKGROUND,
        BAKED_MAX_RESULT_BYTES >= MIN_MAX_RESULT_BYTES,
        BAKED_MAX_RESULT_BYTES == 256 * 1024,
        MIN_MAX_RESULT_BYTES == 64,
    ];
    assert_eq!(facts, [true, true, true, true]);
}

/// The terminal configuration defaults match dsh and config-driven
/// values parse; malformed caps fail closed.
#[test]
fn terminal_config_parses_and_pins_the_dsh_defaults() {
    let defaults = TerminalConfig::parse(&serde_json::Value::Null).expect("null config");
    assert_eq!(defaults, TerminalConfig::default());
    assert!(defaults.enable_run_in_background);
    assert_eq!(defaults.max_result_bytes, 256 * 1024);
    assert_eq!(MIN_MAX_RESULT_BYTES, 64);
    let configured = TerminalConfig::parse(&serde_json::json!({
        "enable-run-in-background": false,
        "max-result-bytes": 4096,
    }))
    .expect("configured");
    assert!(!configured.enable_run_in_background);
    assert_eq!(configured.max_result_bytes, 4096);
    for bad in [
        serde_json::json!({ "max-result-bytes": 63 }),
        serde_json::json!({ "max-result-bytes": 9_007_199_254_740_992_u64 }),
        serde_json::json!({ "max-result-bytes": "large" }),
        serde_json::json!({ "enable-run-in-background": "yes" }),
    ] {
        assert!(TerminalConfig::parse(&bad).is_err(), "{bad}");
    }
}
