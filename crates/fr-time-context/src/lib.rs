// Rust guideline compliant 2026-11-26
//! The request-clock context plugin (dsh `@deepseek-ai/dsh-time-context`
//! 1:1).
//!
//! Eligible steps gain one durable, source-attributed reading: the time the
//! request was prepared, the browser zone the open turn carries, and the
//! elapsed time since the preceding model-visible message (step one) or the
//! preceding reading in the same turn (later steps). Readings default to a
//! ten-minute minimum interval; `refresh-interval-ms: 0` injects at every
//! eligible step.
//!
//! Split (the `fr-working-directory` precedent): [`timestamp`] holds the
//! `Intl.DateTimeFormat` assembly, [`request_zone`] the browser-zone policy
//! derivation, [`domain`] the duration/reading/interval functions, and
//! [`projection`] the `timeContext` fold. [`plugin_shell`] is the only
//! `dougong-abi` consumer; the service-face vocabulary lives in
//! `fr_wire::services::time_context` (the cross-plugin contract file) so a
//! consumer never links this plugin's rlib.

pub mod client_zone;
pub mod domain;
pub mod outbound;
pub mod plugin_shell;
pub mod projection;
pub mod request_zone;
pub mod timestamp;
pub mod zone_aliases;

// The dylib export table lives in its own module (the 18b CGU
// co-location finding): the version script promotes the export symbol to
// a GC root in every cdylib link, so its codegen unit must never share an
// object with generic monomorphizations a dependent crate's rlib link
// could pull.
mod export;
