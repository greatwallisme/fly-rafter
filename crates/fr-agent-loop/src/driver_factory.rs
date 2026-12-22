// Rust guideline compliant 2026-11-04
//! The production driver assembly (the dsh `agents.create`/`resume`
//! factory legs over the wire face, agent-loop/index.ts:750-935).
//!
//! The lifecycle arms in [`crate::plugin_shell`] parse the wire payload,
//! drive the persistence face, and then land here: one production
//! [`DriverDeps`] over the activation's outbound seam, one restored
//! [`LoopDriver`], and one spawned driver thread — the thread the
//! `teardown` join half waits on.

use crate::driver::{DriverDeps, LoopDriver};
use crate::llm_client::LlmClient;
use crate::outbound::Outbound;
use crate::prompt_client::{InstructionsClient, SystemPromptClient};
use crate::session_reads::SessionReadsClient;
use crate::skill_client::SkillsClient;
use crate::tools_client::ToolsClient;
use fr_wire::ids::MessageId;

/// The parallel-tool-call cap when no configuration channel narrows it
/// (the dsh loop config default, agent-loop/src/constants.ts:6).
pub const DEFAULT_MAX_PARALLEL_TOOL_CALLS: usize = 10;

/// Validates the wire `agentOptions.maxTokens` cap (the dsh
/// `assertAgentOptions`, agent-loop/index.ts:202-207; the refusal text
/// is verbatim).
///
/// # Errors
///
/// Refuses zero and any value past the safe-integer ceiling.
pub fn validated_max_tokens(max_tokens: Option<u64>) -> Result<Option<u64>, String> {
    match max_tokens {
        None => Ok(None),
        Some(value) if value > 0 && value <= fr_wire::ids::SAFE_INTEGER_MAX => Ok(Some(value)),
        Some(_) => Err("agent maxTokens must be a positive safe integer".to_owned()),
    }
}

/// Assembles one session's production [`DriverDeps`] over the
/// activation's outbound seam.
///
/// The consumed services are the artifact's declared injects:
/// `'session-persistence'` (reads), `'system-prompt'` (prompt plus the
/// workspace-instructions compose leg — the dsh mounts
/// `agent-instructions` unconditionally), `'llm'`, and `'tools'`. The
/// `'skills'` pre-step bridge rides the provider's D31 grant (tools-builtin
/// grants `agent` the `skills` face; the descriptor inject list stays
/// unchanged to keep the declaration graph acyclic). The parallel cap is
/// the baked dsh default (the dylib descriptor is static, so no runtime
/// configuration channel exists).
#[must_use]
pub fn production_deps(outbound: Outbound, session_id: &str, cwd: &str) -> DriverDeps {
    DriverDeps {
        reads: Box::new(SessionReadsClient::new(outbound, session_id)),
        prompt: Box::new(SystemPromptClient::new(outbound, session_id)),
        llm: Box::new(LlmClient::new(outbound)),
        tools: Box::new(ToolsClient::new(outbound, session_id)),
        instructions: Some(Box::new(InstructionsClient::new(outbound, session_id, cwd))),
        // The skills transform rides the provider's grant (tools-builtin
        // grants `agent` the `skills` face); the descriptor inject list
        // stays unchanged, so the declaration graph has no cycle.
        skills: Some(Box::new(SkillsClient::new(outbound))),
        // The wall clock for stream chunk timestamps (the fr-session
        // shell's millisecond judgment).
        clock: Box::new(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| {
                    i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
                })
        }),
        // Stable identity for created messages (the dsh `randomUUID`).
        next_id: Box::new(|| MessageId::new(uuid::Uuid::new_v4().to_string())),
        max_parallel_tool_calls: Box::new(|| DEFAULT_MAX_PARALLEL_TOOL_CALLS),
        // The Q102′A interjection mirror: fire-and-forget, keyed by
        // `agent` (the guard consumers' reset-chain key). An emit
        // refusal is contained — the notification face never blocks
        // (decision 46) and a missed reset only risks an early
        // reminder, never a lost message.
        emit_user_admitted: Box::new(move |agent: &str| {
            let payload = serde_json::json!({ "agent": agent });
            if let Ok(body) = serde_json::to_vec(&payload) {
                let _ = outbound.emit(fr_wire::services::events::EVENT_USER_ADMITTED, &body);
            }
        }),
    }
}

/// One-shot readiness latch for the detached preset-mount thread.
///
/// The driver thread waits on it before its first turn so the session's
/// tool restriction is in place before the first LLM request (a mount racing
/// the first request otherwise emits a tool-removal `developer/message` on
/// the second step).
#[derive(Debug, Default)]
pub struct MountReady {
    done: std::sync::Mutex<bool>,
    ready: std::sync::Condvar,
}

