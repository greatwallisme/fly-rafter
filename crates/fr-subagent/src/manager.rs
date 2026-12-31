// Rust guideline compliant 2026-11-06
//! The consumed seams' contract and the continuation manager.
//!
//! The dsh opportunistic `ctx.get` faces are made explicit for the fr
//! wire: every cross-plugin dependency the continuation manager
//! touches, behind one trait so the domain tests script fakes (the
//! fr-tools-builtin `Seams` judgment). All shapes travel as
//! `serde_json::Value`; the wire DTOs stay single-sourced at the
//! provider crates and this trait speaks the already-encoded documents.

mod types;
use types::{Activation, PENDING_SETTLEMENTS_CAP, Resource};
pub use types::{
    ActivationPool, Capabilities, Capacity, ChildCreate, ChildRoute, Config, ConfiguredDepth,
    Delivery, DeliveryMode, ExternalRun, InterruptAuthority, MemberNames, Observation, Provider,
    ProviderKind, Seams, SeedFn, StartFn, StartReceipt, StartRequest, child_meta,
    epoch_stop_reason, resolve_child_route,
};
mod archive;
mod manager_impl;
#[cfg(test)]
pub(crate) use manager_impl::CATALOG_CACHE_CAP;
use manager_impl::DeliveryInFlight;
pub use manager_impl::Manager;
mod provider;
use provider::{current_provider, is_terminal};
mod selection;
mod start;
