// Rust guideline compliant 2026-11-23
//! The remote-access registry: `decide`, list filtering, and the per-Peer
//! snapshot generations (appendix v3 §7; a function-level transcription of dsh
//! `packages/api/remote-access/src/index.ts`).
//!
//! Owner principals are always allowed, and so is the `remoteAccess/follow`
//! action (every Peer reads its own snapshot). Otherwise an action is allowed
//! only when, on every listed resource, some binding of the principal's policy
//! names that resource, has a role listing the action, and has no condition or a
//! condition that allows. `bindings()` is called once per decision (never
//! cached across decisions, never twice inside one). A thrown `bindings()`, a
//! thrown condition, or a thrown `explain()` is contained as `policy-failed` and
//! reported once per policy until `invalidate()`.

use std::collections::BTreeSet;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::resource::Resource;

/// The always-allow follow action name (camelCase, verbatim dsh wire word).
pub const FOLLOW_ACTION: &str = "remoteAccess/follow";

/// The no-policy / no-binding refusal reason.
pub const REASON_NO_ALLOW: &str = "no-allow";

/// The policy-failure refusal reason.
pub const REASON_POLICY_FAILED: &str = "policy-failed";

pub use fr_wire::access::PolicyDecision;

pub use fr_wire::access::Principal;

/// One role: a named action set over one resource kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Role {
    /// The role name (diagnostics only).
    pub name: String,
    /// The resource kind every binding of this role names.
    pub resource: String,
    /// The actions the role allows on its binding's resource (`<ns>/<method>`
    /// endpoints and `event:<name>` notification actions).
    pub actions: Vec<String>,
}

impl Role {
    /// Whether the role lists one action.
    #[must_use]
    pub fn lists(&self, action: &str) -> bool {
        self.actions.iter().any(|candidate| candidate == action)
    }
}

/// One binding: a role on one resource, with an optional refining condition
/// (the condition index into the policy's own table).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    /// The role.
    pub role: Role,
    /// The resource the binding names.
    pub resource: Resource,
    /// The optional condition index; `None` allows every action the role lists
    /// on the resource.
    pub condition: Option<usize>,
}

pub use fr_wire::access::Grant;

pub use fr_wire::access::SnapshotFrame;

/// One condition request (a binding's refining test).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConditionRequest<'a> {
    /// The action under test.
    pub action: &'a str,
    /// The binding's resource.
    pub resource: &'a Resource,
    /// The call's named arguments, absent for events and snapshots.
    pub args: Option<&'a serde_json::Value>,
}

/// One ask to a business policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyRequest<'a> {
    /// The caller or recipient.
    pub principal: &'a Principal,
    /// The action (`<ns>/<method>` or `event:<name>`).
    pub action: &'a str,
    /// Every resource the action touches.
    pub resources: &'a [Resource],
    /// The call's named arguments, absent for events and snapshots.
    pub args: Option<&'a serde_json::Value>,
}

/// One business policy (one principal kind).
///
/// `bindings()` is called once per decision, once per `allows()`, and once per
/// snapshot computation; the implementation must recompute (no cross-decision
/// cache) so a long-running stream sees binding changes from the next check.
pub trait RemotePolicy: Send + Sync {
    /// Every binding the principal holds now.
    ///
    /// # Errors
    ///
    /// A thrown `bindings()` is contained as `policy-failed` (the err text is
    /// the operator diagnostic).
    fn bindings(&self, principal: &Principal) -> Result<Vec<Binding>, String>;

    /// One binding's refining condition; index into this policy's table.
    ///
    /// # Errors
    ///
    /// A thrown condition is contained as `policy-failed`.
    fn condition(
        &self,
        index: usize,
        request: &ConditionRequest<'_>,
    ) -> Result<PolicyDecision, String>;

    /// The reason a refused request reports, or `None` for `no-allow`.
    ///
    /// # Errors
    ///
    /// A thrown `explain()` is contained as `policy-failed`.
    fn explain(&self, _request: &PolicyRequest<'_>) -> Result<Option<String>, String> {
        Ok(None)
    }
}

