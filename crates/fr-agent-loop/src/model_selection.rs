// Rust guideline compliant 2026-11-26
//! Model selection: the durable projection fold, the runtime route facts,
//! and the switch notice the pre-step appends.
//!
//! The fold is dsh `api/session-controller/src/model-selection-projection.ts`
//! verbatim; the route facts and the notice are dsh
//! `core/agent/src/model-selection.ts`.
//!
//! The fold advances on two event types: `model/selection` records the
//! user's next-request pick as `pending`, and every `request/header`
//! publishes the route actually sent as `lastUsed` (clearing `pending` when
//! it agrees). The wire view answers `{lastUsed, next}` where `next` is the
//! pending pick falling back to the last used route — the value the model
//! selection picker parks its highlight on.
//!
//! `model/selection` is appended by the picker's submit path (the fr
//! `fr-web-api` `selectModel` adapter, the dsh session-controller
//! counterpart); this group only folds.

#![forbid(unsafe_code)]

use fr_wire::content::ContentBlock;
use fr_wire::content::KnownContentBlock;
use fr_wire::content::RawObject;
use fr_wire::ids::MessageId;
use fr_wire::message::KnownMessage;
use fr_wire::message::Message;
use fr_wire::message::MessageSource;
use serde_json::{Map, Value, json};

use crate::driver::AgentOptions;
use fr_wire::event::EpochHeader;
use fr_wire::event::event_type;

/// The projection key (dsh `modelSelectionProjection.key`).
pub const PROJECTION_KEY: &str = "modelSelection";

/// The projection state version (dsh `stateVersion: 3`).
pub const STATE_VERSION: u32 = 3;

/// The view's endpoint method selector (this activation's `agent`
/// service). Kept clear of the other endpoint selectors.
pub const METHOD_VIEW_MODEL_SELECTION: u32 = 21;

/// The fold's endpoint method selector.
pub const METHOD_FOLD_MODEL_SELECTION: u32 = 22;

/// The message source kind of the switch notice (dsh
/// `installModelSelection`'s `source.kind`).
pub const NOTICE_SOURCE_KIND: &str = "model-selection";

/// dsh `CONTEXT_SUMMARY_MAX_CHARS`: the bound of one notice summary, in
/// Unicode scalar values (the dsh bound counts UTF-16 code units).
pub const NOTICE_SUMMARY_MAX_CHARS: usize = 120;

/// One model selection (`{provider, model, reasoningEffort?}`).
pub type ModelSelection = Map<String, Value>;

/// The folded state (`{lastUsed, pending}`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelSelectionState {
    /// The last route actually sent in a request header.
    pub last_used: Option<ModelSelection>,
    /// The user's pick waiting for the next request header.
    pub pending: Option<ModelSelection>,
}

/// The initial state (dsh `init: () => ({lastUsed: null, pending: null})`).
#[must_use]
pub fn init() -> ModelSelectionState {
    ModelSelectionState::default()
}

/// Compares two selections field-for-field (dsh `sameSelection`).
fn same_selection(left: Option<&ModelSelection>, right: Option<&ModelSelection>) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

/// A selection document from an untyped JSON value: only the three known
/// fields are taken, and a missing `provider`/`model` declines it.
fn selection_of(value: &Value) -> Option<ModelSelection> {
    let object = value.as_object()?;
    let provider = object.get("provider").and_then(Value::as_str)?;
    let model = object.get("model").and_then(Value::as_str)?;
    let mut selection = Map::new();
    selection.insert("provider".to_owned(), json!(provider));
    selection.insert("model".to_owned(), json!(model));
    if let Some(effort) = object.get("reasoningEffort").and_then(Value::as_str) {
        selection.insert("reasoningEffort".to_owned(), json!(effort));
    }
    Some(selection)
}

