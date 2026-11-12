//! The `session-projections` activation crate (decision 51): the
//! projection registry split out of fr-session so fold calls never
//! originate from the persistence activation's held lane lock (the
//! ring-family termination). Behavior is unchanged from the
//! shared-artifact era; the cold-read leg routes through the
//! `session-persistence` read face.

pub mod plugin_shell;

#[forbid(unsafe_code)]
pub mod projections;
