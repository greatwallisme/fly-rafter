// Rust guideline compliant 2026-12-30
//! Tests for the auxiliary-model row configuration.

use serde_json::json;

use super::{Config, Route, SharedModel};

#[test]
fn absent_or_null_config_uses_the_dsh_defaults() {
    for value in [json!(null), json!({})] {
        let config = Config::parse(&value).expect("defaults");
        assert_eq!(config.model, SharedModel::Automatic);
        assert_eq!(config.reasoning_effort, None);
        assert_eq!(config.candidates, Config::default_candidates());
        assert_eq!(
            config.candidates[0],
            Route {
                provider: "deepseek-account".to_owned(),
                model: "deepseek-flash".to_owned(),
            }
        );
        assert_eq!(
            config.candidates[1],
            Route {
                provider: "deepseek-official".to_owned(),
                model: "deepseek-flash".to_owned(),
            }
        );
    }
}

#[test]
fn parses_an_exact_model_effort_and_candidates() {
    let config = Config::parse(&json!({
        "model": { "provider": "p", "model": "m" },
        "reasoning-effort": "low",
        "candidates": [{ "provider": "a", "model": "b" }],
    }))
    .expect("config");
    assert_eq!(
        config.model,
        SharedModel::Exact(Route {
            provider: "p".to_owned(),
            model: "m".to_owned(),
        })
    );
    assert_eq!(config.reasoning_effort.as_deref(), Some("low"));
    assert_eq!(config.candidates.len(), 1);
}

#[test]
fn refuses_malformed_fields() {
    assert_eq!(
        Config::parse(&json!(3)),
        Err("fr-auxiliary-model config: configuration must be an object".to_owned())
    );
    assert!(
        Config::parse(&json!({ "model": "other" }))
            .expect_err("bad model")
            .contains("model must be")
    );
    assert!(
        Config::parse(&json!({ "model": { "provider": "", "model": "m" } }))
            .expect_err("empty provider")
            .contains("provider must be a non-empty string")
    );
    assert!(
        Config::parse(&json!({ "reasoning-effort": "" }))
            .expect_err("empty effort")
            .contains("reasoning-effort")
    );
    assert!(
        Config::parse(&json!({ "candidates": "nope" }))
            .expect_err("bad candidates")
            .contains("candidates must be an array")
    );
    assert!(
        Config::parse(&json!({ "candidates": [{ "provider": "p" }] }))
            .expect_err("bad candidate")
            .contains("candidates[0]: model")
    );
}
