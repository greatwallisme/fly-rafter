// Rust guideline compliant 2026-11-26
//! M5 schedule service plugin (appendix v3 §8.5/§9.1): the durable
//! reminder domain migrated from `fr-tools-builtin` as its own plugin
//! (the 2026-11-26 W4 ruling: `fr-schedule` is the migrated standalone
//! plugin; the four `schedule_*` tools forward over the wire).
//!
//! Module-for-module the dsh `@deepseek-ai/dsh-schedule` package:
//! `domain.rs` (records/grammar), `occurrences.rs` (views, delivery
//! history, framing), `service.rs` (the `Schedules` management service
//! over the `ScheduleSeams`), and `runtime.rs` (the delivery timer
//! thread). The plugin shell (`plugin_shell.rs`) carries the C-ABI
//! surface: the two-phase storage open, the six method selectors
//! (describe + the five `@Remote` faces), and the runtime lifecycle.

pub mod delivery;
pub mod domain;
pub mod occurrences;
pub mod plugin_shell;
pub mod record_decode;
pub mod rrule;
mod rrule_eval;
pub mod runtime;
pub mod schedule_task;
pub mod service;
pub mod timing;
mod zone_aliases;

pub use service::{ScheduleSeams, ScheduleTask, Schedules};

#[cfg(test)]
mod rrule_tests;
#[cfg(test)]
mod tests;
