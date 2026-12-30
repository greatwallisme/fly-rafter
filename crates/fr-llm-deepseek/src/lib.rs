//! Fly Rafter `DeepSeek` provider (PRD 13.2): the `fr-llm-deepseek` artifact.
//!
//! Behavior and protocol parity with dsh `llm-deepseek` (Anthropic Messages
//! wire protocol): wire request types, request serialization, SSE frame
//! parsing with heartbeat-comment pulses, event translation, replay state,
//! connection option resolution, and `x-api-key` credentials. The cdylib
//! face is the plugin shell; the rlib face is the behavior library that a
//! future network slice wires to real HTTP transport.

/// The `Number.isSafeInteger` ceiling as `f64` (exactly representable).
///
/// One definition for every provider-count admission in this crate (the
/// response translation and the upload index both bound integers here).
#[expect(
    clippy::cast_precision_loss,
    reason = "2^53-1 is exactly representable in f64"
)]
pub(crate) const SAFE_INTEGER_MAX_F64: f64 = fr_wire::ids::SAFE_INTEGER_MAX as f64;

pub mod adapter;
pub mod auth;
pub mod codes;
pub mod config;
pub mod defaults;
pub mod discovery;
pub mod file_id;
pub mod file_store;
pub mod files_api;
pub mod image_tokens;
pub mod images;
pub mod listed_catalog;
pub mod listing;
pub mod listing_cache;
#[cfg(test)]
mod listing_tests;
pub mod messages_api;
pub mod model_info;
pub mod models;
pub mod plugin_shell;
pub mod replay;
pub mod request_extensions;
pub mod request_files;
pub mod request_pricing;
pub mod serialize;
pub mod sse;
pub mod translate;
pub mod transport;
pub mod types;
pub mod upload_index;
pub mod wire_types;