/// The diagnostic sink the registry reports one policy's first failure through.
pub trait Diagnostics: Send + Sync {
    /// Emits one line.
    fn line(&self, text: &str);
}

/// One registered policy.
struct Entry {
    kind: String,
    policy: Box<dyn RemotePolicy>,
}

/// The registry.
#[derive(Default)]
pub struct RemoteAccess {
    entries: Mutex<Vec<Entry>>,
    /// Kinds whose failure was already reported since the last `invalidate()`.
    reported: Mutex<BTreeSet<String>>,
    diagnostics: Mutex<Option<std::sync::Arc<dyn Diagnostics>>>,
    /// The open follow generations.
    followers: Mutex<Vec<Follower>>,
}

impl std::fmt::Debug for RemoteAccess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteAccess").finish_non_exhaustive()
    }
}

/// One open follow generation (a non-owner snapshot reader).
struct Follower {
    principal: Principal,
    /// Whether the generation's carrier signal is still live.
    alive: std::sync::Arc<dyn Fn() -> bool + Send + Sync>,
    /// Wakes the reader so it recomputes.
    wake: std::sync::Arc<dyn Fn() + Send + Sync>,
}

/// The internal evaluation result before `explain()`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Evaluation {
    Allow,
    /// No binding allows; carries the first refusing condition's decision.
    Refuse(Option<PolicyDecision>),
    Failed,
}

impl RemoteAccess {
    /// Builds an empty registry (no policies; every non-owner ask denies).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Installs the diagnostic sink for policy-failure reporting.
    pub fn set_diagnostics(&self, sink: std::sync::Arc<dyn Diagnostics>) {
        *self
            .diagnostics
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(sink);
    }

    /// Registers the policy of one non-owner principal kind.
    ///
    /// # Errors
    ///
    /// A second registration for the same kind refuses and keeps the first
    /// policy.
    pub fn register_policy(&self, kind: &str, policy: Box<dyn RemotePolicy>) -> Result<(), String> {
        {
            let mut entries = self
                .entries
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if entries.iter().any(|entry| entry.kind == kind) {
                return Err(format!(
                    "remote access: principal kind {kind:?} already has a policy"
                ));
            }
            entries.push(Entry {
                kind: kind.to_owned(),
                policy,
            });
        }
        self.invalidate(None);
        Ok(())
    }

