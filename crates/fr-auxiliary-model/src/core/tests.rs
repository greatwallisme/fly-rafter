// Rust guideline compliant 2026-12-30
//! Tests for the auxiliary-model selection core.

use std::collections::BTreeMap;

use super::{
    AuxiliaryModelCore, DefaultEffort, DefaultModel, LlmSeam, ModelError, ModelPreference,
    Preference, TaskDescriptor,
};
use crate::config::{Config, Route, SharedModel};

#[derive(Default)]
struct FakeLlm {
    catalogs: BTreeMap<String, Vec<String>>,
    efforts: BTreeMap<(String, String), Vec<String>>,
}

impl LlmSeam for FakeLlm {
    fn list_models(&self, provider: &str) -> Result<Vec<String>, String> {
        Ok(self.catalogs.get(provider).cloned().unwrap_or_default())
    }

    fn resolve_efforts(&self, provider: &str, model: &str) -> Result<Vec<String>, String> {
        Ok(self
            .efforts
            .get(&(provider.to_owned(), model.to_owned()))
            .cloned()
            .unwrap_or_default())
    }
}

fn task(default_model: DefaultModel, default_effort: DefaultEffort) -> TaskDescriptor {
    TaskDescriptor {
        id: "session-title".to_owned(),
        default_model,
        default_effort,
    }
}

fn route(provider: &str, model: &str) -> Route {
    Route {
        provider: provider.to_owned(),
        model: model.to_owned(),
    }
}

fn llm_with_efforts(provider: &str, model: &str, efforts: &[&str]) -> FakeLlm {
    FakeLlm {
        efforts: BTreeMap::from([(
            (provider.to_owned(), model.to_owned()),
            efforts.iter().map(|effort| (*effort).to_owned()).collect(),
        )]),
        ..FakeLlm::default()
    }
}

#[test]
fn automatic_walks_candidates_then_falls_back_to_the_primary() {
    let config = Config {
        model: SharedModel::Automatic,
        reasoning_effort: None,
        candidates: vec![route("a", "m1"), route("b", "m2")],
    };
    let core = AuxiliaryModelCore::new(config);
    let task = task(DefaultModel::Auxiliary, DefaultEffort::Lowest);
    let mut llm = FakeLlm::default();
    llm.catalogs.insert("b".to_owned(), vec!["m2".to_owned()]);
    let selection = core
        .select(&task, Some(&route("p", "pm")), &llm)
        .expect("candidate");
    assert_eq!(selection.route, route("b", "m2"));
    let empty = FakeLlm::default();
    let selection = core
        .select(&task, Some(&route("p", "pm")), &empty)
        .expect("primary fallback");
    assert_eq!(selection.route, route("p", "pm"));
    let error = core.select(&task, None, &empty).expect_err("no primary");
    assert_eq!(
        error,
        ModelError {
            code: Some("AUXILIARY_MODEL_UNAVAILABLE"),
            name: "AuxiliaryModelError",
            message: "Select a primary model or set an auxiliary model.".to_owned(),
        }
    );
}

#[test]
fn the_lowest_policy_takes_the_models_floor() {
    let core = AuxiliaryModelCore::new(Config {
        model: SharedModel::Exact(route("p", "m")),
        reasoning_effort: Some("high".to_owned()),
        candidates: Vec::new(),
    });
    let llm = llm_with_efforts("p", "m", &["low", "high"]);
    let selection = core
        .select(
            &task(DefaultModel::Auxiliary, DefaultEffort::Lowest),
            None,
            &llm,
        )
        .expect("lowest");
    assert_eq!(selection.reasoning_effort.as_deref(), Some("low"));
    assert_eq!(selection.warning, None);
}

