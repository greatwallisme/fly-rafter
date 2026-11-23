// Rust guideline compliant 2026-11-23
//! M5 Web remote-access policy mechanism (appendix v3 §7/§9.1).
//!
//! The mechanism surface the gateway asks before dispatching a non-owner call
//! or forwarding an event to a non-owner Peer, plus the per-Peer access
//! snapshot the client reads from the index and `remoteAccess/follow`.
//!
//! M5 ships the mechanism only: business policies (liveshare-class) are ruled
//! separately, and the W1-c contract proves `decide` / snapshot / follow with
//! test strategies. The port is a function-level transcription of dsh
//! `packages/api/remote-access/src/index.ts`: one policy per principal kind,
//! `bindings()` recomputed once per decision (never cached across decisions,
//! never twice inside one), a thrown policy contained as `policy-failed` and
//! reported once until `invalidate()`, the three resource-resolution
//! priorities, and the baseline + upsert/remove follow stream.

pub mod plugin_shell;
pub mod policy;
pub mod resource;
pub mod snapshot;

pub use policy::{
    Binding, ConditionRequest, Diagnostics, FOLLOW_ACTION, Grant, PolicyDecision, PolicyRequest,
    Principal, REASON_NO_ALLOW, REASON_POLICY_FAILED, RemoteAccess, RemotePolicy, Role,
    SnapshotFrame,
};
pub use resource::{
    Resource, ResourceResolution, ResourceSource, default_field_source, resolve_call_resources,
    resolve_event_resources,
};
pub use snapshot::{SNAPSHOT_KEY, owner_baseline_row};
