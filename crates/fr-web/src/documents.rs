// Rust guideline compliant 2026-11-23
//! The wire documents the listener and its endpoint owners exchange
//! (appendix v3 §3 handler face, §4.4 body-mode).
//!
//! The shapes live in `fr-wire` (`fr_wire::web`): a domain crate must not depend
//! on the entry crate, so the carrier and a route handler share one definition.
//! This module re-exports them so the listener keeps a single
//! `crate::documents` import path.

pub use fr_wire::web::{BodyFrame, BodyFrameReply, RouteReply, RouteRequest};
