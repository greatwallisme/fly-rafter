// Rust guideline compliant 2026-12-31
//! The `session-auto-resume` plugin (dsh
//! `@deepseek-ai/dsh-session-auto-resume` Host half 1:1): it marks every
//! ordinary Session whose Turn is running, restores and continues the
//! Sessions a Host restart interrupted (asking first after an unsettled run),
//! and reports progress to the Web recovery card.

mod domain;
mod driver;
mod export;
mod outbound;
mod plugin_shell;

#[cfg(test)]
mod domain_tests;

#[cfg(test)]
mod driver_tests;
