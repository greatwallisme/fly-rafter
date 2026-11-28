// Rust guideline compliant 2026-11-28
//! The default model selection plugin (dsh
//! `packages/core/agent-default-model` 1:1; PRD decision 47-3A: an
//! independent plugin owning the selection every Agent entry point reads).
//!
//! The dsh service owns one value -- the `provider` / `model` /
//! `reasoningEffort` triple supplied by its configuration -- and every Agent
//! entry point reads it at creation time so an Agent created without a
//! session-specific selection still has a route. In fr the triple used to be
//! composed by the host out of the `llm-primary` row and baked into the entry
//! facts document, which is an invention (dsh has no such bake). This plugin
//! replaces it with the dsh shape: the row owns the value, the service reads
//! it, and the entries consume the service.
//!
//! Behavior split: the domain (config parsing and the selection projection)
//! lives in [`core`]; the service-face vocabulary lives in
//! `fr_wire::services::agent_default_model` (the cross-plugin contract file)
//! and [`wire`] re-exports it beside the artifact-local constants; the copied
//! vtable seam is unnecessary (the service serves reads only, never requires),
//! and [`plugin_shell`] is the only `dougong-abi` consumer.
//!
//! Kernel-family edge: `plugin_shell` is the only `dougong-abi` consumer and
//! carries the dylib export table (the fr-guard-timeout / fr-workflag layout);
//! the rest of the crate stays a plain rlib.

pub mod core;
pub mod plugin_shell;
pub mod wire;
