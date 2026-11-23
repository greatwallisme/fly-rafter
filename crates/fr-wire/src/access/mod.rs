// Rust guideline compliant 2026-11-23
//! The remote-access wire vocabulary the gateway and the access mechanism both
//! speak (appendix v3 §7).
//!
//! These are shape definitions, not state: `fr-web-gateway` resolves a call's
//! resources and asks the `remoteAccess` service to decide them, so the two
//! crates must agree on `Resource`, `Principal`, the request/reply shapes, and
//! the snapshot frames. The mechanism itself (the policy registry) lives in the
//! `fr-remote-access` artifact; a second copy in the gateway would never see a
//! registered business policy, so the gateway must never own one.

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub mod resolve;

pub use resolve::{
    ResourceResolution, ResourceSource, default_field_source, resolve_call_resources,
    resolve_event_resources,
};

/// One principal: the owner (no identifier) or a non-owner kind + id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Principal {
    /// The page/browser owner (`{"kind":"owner"}`).
    Owner(OwnerPrincipal),
    /// A non-owner principal of one business kind (`{"kind","id"}`).
    Other(OtherPrincipal),
}

/// The owner wire shape (`{"kind":"owner"}`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerPrincipal {
    /// The literal tag.
    #[serde(rename = "kind")]
    pub tag: OwnerTag,
}

/// The owner tag value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OwnerTag {
    /// The owner literal.
    Owner,
}

/// The non-owner wire shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OtherPrincipal {
    /// The business principal kind.
    pub kind: String,
    /// The opaque principal id.
    pub id: String,
}

impl Principal {
    /// The owner principal.
    #[must_use]
    pub const fn owner() -> Self {
        Self::Owner(OwnerPrincipal {
            tag: OwnerTag::Owner,
        })
    }

    /// A non-owner principal.
    #[must_use]
    pub fn other(kind: &str, id: &str) -> Self {
        Self::Other(OtherPrincipal {
            kind: kind.to_owned(),
            id: id.to_owned(),
        })
    }

    /// Whether this principal is the owner.
    #[must_use]
    pub const fn is_owner(&self) -> bool {
        matches!(self, Self::Owner(_))
    }

    /// The business kind of a non-owner principal (the owner has none).
    #[must_use]
    pub fn kind(&self) -> Option<&str> {
        match self {
            Self::Owner(_) => None,
            Self::Other(other) => Some(&other.kind),
        }
    }

    /// A stable identity (used to match an invalidation to its follow streams).
    #[must_use]
    pub fn identity(&self) -> String {
        match self {
            Self::Owner(_) => "owner".to_owned(),
            Self::Other(other) => format!("{}\u{1f}{}", other.kind, other.id),
        }
    }
}

/// One resource: its kind and, for a scoped kind, its id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resource {
    /// The resource kind (`global`, `session`, `workspace`, …).
    pub kind: String,
    /// The resource id; absent for `global`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

impl Resource {
    /// The `global` resource (kind `global`, no id).
    #[must_use]
    pub fn global() -> Self {
        Self {
            kind: "global".to_owned(),
            id: None,
        }
    }

    /// One scoped resource.
    #[must_use]
    pub fn scoped(kind: &str, id: &str) -> Self {
        Self {
            kind: kind.to_owned(),
            id: Some(id.to_owned()),
        }
    }

    /// Whether two resources name the same kind and id.
    #[must_use]
    pub fn same_as(&self, other: &Self) -> bool {
        self.kind == other.kind && self.id == other.id
    }
}

/// One access decision (`{deny: false}`-style: an absent reason allows).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyDecision {
    /// The refusal reason; absent for allow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl PolicyDecision {
    /// An allow.
    #[must_use]
    pub const fn allow() -> Self {
        Self { reason: None }
    }

    /// A deny with one reason.
    #[must_use]
    pub fn deny(reason: impl Into<String>) -> Self {
        Self {
            reason: Some(reason.into()),
        }
    }

    /// Whether the decision allows.
    #[must_use]
    pub const fn is_allow(&self) -> bool {
        self.reason.is_none()
    }

    /// The `no-allow` deny (no policy / no binding).
    #[must_use]
    pub fn no_allow() -> Self {
        Self::deny("no-allow")
    }

    /// The `policy-failed` deny (a thrown bindings/condition/explain).
    #[must_use]
    pub fn policy_failed() -> Self {
        Self::deny("policy-failed")
    }
}