#[test]
fn an_explicit_override_applies_and_unsupported_overrides_fail() {
    let mut core = AuxiliaryModelCore::new(Config {
        model: SharedModel::Exact(route("p", "m")),
        reasoning_effort: None,
        candidates: Vec::new(),
    });
    core.register_preference(
        None,
        "session-title",
        Preference {
            model: Some(ModelPreference::Auxiliary),
            reasoning_effort: Some("high".to_owned()),
        },
    )
    .expect("preference");
    let llm = llm_with_efforts("p", "m", &["low", "high"]);
    let selection = core
        .select(
            &task(DefaultModel::Auxiliary, DefaultEffort::Lowest),
            None,
            &llm,
        )
        .expect("override");
    assert_eq!(selection.reasoning_effort.as_deref(), Some("high"));

    core.register_preference(
        None,
        "session-title",
        Preference {
            model: None,
            reasoning_effort: Some("max".to_owned()),
        },
    )
    .expect_err("duplicate preference");
    core.unregister_preference("session-title");
    core.register_preference(
        None,
        "session-title",
        Preference {
            model: None,
            reasoning_effort: Some("max".to_owned()),
        },
    )
    .expect("replace");
    let error = core
        .select(
            &task(DefaultModel::Auxiliary, DefaultEffort::Lowest),
            None,
            &llm,
        )
        .expect_err("unsupported");
    assert_eq!(
        error,
        ModelError {
            code: Some("UNSUPPORTED_REASONING_EFFORT"),
            name: "LlmError",
            message: "session-title: p/m does not support reasoning effort \"max\"".to_owned(),
        }
    );
}

#[test]
fn an_inherited_effort_warns_and_leaves_the_default() {
    let core = AuxiliaryModelCore::new(Config {
        model: SharedModel::Exact(route("p", "m")),
        reasoning_effort: Some("max".to_owned()),
        candidates: Vec::new(),
    });
    let llm = llm_with_efforts("p", "m", &["low", "high"]);
    let selection = core
        .select(
            &task(DefaultModel::Auxiliary, DefaultEffort::Inherit),
            None,
            &llm,
        )
        .expect("inherited");
    assert_eq!(selection.reasoning_effort, None);
    assert_eq!(
        selection.warning.as_deref(),
        Some("session-title: p/m does not support reasoning effort \"max\"")
    );
    let supported = AuxiliaryModelCore::new(Config {
        model: SharedModel::Exact(route("p", "m")),
        reasoning_effort: Some("high".to_owned()),
        candidates: Vec::new(),
    })
    .select(
        &task(DefaultModel::Auxiliary, DefaultEffort::Inherit),
        None,
        &llm,
    )
    .expect("inherited supported");
    assert_eq!(supported.reasoning_effort.as_deref(), Some("high"));
    assert_eq!(supported.warning, None);
}

#[test]
fn declarations_conflict_and_owners_release_their_rows() {
    let mut core = AuxiliaryModelCore::new(Config::default());
    let first = task(DefaultModel::Auxiliary, DefaultEffort::Lowest);
    core.register_task(Some(7), first.clone()).expect("first");
    core.register_task(Some(8), first)
        .expect("identical declaration");
    let error = core
        .register_task(Some(8), task(DefaultModel::Primary, DefaultEffort::Lowest))
        .expect_err("conflict");
    assert_eq!(error.code, Some("AUXILIARY_TASK_CONFLICT"));
    assert_eq!(
        error.message,
        "Conflicting declarations for auxiliary task \"session-title\""
    );
    assert_eq!(core.list().len(), 1);
    core.register_preference(Some(7), "session-title", Preference::default())
        .expect("preference");
    core.release_owner(7);
    assert_eq!(core.list().len(), 1, "the second owner keeps the task");
    core.register_preference(Some(7), "session-title", Preference::default())
        .expect("released preference can be re-registered");
    core.release_owner(8);
    assert_eq!(core.list().len(), 0);
    assert_eq!(
        core.register_preference(Some(9), "session-title", Preference::default())
            .expect_err("duplicate")
            .message,
        "Duplicate preferences for \"session-title\""
    );
}