/// The selection one `request/header` row carries (dsh reads
/// `event.data.header.config.{provider,model,reasoningEffort}`).
fn header_selection(data: &Value) -> Option<ModelSelection> {
    let header = data.get("header")?;
    let config = header.get("config")?;
    let provider = config.get("provider").and_then(Value::as_str)?;
    let model = config.get("model").and_then(Value::as_str)?;
    let mut selection = Map::new();
    selection.insert("provider".to_owned(), json!(provider));
    selection.insert("model".to_owned(), json!(model));
    // An effort the adapter defaulted on a recorded request is omitted, so
    // later requests resolve the default again instead of pinning it as a
    // choice (dsh `selectionOfHeader`).
    let adapter_defaulted_effort = header
        .get("adapterDefaults")
        .and_then(|defaults| defaults.get("reasoningEffort"))
        .and_then(Value::as_bool)
        == Some(true);
    if !adapter_defaulted_effort
        && let Some(effort) = config.get("reasoningEffort").and_then(Value::as_str)
    {
        selection.insert("reasoningEffort".to_owned(), json!(effort));
    }
    Some(selection)
}

/// Advances the state by one event type plus its data (dsh
/// `applyModelSelectionProjection`).
#[must_use]
pub fn apply(state: &ModelSelectionState, kind: &str, data: &Value) -> ModelSelectionState {
    if kind == event_type::MODEL_SELECTION {
        return match selection_of(data) {
            Some(selection) if !same_selection(state.pending.as_ref(), Some(&selection)) => {
                ModelSelectionState {
                    last_used: state.last_used.clone(),
                    pending: Some(selection),
                }
            }
            _ => state.clone(),
        };
    }
    if kind != event_type::REQUEST_HEADER {
        return state.clone();
    }
    let Some(last_used) = header_selection(data) else {
        return state.clone();
    };
    let pending = if same_selection(state.pending.as_ref(), Some(&last_used)) {
        None
    } else {
        state.pending.clone()
    };
    ModelSelectionState {
        last_used: Some(last_used),
        pending,
    }
}

/// The wire view (dsh `view: state => ({lastUsed, next})`).
#[must_use]
pub fn view(state: &ModelSelectionState) -> Value {
    let next = state.pending.as_ref().or(state.last_used.as_ref());
    json!({
        "lastUsed": state.last_used.as_ref().map_or(Value::Null, |value| Value::Object(value.clone())),
        "next": next.map_or(Value::Null, |value| Value::Object(value.clone())),
    })
}

/// Encodes the pooled state (`{lastUsed, pending}`) for the relay.
#[must_use]
pub fn encode_state(state: &ModelSelectionState) -> Value {
    json!({
        "lastUsed": state.last_used.as_ref().map_or(Value::Null, |value| Value::Object(value.clone())),
        "pending": state.pending.as_ref().map_or(Value::Null, |value| Value::Object(value.clone())),
    })
}

/// Decodes a seed document written by [`encode_state`]; an unreadable seed
/// declines the fold so the caller reports it.
///
/// # Errors
///
/// The seed is not an object or carries a malformed selection.
pub fn decode_state(value: &Value) -> Result<ModelSelectionState, String> {
    let object = value
        .as_object()
        .ok_or_else(|| "modelSelection seed must be an object".to_owned())?;
    let read = |key: &str| -> Result<Option<ModelSelection>, String> {
        match object.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(field) => selection_of(field)
                .map(Some)
                .ok_or_else(|| format!("modelSelection seed field {key} is malformed")),
        }
    };
    Ok(ModelSelectionState {
        last_used: read("lastUsed")?,
        pending: read("pending")?,
    })
}

/// A complete route: the provider key and the model id (dsh
/// `ModelSelection`'s required pair).
pub type Route<'a> = (&'a str, &'a str);

/// The route one selection declares: both halves present and non-empty,
/// else `None` (an undeclared half names no route to announce or send).
#[must_use]
pub fn route_of<'a>(provider: Option<&'a str>, model: Option<&'a str>) -> Option<Route<'a>> {
    let provider = provider.filter(|provider| !provider.is_empty())?;
    let model = model.filter(|model| !model.is_empty())?;
    Some((provider, model))
}

/// The route one live selection declares (the pre-step snapshot).
#[must_use]
pub fn selection_route(options: &AgentOptions) -> Option<Route<'_>> {
    route_of(options.provider.as_deref(), options.model.as_deref())
}

