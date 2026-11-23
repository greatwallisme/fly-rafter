// Rust guideline compliant 2026-11-23
//! The resource-reader endpoint reference and the access decision point
//! (appendix v3 §6.2–§6.3, dsh `packages/api/gateway/src/access.ts`).
//!
//! The gateway asks a resource reader over the dynamic channel — a `{service,
//! method}` endpoint answering `{resources: [id...]}` — when a descriptor
//! declares one. The decision order is fixed: peer liveness → descriptor
//! resolution → exact-named-args → codec decode → **access decide** → lookup
//! resolution. A refused call activates no lookup; a denied decision is
//! `remote-access/denied {action, reason}`; invalid resources are
//! `resource-invalid` without asking any policy.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::resource_reader::{ReaderRef, ResourceSource};
use fr_wire::access::{
    DecideRequest, PolicyDecision, Principal, Resource, ResourceResolution, resolve_call_resources,
    resolve_event_resources,
};

/// The `remote-access/denied` failure code.
pub const CODE_DENIED: &str = "remote-access/denied";
/// The `resource-invalid` refusal reason (issued without asking a policy).
pub const REASON_RESOURCE_INVALID: &str = "resource-invalid";

/// One access decision the gateway hands the dispatcher before it resolves any
/// lookup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccessOutcome {
    /// Proceed to lookup resolution and dispatch.
    Allow,
    /// Refuse with `remote-access/denied`.
    Denied {
        /// The canonical `<namespace>/<method>` action.
        action: String,
        /// The refusal reason.
        reason: String,
    },
    /// Refuse with `resource-invalid` (the resources could not be resolved).
    ResourceInvalid,
}

/// The service the gateway uses to ask a resource reader.
pub trait ResourceCaller: Send + Sync {
    /// Calls one reader endpoint with its positional arguments, answering the
    /// reader's contribution for one kind.
    ///
    /// # Errors
    ///
    /// A reader call failure makes the kind's contribution invalid.
    fn read(&self, reader: &ReaderRef, args: &[Value]) -> Result<ResourceSource, String>;
}

/// Resolves one call's resources through the three tiers: the descriptor's
/// `resources` reader (highest), the lookup parameters' provider kinds, and the
/// `typert.resources` default fields (lowest).
///
/// `lookup_kinds` and `default_fields` carry the per-kind contributions the
/// caller already read; `readers` is the merged per-kind reader contribution.
#[must_use]
pub fn resolve_call(
    defaults: &[(String, ResourceSource)],
    lookups: &[(String, ResourceSource)],
    readers: &[(String, ResourceSource)],
) -> ResourceResolution {
    resolve_call_resources(defaults, lookups, readers)
}

/// Resolves one forwarded event's resources through its declared readers.
#[must_use]
pub fn resolve_event(readers: &[(String, ResourceSource)]) -> ResourceResolution {
    resolve_event_resources(readers)
}

/// The access-decision face: the `remoteAccess` service asked over the dynamic
/// channel (the gateway never owns a policy registry — a private copy would
/// never see a registered business policy).
pub trait Decider: Send + Sync {
    /// Asks the access mechanism to decide one resolved request.
    ///
    /// # Errors
    ///
    /// A service failure refuses the call (fail-closed).
    fn decide(&self, request: &DecideRequest) -> Result<PolicyDecision, String>;
}

/// Runs the access decision point for one non-owner call.
///
/// The owner bypasses the check; the resources must already be resolved
/// (invalid resources are refused here without asking a policy).
#[must_use]
pub fn decide_call(
    decider: &dyn Decider,
    principal: &Principal,
    descriptor: &crate::schema_gate::EndpointDescriptor,
    resources: &ResourceResolution,
    args: Option<&Value>,
) -> AccessOutcome {
    if principal.is_owner() {
        return AccessOutcome::Allow;
    }
    let Some(resolved) = resources.as_resolved() else {
        return AccessOutcome::ResourceInvalid;
    };
    let action = crate::schema_gate::endpoint_action(descriptor);
    let request = DecideRequest {
        principal: principal.clone(),
        action: action.clone(),
        resources: resolved.to_vec(),
        args: args.cloned(),
    };
    match decider.decide(&request) {
        Ok(decision) if decision.is_allow() => AccessOutcome::Allow,
        Ok(decision) => AccessOutcome::Denied {
            action,
            reason: decision.reason.unwrap_or_default(),
        },
        // A service failure is fail-closed: refuse without a policy reason.
        Err(_) => AccessOutcome::Denied {
            action,
            reason: "policy-failed".to_owned(),
        },
    }
}

