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
        selection_recorded: false,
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
        selection_recorded: false,
    });
    assert_eq!(route(&config).2.as_deref(), Some("high"));

    let other_route = header("p", "other", effort("high"), None);
    let config = request_seed(RequestSeed {
        options: &selection,
        header: Some(&other_route),
        header_logged: false,
        selection_recorded: false,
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
        selection_recorded: false,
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
        selection_recorded: false,
    });
    assert_eq!(
        route(&config),
        ("b".to_owned(), "y".to_owned(), None, Some(1024)),
        "the switched route drops the previous model's effort and keeps the cap"
    );
    assert_eq!(config.controls.temperature, Some(0.2));
}

/// An unchanged route under a live selection (dsh `installModelSelection`
/// drops the inherited effort before re-adding only
/// `selected.reasoningEffort`): a selected effort replaces the logged one,
/// and a same-route pick without one is the provider default — the logged
/// effort does not survive the pick.
#[test]
fn an_unchanged_route_runs_the_pick_s_effort() {
    let logged = header("a", "x", effort("high"), None);
    let unchanged = options(Some("a"), Some("x"), None);
    let config = request_seed(RequestSeed {
        options: &unchanged,
        header: Some(&logged),
        header_logged: true,
        selection_recorded: false,
    });
    assert_eq!(
        route(&config).2,
        None,
        "a same-route pick without an effort is the provider default"
    );

    let lowered = options(Some("a"), Some("x"), Some("low"));
    let config = request_seed(RequestSeed {
        options: &lowered,
        header: Some(&logged),
        header_logged: true,
        selection_recorded: false,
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
        selection_recorded: false,
    });
    assert_eq!(route(&config).2, None);
}

/// A selection that declares no route keeps the logged one (dsh
/// `selection.current = picked ?? loggedHeader.config`): a later request
/// rides the logged provider/model and their explicit effort, and so does
/// a resumed instance's first request — a resume without a route
/// continues the session where it stopped instead of tripping the
/// diagnostic.
#[test]
fn an_undeclared_route_keeps_the_logged_one() {
    let logged = header("a", "x", effort("high"), None);
    let selection = options(None, None, None);
    let config = request_seed(RequestSeed {
        options: &selection,
        header: Some(&logged),
        header_logged: true,
        selection_recorded: false,
    });
    assert_eq!(
        route(&config),
        (
            "a".to_owned(),
            "x".to_owned(),
            Some("high".to_owned()),
            None
        ),
        "the undeclared selection keeps the logged route and its explicit effort"
    );

    let config = request_seed(RequestSeed {
        options: &selection,
        header: Some(&logged),
        header_logged: false,
        selection_recorded: false,
    });
    assert_eq!(
        route(&config),
        (
            "a".to_owned(),
            "x".to_owned(),
            Some("high".to_owned()),
            None
        ),
        "a resume without a route continues the logged selection"
    );
}

/// A fresh session has no header to fall back on: an undeclared selection
/// names no route, so the loop's own diagnostic fires.
#[test]
fn an_undeclared_route_on_a_fresh_session_names_none() {
    let config = request_seed(RequestSeed {
        options: &options(None, None, None),
        header: None,
        header_logged: false,
        selection_recorded: false,
    });
    assert_eq!(route(&config).0, "");
    assert_eq!(route(&config).1, "");
}

/// A resume naming a different route runs that route from the first
/// request (fr honors the explicit route — the 2026-12-27 ruling; dsh's
/// resume options are not a pick and would keep the logged one): the old
/// route's explicit effort does not follow, and the pre-step notice tells
/// the model about the switch.
#[test]
fn a_resume_naming_another_route_runs_it() {
    let logged = header("p", "m", effort("high"), None);
    let resumed = options(Some("q"), Some("n"), None);
    let config = request_seed(RequestSeed {
        options: &resumed,
        header: Some(&logged),
        header_logged: false,
        selection_recorded: false,
    });
    assert_eq!(
        route(&config),
        ("q".to_owned(), "n".to_owned(), None, None),
        "the named route runs from the first request without the old effort"
    );
    assert!(
        crate::model_selection::route_change_notice(
            &resumed,
            &logged,
            fr_wire::ids::MessageId::new("id-resume".to_owned())
        )
        .is_some(),
        "the model is told the route changed"
    );
}

/// dsh `installModelSelection`'s override: under a live selection a later
/// request runs at exactly the effort the selection names — a pick without
/// one is the provider default, and the logged effort never leaks back
/// through the header on the same route. Under no selection the logged
/// header's selection (route and explicit effort) is the selection.
#[test]
fn a_later_request_runs_the_pick_s_effort_exactly() {
    let logged = header("a", "x", effort("high"), None);
    let repick = options(Some("a"), Some("x"), None);
    let config = request_seed(RequestSeed {
        options: &repick,
        header: Some(&logged),
        header_logged: true,
        selection_recorded: false,
    });
    assert_eq!(
        route(&config).2,
        None,
        "a same-route pick without an effort is the provider default"
    );

    let lowered = options(Some("a"), Some("x"), Some("low"));
    let config = request_seed(RequestSeed {
        options: &lowered,
        header: Some(&logged),
        header_logged: true,
        selection_recorded: false,
    });
    assert_eq!(route(&config).2.as_deref(), Some("low"));

    let none = options(None, None, None);
    let config = request_seed(RequestSeed {
        options: &none,
        header: Some(&logged),
        header_logged: true,
        selection_recorded: false,
    });
    assert_eq!(
        route(&config).2.as_deref(),
        Some("high"),
        "without a selection the logged header's selection runs"
    );
}

/// A half-declared selection changes exactly the half it names; the other
/// half falls back to the logged header's. The route changed, so the
/// previous route's explicit effort does not follow it.
#[test]
fn a_half_declared_route_changes_exactly_that_half() {
    let logged = header("a", "x", effort("high"), None);
    let provider_only = options(Some("b"), None, None);
    let config = request_seed(RequestSeed {
        options: &provider_only,
        header: Some(&logged),
        header_logged: true,
        selection_recorded: false,
    });
    assert_eq!(
        route(&config),
        ("b".to_owned(), "x".to_owned(), None, None),
        "the logged model half stays and the switched route drops the old effort"
    );

    let model_only = options(None, Some("y"), None);
    let config = request_seed(RequestSeed {
        options: &model_only,
        header: Some(&logged),
        header_logged: true,
        selection_recorded: false,
    });
    assert_eq!(route(&config).0, "a", "the logged provider half stays");
    assert_eq!(route(&config).1, "y");
}

/// A recorded selection is authoritative on the first request of a resumed
/// instance: its absent effort means the provider default, never the logged
/// header's explicit effort on the same route.
#[test]
fn a_recorded_selection_never_restores_the_logged_effort() {
    let same_route = header("p", "m", effort("high"), None);
    let selection = options(Some("p"), Some("m"), None);
    let config = request_seed(RequestSeed {
        options: &selection,
        header: Some(&same_route),
        header_logged: false,
        selection_recorded: true,
    });
    assert_eq!(route(&config).2, None);

    let explicit = options(Some("p"), Some("m"), Some("low"));
    let config = request_seed(RequestSeed {
        options: &explicit,
        header: Some(&same_route),
        header_logged: false,
        selection_recorded: true,
    });
    assert_eq!(route(&config).2.as_deref(), Some("low"));
}