    /// Removes one principal kind's policy (the disposer face).
    pub fn remove_policy(&self, kind: &str) {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|entry| entry.kind != kind);
        self.invalidate(None);
    }

    /// Reports that the bindings or condition answers for `principal` may have
    /// changed; open snapshots re-push and each policy's next failure reports
    /// again. `None` affects every principal.
    pub fn invalidate(&self, principal: Option<&Principal>) {
        self.reported
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        let key = principal.map(Principal::identity);
        let followers = self
            .followers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for follower in followers.iter() {
            if key
                .as_deref()
                .is_none_or(|target| follower.principal.identity() == target)
            {
                (follower.wake)();
            }
        }
    }

    /// Decides one request whose resources the caller already resolved.
    ///
    /// Owner and `remoteAccess/follow` always allow; a non-owner principal with
    /// no policy denies `no-allow`; otherwise every listed resource must have an
    /// allowing binding, and the first refusal settles the decision.
    #[must_use]
    pub fn decide(&self, request: &PolicyRequest<'_>) -> PolicyDecision {
        if request.principal.is_owner() || request.action == FOLLOW_ACTION {
            return PolicyDecision::allow();
        }
        let Some(kind) = request.principal.kind() else {
            return PolicyDecision::allow();
        };
        if !self.has_policy(kind) {
            return PolicyDecision::no_allow();
        }
        // One `bindings()` call per decision.
        let Ok(bindings) = self.bindings_of(kind, request.principal, request.action) else {
            return PolicyDecision::policy_failed();
        };
        for resource in request.resources {
            match self.evaluate(kind, &bindings, request.action, resource, request.args) {
                Evaluation::Allow => {}
                Evaluation::Failed => return PolicyDecision::policy_failed(),
                Evaluation::Refuse(refusal) => {
                    return refusal.unwrap_or_else(|| self.explain(kind, request));
                }
            }
        }
        PolicyDecision::allow()
    }

    /// Whether an item of one resource is allowed inside the current Remote
    /// call (the list-filtering face): the caller's endpoint action must be
    /// allowed on `resource` without call arguments.
    #[must_use]
    pub fn allows(&self, principal: &Principal, action: &str, resource: &Resource) -> bool {
        if principal.is_owner() {
            return true;
        }
        let Some(kind) = principal.kind() else {
            return true;
        };
        if !self.has_policy(kind) {
            return false;
        }
        let Ok(bindings) = self.bindings_of(kind, principal, action) else {
            return false;
        };
        matches!(
            self.evaluate(kind, &bindings, action, resource, None),
            Evaluation::Allow
        )
    }

    /// The baseline a page opens with before its snapshot stream connects.
    #[must_use]
    pub fn snapshot_for(&self, principal: &Principal) -> SnapshotFrame {
        if principal.is_owner() {
            return SnapshotFrame::Baseline {
                owner: true,
                grants: Vec::new(),
            };
        }
        SnapshotFrame::Baseline {
            owner: false,
            grants: self.grants_for(principal),
        }
    }

    /// The grants a non-owner principal holds now: one per bound resource, in
    /// first-binding order, with the endpoint actions `decide` would allow there
    /// without call arguments; event actions stay out; a resource with no such
    /// action gets no grant.
    #[must_use]
    pub fn grants_for(&self, principal: &Principal) -> Vec<Grant> {
        let Some(kind) = principal.kind() else {
            return Vec::new();
        };
        let Ok(bindings) = self.bindings_of(kind, principal, "a snapshot") else {
            return Vec::new();
        };
        let mut grants: Vec<Grant> = Vec::new();
        let mut seen: Vec<Resource> = Vec::new();
        for binding in &bindings {
            if seen.iter().any(|other| other.same_as(&binding.resource)) {
                continue;
            }
            seen.push(binding.resource.clone());
            let mut candidates: BTreeSet<String> = BTreeSet::new();
            for other in &bindings {
                if !other.resource.same_as(&binding.resource) {
                    continue;
                }
                for action in &other.role.actions {
                    if !action.starts_with("event:") {
                        candidates.insert(action.clone());
                    }
                }
            }
            let actions: Vec<String> = candidates
                .into_iter()
                .filter(|action| {
                    matches!(
                        self.evaluate(kind, &bindings, action, &binding.resource, None),
                        Evaluation::Allow
                    )
                })
                .collect();
            if !actions.is_empty() {
                grants.push(Grant {
                    resource: binding.resource.clone(),
                    actions,
                });
            }
        }
        grants
    }

    /// The frames one follow generation emits after an `invalidate()`: the
    /// upserts for grants that appeared or changed, then the removes for grants
    /// that disappeared.
    #[must_use]
    pub fn follow_delta(previous: &[Grant], next: &[Grant]) -> Vec<SnapshotFrame> {
        let mut frames: Vec<SnapshotFrame> = Vec::new();
        for grant in next {
            let before = previous
                .iter()
                .find(|other| other.resource.same_as(&grant.resource));
            if before.is_none_or(|other| other.actions != grant.actions) {
                frames.push(SnapshotFrame::Upsert {
                    grant: grant.clone(),
                });
            }
        }
        for grant in previous {
            if !next
                .iter()
                .any(|other| other.resource.same_as(&grant.resource))
            {
                frames.push(SnapshotFrame::Remove {
                    resource: grant.resource.clone(),
                });
            }
        }
        frames
    }

    /// Opens one follow generation, registers its wake handle, and answers its
    /// opening baseline.
    #[must_use]
    pub fn follow_open(
        &self,
        principal: &Principal,
        alive: std::sync::Arc<dyn Fn() -> bool + Send + Sync>,
        wake: std::sync::Arc<dyn Fn() + Send + Sync>,
    ) -> SnapshotFrame {
        let baseline = self.snapshot_for(principal);
        self.followers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(Follower {
                principal: principal.clone(),
                alive,
                wake,
            });
        baseline
    }

    /// Closes one follow generation (idempotent).
    pub fn follow_close(&self, principal: &Principal) {
        self.followers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|follower| follower.principal.identity() != principal.identity());
    }

    /// The open follower's liveness, or `None` when no such generation is open.
    #[must_use]
    pub fn follower_alive(&self, principal: &Principal) -> Option<bool> {
        let followers = self
            .followers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        followers
            .iter()
            .find(|follower| follower.principal.identity() == principal.identity())
            .map(|follower| (follower.alive)())
    }

    /// Whether a principal kind has a policy.
    fn has_policy(&self, kind: &str) -> bool {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .any(|entry| entry.kind == kind)
    }

    /// One `bindings()` call; `Err(())` after a reported failure.
    fn bindings_of(
        &self,
        kind: &str,
        principal: &Principal,
        purpose: &str,
    ) -> Result<Vec<Binding>, ()> {
        let outcome = {
            let entries = self
                .entries
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            entries
                .iter()
                .find(|entry| entry.kind == kind)
                .map(|entry| entry.policy.bindings(principal))
        };
        match outcome {
            Some(Ok(bindings)) => Ok(bindings),
            Some(Err(detail)) => {
                self.report(kind, &format!("list bindings for {purpose}"), &detail);
                Err(())
            }
            None => Err(()),
        }
    }

    /// Finds a binding on `resource` whose role lists `action` and whose
    /// condition, if any, allows. The first refusing condition's decision rides
    /// the `Refuse` arm for the caller's `explain()` fallback.
    fn evaluate(
        &self,
        kind: &str,
        bindings: &[Binding],
        action: &str,
        resource: &Resource,
        args: Option<&serde_json::Value>,
    ) -> Evaluation {
        let mut refusal: Option<PolicyDecision> = None;
        for binding in bindings {
            if !binding.resource.same_as(resource) || !binding.role.lists(action) {
                continue;
            }
            let Some(index) = binding.condition else {
                return Evaluation::Allow;
            };
            let outcome = {
                let entries = self
                    .entries
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                entries
                    .iter()
                    .find(|entry| entry.kind == kind)
                    .map(|entry| {
                        let request = ConditionRequest {
                            action,
                            resource,
                            args,
                        };
                        entry.policy.condition(index, &request)
                    })
            };
            match outcome {
                Some(Ok(decision)) if decision.is_allow() => return Evaluation::Allow,
                Some(Ok(decision)) => {
                    if refusal.is_none() {
                        refusal = Some(decision);
                    }
                }
                Some(Err(detail)) => {
                    self.report(kind, &format!("evaluate a condition for {action}"), &detail);
                    return Evaluation::Failed;
                }
                None => return Evaluation::Failed,
            }
        }
        Evaluation::Refuse(refusal)
    }

    /// The refusal reason `explain()` names, else `no-allow`; `policy-failed`
    /// when it throws.
    fn explain(&self, kind: &str, request: &PolicyRequest<'_>) -> PolicyDecision {
        let outcome = {
            let entries = self
                .entries
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            entries
                .iter()
                .find(|entry| entry.kind == kind)
                .map(|entry| entry.policy.explain(request))
        };
        match outcome {
            Some(Ok(Some(reason))) => PolicyDecision::deny(reason),
            Some(Ok(None)) | None => PolicyDecision::no_allow(),
            Some(Err(detail)) => {
                self.report(
                    kind,
                    &format!("explain a refusal of {}", request.action),
                    &detail,
                );
                PolicyDecision::policy_failed()
            }
        }
    }

    /// Reports one policy failure once per policy until the next `invalidate()`.
    fn report(&self, kind: &str, action: &str, detail: &str) {
        {
            let mut reported = self
                .reported
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !reported.insert(kind.to_owned()) {
                return;
            }
        }
        let line = format!(
            "remote access: the {kind:?} policy failed to {action} ({detail}); its further failures are not reported until access state changes"
        );
        let sink = self
            .diagnostics
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(sink) = sink {
            sink.line(&line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Binding, ConditionRequest, Diagnostics, FOLLOW_ACTION, Grant, PolicyDecision,
        PolicyRequest, Principal, RemoteAccess, RemotePolicy, Role, SnapshotFrame,
    };
    use crate::resource::Resource;
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Debug, Default)]
    struct RecordingDiagnostics {
        lines: Mutex<Vec<String>>,
    }

    impl Diagnostics for RecordingDiagnostics {
        fn line(&self, text: &str) {
            self.lines
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(text.to_owned());
        }
    }

    /// The scripted bindings closure type.
    type BindingsScript = Box<dyn Fn(&Principal) -> Vec<Binding> + Send + Sync>;

    /// A policy driven by a script: `bindings` answers a caller-supplied closure
    /// so a test can vary it between decisions (and a `bindings_error` flag can
    /// make it throw); `condition` answers a canned decision table.
    struct ScriptedPolicy {
        bindings: BindingsScript,
        bindings_error: std::sync::atomic::AtomicBool,
        conditions: Vec<Result<PolicyDecision, String>>,
        binding_calls: AtomicUsize,
    }

    impl RemotePolicy for ScriptedPolicy {
        fn bindings(&self, principal: &Principal) -> Result<Vec<Binding>, String> {
            self.binding_calls.fetch_add(1, Ordering::AcqRel);
            if self.bindings_error.load(Ordering::Acquire) {
                return Err("scripted bindings failure".to_owned());
            }
            Ok((self.bindings)(principal))
        }

        fn condition(
            &self,
            index: usize,
            _request: &ConditionRequest<'_>,
        ) -> Result<PolicyDecision, String> {
            self.conditions[index].clone()
        }
    }

    fn role(name: &str, resource: &str, actions: &[&str]) -> Role {
        Role {
            name: name.to_owned(),
            resource: resource.to_owned(),
            actions: actions.iter().map(|a| (*a).to_owned()).collect(),
        }
    }

    fn binding(resource: Resource, actions: &[&str]) -> Binding {
        Binding {
            role: role("r", &resource.kind, actions),
            resource,
            condition: None,
        }
    }

    fn scripted(
        bindings: BindingsScript,
        conditions: Vec<Result<PolicyDecision, String>>,
    ) -> ScriptedPolicy {
        ScriptedPolicy {
            bindings,
            bindings_error: std::sync::atomic::AtomicBool::new(false),
            conditions,
            binding_calls: AtomicUsize::new(0),
        }
    }

    fn request<'a>(
        principal: &'a Principal,
        action: &'a str,
        resources: &'a [Resource],
    ) -> PolicyRequest<'a> {
        PolicyRequest {
            principal,
            action,
            resources,
            args: None,
        }
    }

    #[test]
    fn owner_and_follow_always_allow() {
        let access = RemoteAccess::new();
        let resources = [Resource::scoped("session", "s1")];
        assert!(
            access
                .decide(&request(&Principal::owner(), "session/list", &resources))
                .is_allow()
        );
        let other = Principal::other("guest", "g1");
        assert!(
            access
                .decide(&request(&other, FOLLOW_ACTION, &resources))
                .is_allow()
        );
    }

    #[test]
    fn no_policy_is_no_allow() {
        let access = RemoteAccess::new();
        let other = Principal::other("guest", "g1");
        let resources = [Resource::scoped("session", "s1")];
        assert_eq!(
            access.decide(&request(&other, "session/list", &resources)),
            PolicyDecision::no_allow()
        );
    }

    #[test]
    fn every_resource_must_be_allowed() {
        let access = RemoteAccess::new();
        let other = Principal::other("guest", "g1");
        access
            .register_policy(
                "guest",
                Box::new(scripted(
                    Box::new(|_| {
                        vec![binding(
                            Resource::scoped("session", "s1"),
                            &["session/list"],
                        )]
                    }),
                    Vec::new(),
                )),
            )
            .expect("register");
        let s1 = Resource::scoped("session", "s1");
        let s2 = Resource::scoped("session", "s2");
        assert!(
            access
                .decide(&request(&other, "session/list", std::slice::from_ref(&s1)))
                .is_allow()
        );
        assert!(
            !access
                .decide(&request(&other, "session/list", &[s1, s2]))
                .is_allow()
        );
    }

    #[test]
    fn second_registration_is_refused_and_keeps_the_first() {
        let access = RemoteAccess::new();
        access
            .register_policy(
                "guest",
                Box::new(scripted(
                    Box::new(|_| vec![binding(Resource::global(), &["session/list"])]),
                    Vec::new(),
                )),
            )
            .expect("first");
        assert!(
            access
                .register_policy(
                    "guest",
                    Box::new(scripted(Box::new(|_| Vec::new()), Vec::new())),
                )
                .is_err()
        );
        let other = Principal::other("guest", "g1");
        assert!(
            access
                .decide(&request(&other, "session/list", &[Resource::global()]))
                .is_allow()
        );
    }

    #[test]
    fn bindings_recompute_per_decision_and_once_per_decision() {
        let access = RemoteAccess::new();
        let other = Principal::other("guest", "g1");
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_policy = Arc::clone(&calls);
        access
            .register_policy(
                "guest",
                Box::new(scripted(
                    Box::new(move |_| {
                        if calls_for_policy.fetch_add(1, Ordering::AcqRel) == 0 {
                            Vec::new()
                        } else {
                            vec![binding(Resource::global(), &["session/list"])]
                        }
                    }),
                    Vec::new(),
                )),
            )
            .expect("register");
        let one = [Resource::global()];
        assert!(
            !access
                .decide(&request(&other, "session/list", &one))
                .is_allow()
        );
        assert!(
            access
                .decide(&request(&other, "session/list", &one))
                .is_allow()
        );
        // One decision = one bindings() call; two decisions = two calls.
        assert_eq!(calls.load(Ordering::Acquire), 2);
    }

    #[test]
    fn a_condition_refusal_names_its_reason() {
        let access = RemoteAccess::new();
        let other = Principal::other("guest", "g1");
        access
            .register_policy(
                "guest",
                Box::new(scripted(
                    Box::new(|_| {
                        vec![Binding {
                            role: role("r", "session", &["session/list"]),
                            resource: Resource::scoped("session", "s1"),
                            condition: Some(0),
                        }]
                    }),
                    vec![Ok(PolicyDecision::deny("too-old"))],
                )),
            )
            .expect("register");
        assert_eq!(
            access.decide(&request(
                &other,
                "session/list",
                &[Resource::scoped("session", "s1")]
            )),
            PolicyDecision::deny("too-old")
        );
    }

    #[test]
    fn a_throwing_condition_is_policy_failed_and_reported_once_until_invalidate() {
        let access = RemoteAccess::new();
        let sink = Arc::new(RecordingDiagnostics::default());
        access.set_diagnostics(Arc::clone(&sink) as Arc<dyn Diagnostics>);
        let other = Principal::other("guest", "g1");
        access
            .register_policy(
                "guest",
                Box::new(scripted(
                    Box::new(|_| {
                        vec![Binding {
                            role: role("r", "session", &["session/list"]),
                            resource: Resource::global(),
                            condition: Some(0),
                        }]
                    }),
                    vec![Err("boom".to_owned())],
                )),
            )
            .expect("register");
        let one = [Resource::global()];
        for _ in 0..3 {
            assert_eq!(
                access.decide(&request(&other, "session/list", &one)),
                PolicyDecision::policy_failed()
            );
        }
        assert_eq!(
            sink.lines
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .len(),
            1,
            "only the first failure is reported"
        );
        access.invalidate(None);
        assert_eq!(
            access.decide(&request(&other, "session/list", &one)),
            PolicyDecision::policy_failed()
        );
        assert_eq!(
            sink.lines
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .len(),
            2,
            "invalidate re-arms the report"
        );
    }

    #[test]
    fn a_throwing_bindings_is_policy_failed() {
        let access = RemoteAccess::new();
        let other = Principal::other("guest", "g1");
        let policy = scripted(Box::new(|_| Vec::new()), Vec::new());
        policy.bindings_error.store(true, Ordering::Release);
        access
            .register_policy("guest", Box::new(policy))
            .expect("register");
        assert_eq!(
            access.decide(&request(&other, "session/list", &[Resource::global()])),
            PolicyDecision::policy_failed()
        );
    }

    #[test]
    fn snapshot_shapes_and_event_actions_stay_out() {
        let access = RemoteAccess::new();
        let other = Principal::other("guest", "g1");
        access
            .register_policy(
                "guest",
                Box::new(scripted(
                    Box::new(|_| {
                        vec![
                            binding(
                                Resource::scoped("session", "s1"),
                                &["session/list", "event:session/changed"],
                            ),
                            binding(Resource::scoped("session", "s2"), &["event:only"]),
                        ]
                    }),
                    Vec::new(),
                )),
            )
            .expect("register");
        assert_eq!(
            access.snapshot_for(&Principal::owner()),
            SnapshotFrame::Baseline {
                owner: true,
                grants: Vec::new()
            }
        );
        let SnapshotFrame::Baseline { owner, grants } = access.snapshot_for(&other) else {
            panic!("non-owner baseline");
        };
        assert!(!owner);
        assert_eq!(grants.len(), 1, "s2 has only an event action, so no grant");
        assert_eq!(grants[0].resource, Resource::scoped("session", "s1"));
        assert_eq!(grants[0].actions, vec!["session/list".to_owned()]);
    }

    #[test]
    fn global_authorization_does_not_extend_to_scoped_resources() {
        let access = RemoteAccess::new();
        let other = Principal::other("guest", "g1");
        access
            .register_policy(
                "guest",
                Box::new(scripted(
                    Box::new(|_| vec![binding(Resource::global(), &["a"])]),
                    Vec::new(),
                )),
            )
            .expect("register");
        assert!(
            access
                .decide(&request(&other, "a", &[Resource::global()]))
                .is_allow()
        );
        assert!(
            !access
                .decide(&request(&other, "a", &[Resource::scoped("session", "s1")]))
                .is_allow()
        );
    }

    #[test]
    fn follow_open_registers_and_close_removes() {
        let access = RemoteAccess::new();
        let other = Principal::other("guest", "g1");
        let opened = access.follow_open(&other, Arc::new(|| true), Arc::new(|| {}));
        assert!(matches!(
            opened,
            SnapshotFrame::Baseline { owner: false, .. }
        ));
        assert_eq!(access.follower_alive(&other), Some(true));
        access.follow_close(&other);
        assert_eq!(access.follower_alive(&other), None);
    }

    #[test]
    fn follow_recomputes_only_after_invalidate() {
        // A live count of invalidate() wakes; the generation emits nothing
        // until invalidate() fires.
        let access = RemoteAccess::new();
        let other = Principal::other("guest", "g1");
        let wakes = Arc::new(AtomicUsize::new(0));
        let wakes_for_follow = Arc::clone(&wakes);
        let opened = access.follow_open(
            &other,
            Arc::new(|| true),
            Arc::new(move || {
                wakes_for_follow.fetch_add(1, Ordering::AcqRel);
            }),
        );
        assert!(matches!(
            opened,
            SnapshotFrame::Baseline { owner: false, .. }
        ));
        assert_eq!(
            wakes.load(Ordering::Acquire),
            0,
            "no wake before invalidate"
        );
        access.invalidate(None);
        assert!(
            wakes.load(Ordering::Acquire) >= 1,
            "invalidate wakes the follow"
        );
        // A whole-principal invalidate also clears the reported set (a second
        // policy failure reports again).
        access.follow_close(&other);
        assert_eq!(access.follower_alive(&other), None);
    }

    #[test]
    fn follow_delta_reports_upserts_and_removes() {
        let s1 = Resource::scoped("session", "s1");
        let s2 = Resource::scoped("session", "s2");
        let previous = vec![Grant {
            resource: s1.clone(),
            actions: vec!["session/list".to_owned()],
        }];
        let next = vec![Grant {
            resource: s2.clone(),
            actions: vec!["session/read".to_owned()],
        }];
        let frames = RemoteAccess::follow_delta(&previous, &next);
        assert_eq!(frames.len(), 2);
        assert!(matches!(&frames[0], SnapshotFrame::Upsert { grant } if grant.resource == s2));
        assert!(matches!(&frames[1], SnapshotFrame::Remove { resource } if *resource == s1));
    }
}