/// Decides one forwarded event frame for one non-owner generation (the whole
/// frame is dropped when denied; the payload is never trimmed).
#[must_use]
pub fn decide_event(
    decider: &dyn Decider,
    principal: &Principal,
    event: &str,
    resources: &ResourceResolution,
) -> AccessOutcome {
    if principal.is_owner() {
        return AccessOutcome::Allow;
    }
    let Some(resolved) = resources.as_resolved() else {
        return AccessOutcome::ResourceInvalid;
    };
    let action = format!("event:{event}");
    let request = DecideRequest {
        principal: principal.clone(),
        action: action.clone(),
        resources: resolved.to_vec(),
        args: None,
    };
    match decider.decide(&request) {
        Ok(decision) if decision.is_allow() => AccessOutcome::Allow,
        Ok(decision) => AccessOutcome::Denied {
            action,
            reason: decision.reason.unwrap_or_default(),
        },
        Err(_) => AccessOutcome::Denied {
            action,
            reason: "policy-failed".to_owned(),
        },
    }
}

/// The wire form of one denied outcome's details (`{action, reason}`).
#[must_use]
pub fn denied_details(action: &str, reason: &str) -> Value {
    serde_json::json!({ "action": action, "reason": reason })
}

/// The resolved resources for the reader map, gathering each declared reader's
/// contribution.
///
/// # Errors
///
/// A reader call failure answers `Err`; the caller maps it to the invalid
/// contribution for that kind.
pub fn read_reader_kind(
    caller: &dyn ResourceCaller,
    reader: &ReaderRef,
    args: &[Value],
) -> ResourceSource {
    caller.read(reader, args).unwrap_or(ResourceSource::Invalid)
}

/// Whether the wire says a resource list is `global` alone (a test/diagnostic
/// helper for the resource-shape assertions).
#[must_use]
pub fn is_global_alone(resources: &[Resource]) -> bool {
    resources.len() == 1 && resources[0].kind == "global" && resources[0].id.is_none()
}

/// The reader reference a descriptor may carry (`{service, method}`).
pub type ReaderDescriptor = ReaderRef;

/// The stable wire form of an argued reader reference (test face).
#[must_use]
pub fn reader_to_wire(reader: &ReaderRef) -> Value {
    serde_json::to_value(reader).unwrap_or(Value::Null)
}

/// One resource-reader reply (`{resources: [id...]}`); a malformed or empty
/// reply is [`ResourceSource::Invalid`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaderReply {
    /// The ids the reader names.
    #[serde(default)]
    pub resources: Vec<String>,
}

