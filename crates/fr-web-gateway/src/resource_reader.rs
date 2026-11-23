// Rust guideline compliant 2026-11-23
//! The resource-reader reference and the shared resource-source vocabulary.
//!
//! A reader is a `{service, method}` endpoint the gateway `require`s over the
//! dynamic channel; it answers `{resources: [id...]}`. The source types live in
//! [`fr_wire::access`] so the gateway (which resolves) and the access mechanism
//! (which judges) share one definition.

pub use fr_wire::access::{Resource, ResourceSource};

/// One resource reader named by a `{service, method}` endpoint.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReaderRef {
    /// The providing service name.
    pub service: String,
    /// The method selector on that service.
    pub method: u32,
}