/// The route one logged request header carried (dsh
/// `agent.session.requestHeader()?.config`).
#[must_use]
pub fn logged_route(logged: &EpochHeader) -> Option<Route<'_>> {
    route_of(
        Some(logged.config.provider.as_str()),
        Some(logged.config.model.as_str()),
    )
}

/// dsh `sameRoute`.
#[must_use]
pub fn same_route(left: Route<'_>, right: Route<'_>) -> bool {
    left.0 == right.0 && left.1 == right.1
}

/// The route one request runs under.
///
/// dsh `selection.current = picked ?? loggedHeader.config` for the route
/// pair: a declared half wins and an undeclared half falls back to the
/// session's latest logged header, so a resumed instance continues on the
/// route it last ran (a resume that names no route, or only one half),
/// the middleware route tolerance keeps the logged route, and a fresh
/// session names no route to fall back on (`fallback: None`) so the
/// loop's own diagnostic fires.
#[must_use]
pub fn effective_route(options: &AgentOptions, fallback: Option<&EpochHeader>) -> (String, String) {
    let logged = fallback.map(|header| {
        (
            header.config.provider.as_str(),
            header.config.model.as_str(),
        )
    });
    (
        options.provider.clone().unwrap_or_else(|| {
            logged.map_or_else(String::new, |(provider, _)| provider.to_owned())
        }),
        options
            .model
            .clone()
            .unwrap_or_else(|| logged.map_or_else(String::new, |(_, model)| model.to_owned())),
    )
}

/// The switch notice one admitted batch appends, if any.
///
/// dsh `installModelSelection`'s pre-step listener decision: the effective
/// route against the logged one. An unchanged route (effort-only change
/// included) appends nothing; a half-declared selection is judged on the
/// route it actually runs under (the same fallback the request seed
/// applies), so a provider-only switch still tells the model.
#[must_use]
pub fn route_change_notice(
    options: &AgentOptions,
    logged: &EpochHeader,
    id: MessageId,
) -> Option<Message> {
    let (provider, model) = effective_route(options, Some(logged));
    let previous = logged_route(logged)?;
    let selected = route_of(Some(provider.as_str()), Some(model.as_str()))?;
    (!same_route(previous, selected)).then(|| switch_notice(id, previous, selected))
}

/// dsh `routeLabel`: the model alone while both routes share a provider,
/// else the qualified `provider/model`.
#[must_use]
pub fn route_label(route: Route<'_>, other: Route<'_>) -> String {
    if route.0 == other.0 {
        route.1.to_owned()
    } else {
        format!("{}/{}", route.0, route.1)
    }
}

/// dsh `boundContextSummary`: the account whole within the bound, else its
/// head plus one ellipsis.
#[must_use]
pub fn bound_summary(summary: &str) -> String {
    if summary.chars().count() <= NOTICE_SUMMARY_MAX_CHARS {
        summary.to_owned()
    } else {
        let head: String = summary.chars().take(NOTICE_SUMMARY_MAX_CHARS - 1).collect();
        format!("{head}…")
    }
}

/// dsh `modelSwitchNotice`: the user-role marker telling the model that
/// the turns above it came from another route.
///
/// The source rides the merge-extensible fallback (`kind: model-selection`,
/// `form: notice`), so the message is never mistaken for a human prompt:
/// it stays out of prompt history and the `agent/user-admitted` accounting.
#[must_use]
pub fn switch_notice(id: MessageId, previous: Route<'_>, selected: Route<'_>) -> Message {
    let from = route_label(previous, selected);
    let to = route_label(selected, previous);
    let mut source = RawObject::new();
    source.insert("kind".to_owned(), json!(NOTICE_SOURCE_KIND));
    source.insert("form".to_owned(), json!("notice"));
    source.insert(
        "summary".to_owned(),
        json!(bound_summary(&format!("{from} → {to}"))),
    );
    Message::Known(Box::new(KnownMessage::User {
        id,
        content: vec![ContentBlock::Known(KnownContentBlock::Text {
            text: format!(
                "[model changed: assistant turns above this point were generated by {from}; the session continues with {to}]"
            ),
        })],
        source: MessageSource::Other(source),
        extra: RawObject::new(),
    }))
}