/// One `remoteAccess#decide` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecideRequest {
    /// The caller or recipient.
    pub principal: Principal,
    /// The action (`<ns>/<method>` or `event:<name>`).
    pub action: String,
    /// Every resource the action touches.
    pub resources: Vec<Resource>,
    /// The call's named arguments, absent for events and snapshots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Value>,
}

/// One resource grant in a snapshot frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    /// The resource.
    pub resource: Resource,
    /// The allowed actions, sorted.
    pub actions: Vec<String>,
}

/// One `remoteAccess/follow` / snapshot frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum SnapshotFrame {
    /// The opening frame of a generation.
    Baseline {
        /// Whether the generation belongs to the owner.
        owner: bool,
        /// The grants for a non-owner generation (empty for the owner).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        grants: Vec<Grant>,
    },
    /// One grant appeared or changed.
    Upsert {
        /// The grant.
        grant: Grant,
    },
    /// One resource's grant disappeared.
    Remove {
        /// The resource.
        resource: Resource,
    },
}

#[cfg(test)]
mod tests {
    use super::{DecideRequest, Grant, PolicyDecision, Principal, Resource, SnapshotFrame};
    use serde_json::json;

    #[test]
    fn principal_is_owner_or_kind_id() {
        assert!(Principal::owner().is_owner());
        assert_eq!(Principal::owner().kind(), None);
        let other = Principal::other("guest", "g1");
        assert!(!other.is_owner());
        assert_eq!(other.kind(), Some("guest"));
        assert_eq!(
            serde_json::to_value(Principal::owner()).expect("owner JSON"),
            json!({"kind": "owner"})
        );
        assert_eq!(
            serde_json::to_value(Principal::other("guest", "g1")).expect("other JSON"),
            json!({"kind": "guest", "id": "g1"})
        );
    }

    #[test]
    fn resource_serializes_with_an_optional_id() {
        assert_eq!(
            serde_json::to_value(Resource::global()).expect("global"),
            json!({"kind": "global"})
        );
        assert_eq!(
            serde_json::to_value(Resource::scoped("session", "s1")).expect("scoped"),
            json!({"kind": "session", "id": "s1"})
        );
    }

    #[test]
    fn decision_round_trips() {
        assert!(PolicyDecision::allow().is_allow());
        assert_eq!(
            serde_json::to_value(PolicyDecision::deny("no-allow")).expect("deny"),
            json!({"reason": "no-allow"})
        );
        let allow: PolicyDecision = serde_json::from_value(json!({})).expect("allow");
        assert!(allow.is_allow());
    }

    #[test]
    fn decide_request_and_snapshot_frames_round_trip() {
        let request = DecideRequest {
            principal: Principal::other("guest", "g1"),
            action: "session/list".to_owned(),
            resources: vec![Resource::scoped("session", "s1")],
            args: None,
        };
        let text = serde_json::to_string(&request).expect("request");
        assert_eq!(
            serde_json::from_str::<DecideRequest>(&text).expect("decode"),
            request
        );

        let baseline = SnapshotFrame::Baseline {
            owner: false,
            grants: vec![Grant {
                resource: Resource::scoped("session", "s1"),
                actions: vec!["session/list".to_owned()],
            }],
        };
        let text = serde_json::to_string(&baseline).expect("baseline");
        assert_eq!(
            serde_json::from_str::<SnapshotFrame>(&text).expect("decode"),
            baseline
        );
        assert_eq!(
            serde_json::to_value(SnapshotFrame::Baseline {
                owner: true,
                grants: Vec::new()
            })
            .expect("owner baseline"),
            json!({"type": "baseline", "owner": true})
        );
    }
}
