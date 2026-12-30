// Rust guideline compliant 2026-12-30
//! The built-in in-process providers (spawn/fork) and the 0.4 fork point.

use std::sync::Arc;

use std::io::Write;

use super::{Outbound, Seams, Value};
use crate::manager::{Capabilities, Manager, Provider, ProviderKind};

/// The spawn provider's detached contribution: a fresh child starts
/// with no seed (dsh `subagent-spawn-in-process`).
#[expect(
    clippy::unnecessary_wraps,
    reason = "the SeedFn contract returns Result<Option<Vec<Value>>>; a fresh \
              child has no failure mode, but the signature must match the \
              shared seed-function type"
)]
pub(super) fn spawn_seed(
    _seams: &dyn Seams,
    _parent_id: &str,
    _cwd: &str,
) -> Result<Option<Vec<Value>>, crate::domain::SubagentError> {
    Ok(None)
}

/// The local fork's inherited event prefix (dsh `forkPoint`): every
/// event recorded at delegation except the step in progress (an open turn
/// whose last step boundary is a `step/start` after the turn's start).
#[must_use]
pub fn fork_point(events: &[Value]) -> Option<Vec<Value>> {
    let mut open_turn_start: Option<u64> = None;
    let mut last_step: Option<(bool, u64)> = None;
    for (index, event) in events.iter().enumerate() {
        let seq = event
            .get("seq")
            .and_then(Value::as_u64)
            .unwrap_or_else(|| u64::try_from(index).unwrap_or(0));
        match event.get("type").and_then(Value::as_str) {
            Some("turn/start") => {
                open_turn_start = Some(seq);
                last_step = None;
            }
            Some("turn/end") => {
                open_turn_start = None;
                last_step = None;
            }
            Some("step/start") => last_step = Some((true, seq)),
            Some("step/end") => last_step = Some((false, seq)),
            _ => {}
        }
    }
    let end_seq = match (open_turn_start, last_step) {
        (Some(turn_start), Some((true, step_seq))) if step_seq > turn_start => Some(step_seq),
        _ => None,
    };
    let end_index = end_seq.map_or(events.len(), |seq| {
        events
            .iter()
            .position(|event| event.get("seq").and_then(Value::as_u64) == Some(seq))
            .unwrap_or(events.len())
    });
    if end_index == 0 {
        None
    } else {
        Some(events[..end_index].to_vec())
    }
}

/// The fork provider's detached contribution: the parent's event prefix
/// at the 0.4 fork point (dsh `subagent-fork-in-process`).
pub(super) fn fork_seed(
    seams: &dyn Seams,
    parent_id: &str,
    _cwd: &str,
) -> Result<Option<Vec<Value>>, crate::domain::SubagentError> {
    let observation = seams
        .observe(parent_id)
        .map_err(|detail| crate::domain::SubagentError::new("PARENT_UNAVAILABLE", detail))?;
    Ok(fork_point(&observation.events))
}

/// Registers the two in-process providers (dsh base bundle's
/// `providerName` rows).
pub(super) fn register_builtin_providers(manager: &Manager) -> Result<(), String> {
    let spawn_seed: crate::manager::SeedFn = Arc::new(spawn_seed);
    let fork_seed: crate::manager::SeedFn = Arc::new(fork_seed);
    let providers = [
        Provider {
            name: "spawn".to_owned(),
            capabilities: Capabilities {
                agent_options: true,
                agent_preset: true,
                output_schema: true,
                depth_limit: true,
            },
            inherits_parent_context: false,
            kind: ProviderKind::Local { seed: spawn_seed },
        },
        Provider {
            name: "fork".to_owned(),
            capabilities: Capabilities {
                agent_options: true,
                agent_preset: false,
                output_schema: true,
                depth_limit: true,
            },
            inherits_parent_context: true,
            kind: ProviderKind::Local { seed: fork_seed },
        },
    ];
    for provider in providers {
        manager
            .register_provider(provider)
            .map_err(|error| format!("{}: {}", error.code, error.message))?;
    }
    Ok(())
}

/// One provider-face round trip: encode the body, require the service,
/// and decode the JSON reply (the external provider registration's
/// start/stop carrier).
pub(super) fn require_json(
    outbound: Outbound,
    service: &str,
    method: u32,
    body: &Value,
) -> Result<Value, String> {
    let bytes = serde_json::to_vec(body)
        .map_err(|error| format!("provider payload encode failed: {error}"))?;
    let reply = outbound
        .require(service, method, &bytes)
        .map_err(|(status, detail)| {
            format!("require {service}.{method} failed with host status {status}: {detail}")
        })?;
    serde_json::from_slice(&reply).map_err(|error| format!("provider reply decode failed: {error}"))
}

/// The plugin's diagnostic sink (one stderr line: activation failures
/// and refused reads the model must not silently mis-read).
pub(super) fn report_diagnostic(message: &str) {
    let _ = writeln!(std::io::stderr(), "fr: subagent: {message}");
}