#[cfg(test)]
mod tests {
    use super::{
        ModelSelectionState, NOTICE_SOURCE_KIND, NOTICE_SUMMARY_MAX_CHARS, apply, bound_summary,
        decode_state, effective_route, encode_state, init, route_change_notice, route_label,
        route_of, same_route, selection_route, switch_notice, view,
    };
    use crate::driver::AgentOptions;
    use fr_wire::call_config::CallConfig;
    use fr_wire::call_config::CallControls;
    use fr_wire::event::EpochHeader;
    use fr_wire::ids::MessageId;
    use fr_wire::message::KnownMessage;
    use fr_wire::message::Message;
    use fr_wire::message::MessageSource;
    use serde_json::json;

    fn selection(provider: &str, model: &str) -> serde_json::Value {
        json!({ "provider": provider, "model": model })
    }

    /// A `model/selection` row records the pick as pending (dsh first arm).
    #[test]
    fn a_selection_row_becomes_pending() {
        let state = apply(&init(), "model/selection", &selection("openai", "gpt-x"));
        assert_eq!(
            state.pending,
            Some(serde_json::from_value(selection("openai", "gpt-x")).expect("map"))
        );
        assert!(state.last_used.is_none());
    }

    /// Re-applying the same pick is a no-op (dsh `sameSelection` short cut).
    #[test]
    fn an_unchanged_pick_keeps_the_state() {
        let state = apply(&init(), "model/selection", &selection("openai", "gpt-x"));
        let again = apply(&state, "model/selection", &selection("openai", "gpt-x"));
        assert_eq!(state, again);
    }

    /// A request header publishes lastUsed and retires a matching pending.
    #[test]
    fn a_matching_header_retires_the_pending_pick() {
        let state = apply(&init(), "model/selection", &selection("openai", "gpt-x"));
        let header = json!({
            "header": { "config": { "provider": "openai", "model": "gpt-x" } },
        });
        let state = apply(&state, "request/header", &header);
        assert!(state.pending.is_none());
        assert_eq!(
            state.last_used,
            Some(serde_json::from_value(selection("openai", "gpt-x")).expect("map"))
        );
    }

    /// A header naming a different route keeps the still-pending pick.
    #[test]
    fn a_divergent_header_keeps_the_pending_pick() {
        let state = apply(&init(), "model/selection", &selection("openai", "gpt-x"));
        let header = json!({
            "header": { "config": { "provider": "deepseek", "model": "deepseek-chat" } },
        });
        let state = apply(&state, "request/header", &header);
        assert_eq!(
            state.pending,
            Some(serde_json::from_value(selection("openai", "gpt-x")).expect("map"))
        );
        assert_eq!(
            state.last_used,
            Some(serde_json::from_value(selection("deepseek", "deepseek-chat")).expect("map"))
        );
    }

    /// The view's `next` falls back to lastUsed when nothing is pending.
    #[test]
    fn the_view_falls_back_to_the_last_used_route() {
        let header = json!({
            "header": { "config": { "provider": "deepseek", "model": "deepseek-chat" } },
        });
        let state = apply(&init(), "request/header", &header);
        let value = view(&state);
        assert_eq!(value["next"], selection("deepseek", "deepseek-chat"));
        assert_eq!(value["lastUsed"], selection("deepseek", "deepseek-chat"));
    }

    /// An empty state views two nulls, never a fabricated selection.
    #[test]
    fn an_empty_state_views_nulls() {
        let value = view(&init());
        assert!(value["lastUsed"].is_null());
        assert!(value["next"].is_null());
    }

    /// The encoded state round-trips through the decoder.
    #[test]
    fn the_state_round_trips() {
        let state = apply(&init(), "model/selection", &selection("openai", "gpt-x"));
        let encoded = encode_state(&state);
        assert_eq!(decode_state(&encoded).expect("decode"), state);
    }

