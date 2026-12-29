// Rust guideline compliant 2026-12-29
//! The `ask_config` module tests.

use super::*;

#[test]
fn ask_config_defaults_and_validates() {
    let default = AskConfig::parse(&serde_json::json!({})).expect("defaults");
    assert_eq!(default, AskConfig::default());
    assert!(!default.timed);
    assert_eq!(default.timeout_seconds, 120);
    let timed =
        AskConfig::parse(&serde_json::json!({ "mode": "timed", "timeout": -1 })).expect("timed");
    assert!(timed.timed);
    assert_eq!(timed.timeout_seconds, -1);
    AskConfig::parse(&serde_json::json!({ "mode": "other" })).expect_err("mode refuses");
    AskConfig::parse(&serde_json::json!({ "timeout": 0 })).expect_err("zero refuses");
    AskConfig::parse(&serde_json::json!({ "timeout": 2_147_484 }))
        .expect_err("over-ceiling refuses");
}

/// The `ask_user_question` registration switches on the row's mode: the
/// timed definition carries the timeout parameter and the oneOf output
/// schema, and both descriptions carry the 0.4 skipped-answer guidance.
#[test]
fn ask_user_question_registration_switches_on_the_mode() {
    let legacy = crate::plugin_shell::ask_user_question_registration(
        &crate::ask_config::AskConfig::default(),
    );
    assert_eq!(
        legacy["description"],
        serde_json::json!(crate::tool_texts_v4::ASK_USER_QUESTION_LEGACY_DESCRIPTION)
    );
    assert_eq!(
        legacy["parameters"],
        crate::schema::ask_user_question_parameters()
    );
    assert_eq!(
        legacy["output"]["schema"],
        crate::schema::ask_user_question_output_schema()
    );
    let timed =
        crate::plugin_shell::ask_user_question_registration(&crate::ask_config::AskConfig {
            timed: true,
            timeout_seconds: 30,
        });
    assert_eq!(
        timed["description"],
        serde_json::json!(crate::tool_texts_v4::ASK_USER_QUESTION_TIMED_DESCRIPTION)
    );
    assert_eq!(
        timed["parameters"],
        crate::schema::timed_ask_user_question_parameters(30)
    );
    assert_eq!(
        timed["parameters"]["properties"]["timeout"]["description"],
        serde_json::json!(
            "Wait seconds for the entire batch (default 30); omit unless the user specifies a duration. Use -1 only when an answer is required before proceeding."
        )
    );
    assert_eq!(
        timed["output"]["schema"],
        crate::schema::timed_ask_user_question_output_schema()
    );
}