impl MountReady {
    /// Creates one unsignalled latch.
    #[must_use]
    pub fn new() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self::default())
    }

    /// Marks the mount complete and wakes the waiting driver.
    pub fn signal(&self) {
        let mut done = self
            .done
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *done = true;
        drop(done);
        self.ready.notify_all();
    }

    /// Waits up to `timeout` for the mount to complete; returns whether it
    /// signalled in time.
    #[must_use]
    pub fn wait(&self, timeout: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        let mut done = self
            .done
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while !*done {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let (next, _timeout) = self
                .ready
                .wait_timeout(done, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            done = next;
        }
        drop(done);
        true
    }
}

/// Signals the mount latch on every exit path of the detached mount thread.
#[derive(Debug)]
pub struct MountReadyGuard(pub std::sync::Arc<MountReady>);

impl Drop for MountReadyGuard {
    fn drop(&mut self) {
        self.0.signal();
    }
}

/// Spawns the session's driver thread running [`LoopDriver::run`].
///
/// The handle lands in the shell's driver registry so the `teardown`
/// broadcast-and-join half observes it (the v3 thread discipline: every
/// plugin-owned thread joins before `teardown` returns). When `start_gate`
/// is given, the thread parks on it until the caller releases the gate
/// after the `agent/created` dispatch settles (the `SessionStart` staging
/// window), so a pre-attached inbox command cannot run a pre-step first.
/// When `mount_gate` is given, the driver then waits for the detached
/// preset mount to finish before its first turn (bounded so a mount stall
/// cannot wedge the session forever).
///
/// # Errors
///
/// Returns the spawn refusal (thread name or resource exhaustion).
pub fn spawn_driver(
    session_id: &str,
    driver: LoopDriver,
    start_gate: Option<std::sync::Arc<std::sync::Barrier>>,
    mount_gate: Option<std::sync::Arc<MountReady>>,
) -> Result<std::thread::JoinHandle<()>, String> {
    let session_name = session_id.to_owned();
    std::thread::Builder::new()
        .name(format!("fr-agent-loop:{session_id}"))
        .spawn(move || {
            let mut driver = driver;
            if let Some(gate) = start_gate {
                let _ = gate.wait();
            }
            if let Some(gate) = mount_gate
                && !gate.wait(std::time::Duration::from_secs(10))
            {
                eprintln!(
                    "fr: agent-loop: session \"{session_name}\" preset mount gate timed out; starting driver"
                );
            }
            driver.run();
        })
        .map_err(|error| format!("driver thread spawn failed: {error}"))
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_MAX_PARALLEL_TOOL_CALLS, production_deps, validated_max_tokens};
    use crate::outbound::Outbound;
    use dougong_abi::{HostExports, STATUS_FAILED, STATUS_OK};
    use std::ffi::c_void;

    unsafe extern "C" fn failed_require(
        _host: *mut c_void,
        _service: *const u8,
        _service_len: usize,
        _method: u32,
        _in_data: *const u8,
        _in_len: usize,
        _out: *mut u8,
        _cap: usize,
        _out_len: *mut usize,
    ) -> i32 {
        STATUS_FAILED
    }

    unsafe extern "C" fn quiet_emit(
        _host: *mut c_void,
        _event: *const u8,
        _event_len: usize,
        _payload: *const u8,
        _payload_len: usize,
    ) -> i32 {
        STATUS_OK
    }

    /// The production driver carries the skills pre-step: the provider's
    /// grant is the capability source, so the field must be `Some`.
    #[test]
    fn production_driver_carries_the_skills_pre_step() {
        let outbound = Outbound::new(HostExports {
            host_handle: std::ptr::null_mut(),
            require: failed_require,
            emit: quiet_emit,
            grant: crate::outbound::quiet_grant,
            dispatch: crate::outbound::noop_dispatch,
            realm_spawn: fr_wire::vtable::realm_stubs::spawn,
            realm_retire: fr_wire::vtable::realm_stubs::retire,
            realm_require: fr_wire::vtable::realm_stubs::require,
            ..fr_wire::vtable::inert_host_exports()
        });
        let deps = production_deps(outbound, "session", "/tmp");
        assert!(deps.skills.is_some());
    }

    #[test]
    fn the_parallel_cap_carries_the_dsh_default() {
        assert_eq!(DEFAULT_MAX_PARALLEL_TOOL_CALLS, 10);
    }

    #[test]
    fn the_max_tokens_cap_follows_the_dsh_refusals() {
        assert_eq!(validated_max_tokens(None), Ok(None));
        assert_eq!(validated_max_tokens(Some(1)), Ok(Some(1)));
        assert_eq!(
            validated_max_tokens(Some(fr_wire::ids::SAFE_INTEGER_MAX)),
            Ok(Some(fr_wire::ids::SAFE_INTEGER_MAX))
        );
        let error = validated_max_tokens(Some(0)).expect_err("zero refuses");
        assert_eq!(error, "agent maxTokens must be a positive safe integer");
        let error = validated_max_tokens(Some(fr_wire::ids::SAFE_INTEGER_MAX + 1))
            .expect_err("unsafe integer refuses");
        assert_eq!(error, "agent maxTokens must be a positive safe integer");
    }
}