    /// A malformed seed declines the fold rather than silently resetting.
    #[test]
    fn a_malformed_seed_is_refused() {
        decode_state(&json!({ "lastUsed": { "provider": 3 } })).unwrap_err();
        decode_state(&json!([])).unwrap_err();
    }

    /// A `request/header` without a usable config leaves the state alone.
    #[test]
    fn a_header_without_a_config_is_ignored() {
        let state = ModelSelectionState::default();
        assert_eq!(apply(&state, "request/header", &json!({})), state);
    }

    /// A route needs both halves: an absent or empty half names none.
    #[test]
    fn route_of_requires_both_halves() {
        assert_eq!(route_of(Some("p"), Some("m")), Some(("p", "m")));
        assert_eq!(route_of(Some("p"), None), None);
        assert_eq!(route_of(None, Some("m")), None);
        assert_eq!(route_of(Some(""), Some("m")), None);
        assert_eq!(
            selection_route(&AgentOptions {
                provider: Some("p".to_owned()),
                model: Some("m".to_owned()),
                ..AgentOptions::default()
            }),
            Some(("p", "m"))
        );
        assert_eq!(selection_route(&AgentOptions::default()), None);
    }

    /// dsh `routeLabel`: the bare model within one provider, the
    /// qualified route across providers; `sameRoute` is the exact pair.
    #[test]
    fn route_labels_follow_the_shared_provider() {
        assert_eq!(route_label(("a", "x"), ("a", "y")), "x");
        assert_eq!(route_label(("a", "x"), ("b", "y")), "a/x");
        assert!(same_route(("a", "x"), ("a", "x")));
        assert!(!same_route(("a", "x"), ("a", "y")));
    }

    /// dsh `boundContextSummary`: whole within the bound, head plus one
    /// ellipsis past it, counted in scalar values.
    #[test]
    fn summary_binds_in_scalar_values() {
        let exact = "é".repeat(NOTICE_SUMMARY_MAX_CHARS);
        assert_eq!(bound_summary(&exact), exact);
        let over = format!("{exact}z");
        let bounded = bound_summary(&over);
        assert_eq!(bounded.chars().count(), NOTICE_SUMMARY_MAX_CHARS);
        assert!(bounded.ends_with('…'));
        assert_eq!(
            bounded
                .chars()
                .take(NOTICE_SUMMARY_MAX_CHARS - 1)
                .collect::<String>(),
            "é".repeat(NOTICE_SUMMARY_MAX_CHARS - 1)
        );
    }

    /// The switch notice is a user-role message whose source is the
    /// `model-selection` notice kind with the bounded `from → to`
    /// summary and the verbatim dsh text.
    #[test]
    fn switch_notice_carries_the_notice_source_and_text() {
        let notice = switch_notice(MessageId::new("id-1".to_owned()), ("a", "x"), ("a", "y"));
        let Message::Known(known) = &notice else {
            panic!("the notice is a known user message");
        };
        let KnownMessage::User {
            source, content, ..
        } = known.as_ref()
        else {
            panic!("the notice has the user role");
        };
        let MessageSource::Other(raw) = source else {
            panic!("the source rides the merge-extensible fallback");
        };
        assert_eq!(raw.get("kind"), Some(&json!(NOTICE_SOURCE_KIND)));
        assert_eq!(raw.get("form"), Some(&json!("notice")));
        assert_eq!(raw.get("summary"), Some(&json!("x → y")));
        let fr_wire::content::ContentBlock::Known(fr_wire::content::KnownContentBlock::Text {
            text,
        }) = &content[0]
        else {
            panic!("the notice is one text block");
        };
        assert_eq!(
            text,
            "[model changed: assistant turns above this point were generated by x; the session continues with y]"
        );
        // Across providers both labels qualify.
        let cross = switch_notice(MessageId::new("id-2".to_owned()), ("a", "x"), ("b", "y"));
        let Message::Known(known) = &cross else {
            panic!("the notice is a known user message");
        };
        let KnownMessage::User { source, .. } = known.as_ref() else {
            panic!("the notice has the user role");
        };
        let MessageSource::Other(raw) = source else {
            panic!("the source rides the merge-extensible fallback");
        };
        assert_eq!(raw.get("summary"), Some(&json!("a/x → b/y")));
    }

