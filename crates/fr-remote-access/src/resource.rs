// Rust guideline compliant 2026-11-23
//! Resource vocabulary for the access mechanism (appendix v3 §7).
//!
//! The shapes and the three-priority resolution live in [`fr_wire::access`] so
//! the gateway (which resolves) and this mechanism (which judges) share one
//! definition; this module re-exports them under the names the mechanism's
//! policy code reads.

pub use fr_wire::access::{
    Resource, ResourceResolution, ResourceSource, default_field_source, resolve_call_resources,
    resolve_event_resources,
};
