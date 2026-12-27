//! The request seed's route rules (dsh `prepareRequest` composed with
//! the `installModelSelection` `agent/request` override): the live
//! selection owns provider/model and effort, the logged header owns every
//! other control, and a resumed instance restores only an explicit effort
//! owned by the same model.

use super::AgentOptions;
use super::request::{RequestSeed, request_seed};
use fr_llm::adapter::LlmCallConfig;
use fr_wire::ReasoningEffortId;
use fr_wire::call_config::{AdapterDefaults, CallConfig, CallControls};
use fr_wire::content::TrueOnly;
use fr_wire::event::EpochHeader;

fn options(provider: Option<&str>, model: Option<&str>, effort: Option<&str>) -> AgentOptions {
    AgentOptions {
        provider: provider.map(str::to_owned),
        model: model.map(str::to_owned),
        reasoning_effort: effort.map(ReasoningEffortId::new),
        max_tokens: None,
    }
}

fn header(
    provider: &str,
    model: &str,
    controls: CallControls,
    adapter_defaults: Option<AdapterDefaults>,
) -> EpochHeader {
    EpochHeader {
        config: CallConfig {
            provider: provider.to_owned(),
            model: model.to_owned(),
            controls,
        },
        adapter_defaults,
        tools: None,
    }
}

fn effort(value: &str) -> CallControls {
    CallControls {
        reasoning_effort: Some(ReasoningEffortId::new(value)),
        ..CallControls::default()
    }
}

fn route(config: &LlmCallConfig) -> (String, String, Option<String>, Option<u64>) {
    (
        config.provider.clone(),
        config.model.clone(),
        config
            .controls
            .reasoning_effort
            .as_ref()
            .map(|effort| effort.as_str().to_owned()),
        config.controls.max_tokens,
    )
}

/// The instance's first request seeds from the selection alone: route,
/// explicit effort and output cap; no header exists to baseline on.
#[test]
fn a_first_request_seeds_from_the_selection_alone() {
    let mut selection = options(Some("p"), Some("m"), Some("high"));
    selection.max_tokens = Some(4096);
    let config = request_seed(RequestSeed {
        options: &selection,
        header: None,
        header_logged: false,
    });
    assert_eq!(
        route(&config),
        (
            "p".to_owned(),
            "m".to_owned(),
            Some("high".to_owned()),
            Some(4096)
        )
    );
    assert!(!config.agent_loop);
}

/// A resumed instance restores the logged header's explicit effort only
/// for the same model (dsh `persistedReasoningEffort`); a different logged
/// route or an adapter-defaulted effort restores nothing.
#[test]
fn a_first_request_restores_only_the_same_route_s_explicit_effort() {
    let same_route = header("p", "m", effort("high"), None);
    let selection = options(Some("p"), Some("m"), None);
    let config = request_seed(RequestSeed {
        options: &selection,
        header: Some(&same_route),
        header_logged: false,
    });
    assert_eq!(route(&config).2.as_deref(), Some("high"));

    let other_route = header("p", "other", effort("high"), None);
    let config = request_seed(RequestSeed {
        options: &selection,
        header: Some(&other_route),
        header_logged: false,
    });
    assert_eq!(route(&config).2, None, "another model's effort never leaks");

    let adapter_defaulted = header(
        "p",
        "m",
        effort("low"),
        Some(AdapterDefaults {
            reasoning_effort: Some(TrueOnly),
            max_tokens: None,
        }),
    );
    let config = request_seed(RequestSeed {
        options: &selection,
        header: Some(&adapter_defaulted),
        header_logged: false,
    });
    assert_eq!(
        route(&config).2,
        None,
        "an adapter-defaulted effort is not a conversation choice"
    );
}

/// After the first request the logged header is the baseline and the
/// selection overlays its route: a `/model` switch reaches the next
/// request, the previous model's explicit effort does not follow it, and
/// the header keeps owning the other controls.
#[test]
fn a_later_request_overlays_the_switched_route_on_the_logged_header() {
    let logged = header(
        "a",
        "x",
        CallControls {
            reasoning_effort: Some(ReasoningEffortId::new("high")),
            temperature: Some(0.2),
            max_tokens: Some(1024),
            ..CallControls::default()
        },
        None,
    );
    let selection = options(Some("b"), Some("y"), None);
    let config = request_seed(RequestSeed {
        options: &selection,
        header: Some(&logged),
        header_logged: true,
    });
    assert_eq!(
        route(&config),
        ("b".to_owned(), "y".to_owned(), None, Some(1024)),
        "the switched route drops the previous model's effort and keeps the cap"
    );
    assert_eq!(config.controls.temperature, Some(0.2));
}

/// An unchanged route keeps the logged explicit effort (the resumed
/// conversation's choice) and a selected effort replaces it.
#[test]
fn an_unchanged_route_keeps_or_replaces_the_logged_effort() {
    let logged = header("a", "x", effort("high"), None);
    let unchanged = options(Some("a"), Some("x"), None);
    let config = request_seed(RequestSeed {
        options: &unchanged,
        header: Some(&logged),
        header_logged: true,
    });
    assert_eq!(route(&config).2.as_deref(), Some("high"));

    let lowered = options(Some("a"), Some("x"), Some("low"));
    let config = request_seed(RequestSeed {
        options: &lowered,
        header: Some(&logged),
        header_logged: true,
    });
    assert_eq!(route(&config).2.as_deref(), Some("low"));
}

/// An adapter-defaulted logged effort is cleared from the proposal
/// (dsh `requestProposal`) so the adapter re-derives it per request.
#[test]
fn a_later_request_drops_an_adapter_defaulted_effort() {
    let logged = header(
        "a",
        "x",
        effort("low"),
        Some(AdapterDefaults {
            reasoning_effort: Some(TrueOnly),
            max_tokens: None,
        }),
    );
    let selection = options(Some("a"), Some("x"), None);
    let config = request_seed(RequestSeed {
        options: &selection,
        header: Some(&logged),
        header_logged: true,
    });
    assert_eq!(route(&config).2, None);
}

/// A selection that declares no route keeps the logged one (the
/// middleware route tolerance); the empty first-request seed still names
/// no route so the loop's own diagnostic fires.
#[test]
fn an_undeclared_route_keeps_the_logged_one() {
    let logged = header("a", "x", CallControls::default(), None);
    let selection = options(None, None, None);
    let config = request_seed(RequestSeed {
        options: &selection,
        header: Some(&logged),
        header_logged: true,
    });
    assert_eq!(route(&config).0, "a");
    assert_eq!(route(&config).1, "x");

    let config = request_seed(RequestSeed {
        options: &selection,
        header: Some(&logged),
        header_logged: false,
    });
    assert_eq!(route(&config).0, "");
    assert_eq!(route(&config).1, "");
}