    /// A summary past the bound is ellipsized, never unbounded.
    #[test]
    fn switch_notice_bounds_a_long_summary() {
        let long = "m".repeat(NOTICE_SUMMARY_MAX_CHARS);
        let notice = switch_notice(
            MessageId::new("id-3".to_owned()),
            ("a", long.as_str()),
            ("b", long.as_str()),
        );
        let Message::Known(known) = &notice else {
            panic!("the notice is a known user message");
        };
        let KnownMessage::User { source, .. } = known.as_ref() else {
            panic!("the notice has the user role");
        };
        let MessageSource::Other(raw) = source else {
            panic!("the source rides the merge-extensible fallback");
        };
        let summary = raw
            .get("summary")
            .and_then(serde_json::Value::as_str)
            .expect("the notice carries a summary");
        assert_eq!(summary.chars().count(), NOTICE_SUMMARY_MAX_CHARS);
        assert!(summary.ends_with('…'));
    }

    /// A logged header fixture carrying only a route.
    fn logged_header(provider: &str, model: &str) -> EpochHeader {
        EpochHeader {
            config: CallConfig {
                provider: provider.to_owned(),
                model: model.to_owned(),
                controls: CallControls::default(),
            },
            adapter_defaults: None,
            tools: None,
        }
    }

    /// A selection fixture naming only a route.
    fn declared(provider: Option<&str>, model: Option<&str>) -> AgentOptions {
        AgentOptions {
            provider: provider.map(str::to_owned),
            model: model.map(str::to_owned),
            ..AgentOptions::default()
        }
    }

    /// The `summary` one notice carries, if any.
    fn notice_summary(notice: &Message) -> Option<String> {
        let Message::Known(known) = notice else {
            return None;
        };
        let KnownMessage::User { source, .. } = known.as_ref() else {
            return None;
        };
        let MessageSource::Other(raw) = source else {
            return None;
        };
        raw.get("summary")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    }

    /// The effective route: a declared half wins, an undeclared half
    /// falls back to the logged header's; with no header (an instance's
    /// first request) an undeclared half names no route.
    #[test]
    fn effective_route_prefers_the_declared_half() {
        let logged = logged_header("p", "m");
        assert_eq!(
            effective_route(&declared(Some("q"), Some("n")), Some(&logged)),
            ("q".to_owned(), "n".to_owned())
        );
        assert_eq!(
            effective_route(&declared(None, None), Some(&logged)),
            ("p".to_owned(), "m".to_owned()),
            "an undeclared selection is the logged route"
        );
        assert_eq!(
            effective_route(&declared(Some("q"), None), Some(&logged)),
            ("q".to_owned(), "m".to_owned()),
            "a half-declared selection keeps the logged other half"
        );
        assert_eq!(
            effective_route(&declared(None, None), None),
            (String::new(), String::new())
        );
    }

    /// The notice decision: a switched route (full or half) appends, an
    /// unchanged or effort-only route does not, and an undeclared selection
    /// is the logged route — on a resumed instance's first request as on
    /// every later one.
    #[test]
    fn route_change_notice_follows_the_effective_route() {
        let logged = logged_header("p", "m");
        let id = || MessageId::new("id-n".to_owned());
        let switched = route_change_notice(&declared(Some("q"), Some("n")), &logged, id())
            .expect("a switched route appends");
        assert_eq!(notice_summary(&switched).as_deref(), Some("p/m → q/n"));
        let half = route_change_notice(&declared(Some("q"), None), &logged, id())
            .expect("a half switch appends on the route it runs under");
        assert_eq!(notice_summary(&half).as_deref(), Some("p/m → q/m"));
        assert!(
            route_change_notice(&declared(Some("p"), Some("m")), &logged, id()).is_none(),
            "an unchanged route appends nothing"
        );
        assert!(
            route_change_notice(&declared(None, None), &logged, id()).is_none(),
            "an undeclared selection is the logged route (a resume without a route)"
        );
    }
}