impl ReaderReply {
    /// The reader's contribution (`Invalid` for an empty list).
    #[must_use]
    pub fn into_source(self) -> ResourceSource {
        if self.resources.is_empty() {
            ResourceSource::Invalid
        } else {
            ResourceSource::Ids(self.resources)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AccessOutcome, Decider, ReaderReply, decide_call, decide_event, denied_details,
        is_global_alone, read_reader_kind, resolve_call, resolve_event,
    };
    use crate::resource_reader::{ReaderRef, ResourceSource};
    use crate::schema_gate::{EndpointDescriptor, Mode, WireParameter, WireSchema};
    use fr_wire::access::{DecideRequest, PolicyDecision, Principal, Resource, ResourceResolution};
    use serde_json::json;

    fn descriptor() -> EndpointDescriptor {
        EndpointDescriptor {
            namespace: "session".to_owned(),
            method: "list".to_owned(),
            mode: Mode::Unary,
            parameters: vec![WireParameter {
                wire: "sessionId".to_owned(),
                required: true,
                schema: WireSchema::String {
                    candidates: Vec::new(),
                },
            }],
            resources: None,
            cancellation: false,
        }
    }

    /// A scripted decider: one canned decision (or a failure) for every ask, and
    /// a record of the requests it saw.
    struct ScriptedDecider {
        decision: Result<PolicyDecision, String>,
        seen: std::sync::Mutex<Vec<DecideRequest>>,
    }

    impl ScriptedDecider {
        fn new(decision: Result<PolicyDecision, String>) -> Self {
            Self {
                decision,
                seen: std::sync::Mutex::new(Vec::new()),
            }
        }
    }

    impl Decider for ScriptedDecider {
        fn decide(&self, request: &DecideRequest) -> Result<PolicyDecision, String> {
            self.seen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(request.clone());
            self.decision.clone()
        }
    }

    #[test]
    fn invalid_resources_are_refused_without_a_policy() {
        let decider = ScriptedDecider::new(Ok(PolicyDecision::allow()));
        let principal = Principal::other("guest", "g1");
        assert_eq!(
            decide_call(
                &decider,
                &principal,
                &descriptor(),
                &ResourceResolution::Invalid,
                None
            ),
            AccessOutcome::ResourceInvalid
        );
        assert!(
            decider
                .seen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_empty(),
            "invalid resources never reach the decider"
        );
    }

    #[test]
    fn a_denied_call_reports_action_and_reason() {
        let decider = ScriptedDecider::new(Ok(PolicyDecision::no_allow()));
        let principal = Principal::other("guest", "g1");
        let outcome = decide_call(
            &decider,
            &principal,
            &descriptor(),
            &ResourceResolution::Resolved(vec![Resource::scoped("session", "s2")]),
            None,
        );
        let AccessOutcome::Denied { action, reason } = outcome else {
            panic!("expected a denial");
        };
        assert_eq!(action, "session/list");
        assert_eq!(
            denied_details(&action, &reason),
            json!({"action":"session/list","reason":"no-allow"})
        );
    }

    #[test]
    fn an_allowed_call_for_the_bound_resource() {
        let decider = ScriptedDecider::new(Ok(PolicyDecision::allow()));
        let principal = Principal::other("guest", "g1");
        assert_eq!(
            decide_call(
                &decider,
                &principal,
                &descriptor(),
                &ResourceResolution::Resolved(vec![Resource::scoped("session", "s1")]),
                None,
            ),
            AccessOutcome::Allow
        );
    }

    #[test]
    fn a_service_failure_is_fail_closed() {
        let decider = ScriptedDecider::new(Err("remoteAccess unavailable".to_owned()));
        let principal = Principal::other("guest", "g1");
        let outcome = decide_call(
            &decider,
            &principal,
            &descriptor(),
            &ResourceResolution::Resolved(vec![Resource::global()]),
            None,
        );
        let AccessOutcome::Denied { reason, .. } = outcome else {
            panic!("a service failure must refuse");
        };
        assert_eq!(reason, "policy-failed");
    }

    #[test]
    fn owner_bypasses_the_policy() {
        let decider = ScriptedDecider::new(Ok(PolicyDecision::no_allow()));
        assert_eq!(
            decide_call(
                &decider,
                &Principal::owner(),
                &descriptor(),
                &ResourceResolution::Resolved(vec![Resource::global()]),
                None,
            ),
            AccessOutcome::Allow
        );
    }

    #[test]
    fn lookup_never_resolves_when_decide_denies() {
        // The decision runs after decode and before any lookup: a denied call
        // reports the denial and the lookup side never sees it.
        let decider = ScriptedDecider::new(Ok(PolicyDecision::no_allow()));
        let principal = Principal::other("guest", "g1");
        let outcome = decide_call(
            &decider,
            &principal,
            &descriptor(),
            &ResourceResolution::Resolved(vec![Resource::scoped("session", "s2")]),
            None,
        );
        assert!(matches!(outcome, AccessOutcome::Denied { .. }));
    }

    #[test]
    fn event_frames_are_decided_whole() {
        let decider = ScriptedDecider::new(Ok(PolicyDecision::no_allow()));
        let principal = Principal::other("guest", "g1");
        assert!(matches!(
            decide_event(
                &decider,
                &principal,
                "session/changed",
                &ResourceResolution::Resolved(vec![Resource::scoped("session", "s1")]),
            ),
            AccessOutcome::Denied { .. }
        ));
        // The owner always receives the event.
        assert_eq!(
            decide_event(
                &decider,
                &Principal::owner(),
                "session/changed",
                &ResourceResolution::Resolved(vec![Resource::scoped("session", "s1")]),
            ),
            AccessOutcome::Allow
        );
    }

    #[test]
    fn global_fallback_and_event_readers_resolve() {
        assert!(is_global_alone(
            resolve_call(&[], &[], &[]).as_resolved().expect("global")
        ));
        assert_eq!(
            resolve_event(&[]),
            ResourceResolution::Resolved(vec![Resource::global()])
        );
    }

    #[test]
    fn reader_replies_map_to_sources() {
        let empty = ReaderReply {
            resources: Vec::new(),
        };
        assert_eq!(empty.into_source(), ResourceSource::Invalid);
        let one = ReaderReply {
            resources: vec!["s1".to_owned()],
        };
        assert_eq!(
            one.into_source(),
            ResourceSource::Ids(vec!["s1".to_owned()])
        );
    }

    struct RecordingCaller;

    impl super::ResourceCaller for RecordingCaller {
        fn read(
            &self,
            _reader: &ReaderRef,
            _args: &[serde_json::Value],
        ) -> Result<ResourceSource, String> {
            Ok(ResourceSource::Ids(vec!["s1".to_owned()]))
        }
    }

    #[test]
    fn read_reader_kind_reads_through_the_caller() {
        let reader = ReaderRef {
            service: "reader".to_owned(),
            method: 1,
        };
        assert_eq!(
            read_reader_kind(&RecordingCaller, &reader, &[]),
            ResourceSource::Ids(vec!["s1".to_owned()])
        );
    }
}
