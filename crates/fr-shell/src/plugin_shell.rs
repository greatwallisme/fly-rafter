#![cfg_attr(
    not(feature = "plugin"),
    allow(
        dead_code,
        unused_imports,
        reason = "the DSO export shell is gated off for rlib consumers"
    )
)]
// Rust guideline compliant 2026-10-29
//! The dylib artifact shell: descriptor, activation wiring, and the
//! export table (the fr-sandbox judgment shape).
//!
//! The activation sequence declares the two durable job lifecycle event
//! types, then assembles the registry over the `'session-persistence'`
//! append face and the executors over the `'sandbox'` confinement seam
//! and the `'sandbox-policy'` default read; any refusal declines the
//! activation fail-closed (a half-wired shell seam must not exist).

use std::ffi::c_void;
use std::sync::Arc;

use dougong_abi::ABI_VERSION;
use dougong_abi::HostExports;
use dougong_abi::PluginExports;
use dougong_abi::STATUS_CAPACITY;
use dougong_abi::STATUS_FAILED;
use dougong_abi::STATUS_OK;
use dougong_abi::write_out;
use serde_json::Value;
use serde_json::json;

use crate::executors::{ExecutorConfigs, PolicyResolve, SandboxConfine};
use crate::jobs_local::LocalJobRegistry;
use crate::jobs_local::SessionLogAppend;
use crate::jobs_local::SettlementAnnounce;
use crate::jobs_types::JOB_REGISTERED_EVENT;
use crate::jobs_types::JOB_SETTLED_EVENT;
use crate::service::ShellService;
use crate::terminal_registry::TerminalRegistry;
use fr_sandbox::seam::{ConfinedArgv, SandboxExecutionPolicy, SandboxMode, SandboxPolicy};

/// The plugin name the host registers the artifact under.
pub const PLUGIN_NAME: &str = "fr-shell";

/// The static descriptor: four provided services over one export
/// table, three injected seams, no listeners. The former `agent` inject
/// was unused by the owner-liveness closure (the M1 closure answers
/// live unconditionally), so it was removed in the 2026-11-09 22h cycle
/// cut: it closed the agent-loop → skills → tools-builtin → shell →
/// agent declaration cycle once skills became a declared inject.
const DESCRIPTOR: &str = "{\"name\":\"fr-shell\",\"provide\":[\"shell\",\"subprocess\",\"jobs\
\",\"terminals\"],\"inject\":[\"session-persistence\",\"sandbox\",\"sandbox-policy\",\"tools\"\
],\"listen\":{\"session/disposed\":1}}";

/// The descriptor listen id for `session/disposed` (the per-owner PTY
/// cleanup edge).
pub const EV_SESSION_DISPOSED: u32 = 1;

/// One copied host vtable (the approval `HostLink` judgment shape).
#[derive(Clone, Copy)]
pub struct HostLink {
    host: HostExports,
}

impl std::fmt::Debug for HostLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostLink").finish_non_exhaustive()
    }
}

// SAFETY: the copied vtable's raw host handle is opaque to this plugin
// and the export-table contract serializes host calls per activation;
// the approval/session shell judgments carry the same declaration.
unsafe impl Send for HostLink {}
// SAFETY: see `Send` — every require goes through the same serialized
// host entry point.
unsafe impl Sync for HostLink {}

impl HostLink {
    /// Copies one vtable.
    #[must_use]
    pub(crate) const fn new(host: HostExports) -> Self {
        Self { host }
    }

    /// Performs one synchronous cross-plugin call (growable buffer
    /// protocol).
    pub(crate) fn require(
        &self,
        service: &str,
        method: u32,
        payload: &[u8],
    ) -> Result<Vec<u8>, String> {
        match self.require_status(service, method, payload) {
            Ok(reply) => Ok(reply),
            Err((status, buf)) => Err(format!(
                "require {service}.{method} failed with host status {status}: {}",
                String::from_utf8_lossy(&buf)
            )),
        }
    }

    /// Raw status-preserving call (structured error bodies for the remote
    /// subprocess bridge).
    pub(crate) fn require_status(
        &self,
        service: &str,
        method: u32,
        payload: &[u8],
    ) -> Result<Vec<u8>, (i32, Vec<u8>)> {
        let mut cap = fr_wire::outbound::INITIAL_REPLY_CAPACITY;
        loop {
            let mut buf = vec![0_u8; cap];
            let mut len = 0_usize;
            // SAFETY: buffers are caller-owned per the export-table
            // contract.
            let status = unsafe {
                (self.host.require)(
                    self.host.host_handle,
                    service.as_ptr(),
                    service.len(),
                    method,
                    payload.as_ptr(),
                    payload.len(),
                    buf.as_mut_ptr(),
                    buf.len(),
                    &raw mut len,
                )
            };
            if status == dougong_abi::STATUS_CAPACITY {
                if cap >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                    return Err((STATUS_FAILED, b"reply exceeds the size ceiling".to_vec()));
                }
                cap = cap.saturating_mul(2);
                continue;
            }
            buf.truncate(len);
            if status == STATUS_OK {
                return Ok(buf);
            }
            return Err((status, buf));
        }
    }

    /// Grants one committed target activation access to a provided
    /// service (the D31 registration primitive; no call, no buffer).
    pub(crate) fn grant(&self, target_service: &str, granted_service: &str) -> Result<(), String> {
        // SAFETY: the copied vtable is live until this activation's
        // `teardown` returns; both names are read-only byte strings for
        // the call.
        let status = unsafe {
            (self.host.grant)(
                self.host.host_handle,
                target_service.as_ptr(),
                target_service.len(),
                granted_service.as_ptr(),
                granted_service.len(),
            )
        };
        if status == dougong_abi::STATUS_OK {
            Ok(())
        } else {
            Err(format!(
                "grant {granted_service} to {target_service} failed with host status {status}"
            ))
        }
    }

    /// Publishes one fire-and-forget kernel event (the fr-agent-loop
    /// `Outbound::emit` judgment shape; the payload must be valid JSON
    /// and the name must stay outside the `internal/*` prefix).
    pub(crate) fn emit(&self, name: &str, payload: &[u8]) -> Result<(), String> {
        // SAFETY: the copied vtable is live until this activation's
        // `teardown` returns; both byte strings are read-only for the
        // call, and emit never takes the emitter's instance lock (C6).
        let status = unsafe {
            (self.host.emit)(
                self.host.host_handle,
                name.as_ptr(),
                name.len(),
                payload.as_ptr(),
                payload.len(),
            )
        };
        if status == dougong_abi::STATUS_OK {
            Ok(())
        } else {
            Err(format!("emit {name} failed with host status {status}"))
        }
    }
}

/// The durable job lifecycle records over the `'session-persistence'`
/// append face (a failure contains and never blocks the registry).
struct WireSessionLog {
    link: HostLink,
}

impl SessionLogAppend for WireSessionLog {
    fn append(&self, session: &str, event_type: &str, data: &Value) -> Result<(), String> {
        let payload = json!({ "id": session, "type": event_type, "data": data });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("session log encode failed: {error}"))?;
        self.link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_APPEND,
            &bytes,
        )?;
        Ok(())
    }
}

/// The kernel-bus settlement announce (the dsh hub leg; a failure
/// contains and never blocks the registry — the session-log judgment).
struct WireJobAnnounce {
    link: HostLink,
}

impl SettlementAnnounce for WireJobAnnounce {
    fn settled(&self, payload: &Value) {
        let Ok(bytes) = serde_json::to_vec(payload) else {
            return;
        };
        let _ignored = self.link.emit(crate::jobs_types::JOB_SETTLED_EVENT, &bytes);
    }
}

/// The confinement seam over the `'sandbox'` provider's fail-closed
/// wrap (the refusal text passes through unchanged — the executor's
/// classification reads it verbatim).
struct WireConfine {
    link: HostLink,
}

impl SandboxConfine for WireConfine {
    fn confine(&self, argv: &[String], policy: &SandboxPolicy) -> Result<ConfinedArgv, String> {
        let payload = json!({ "argv": argv, "policy": policy });
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("sandbox confine encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::sandbox::SERVICE_NAME,
            fr_wire::services::sandbox::METHOD_CONFINE,
            &bytes,
        )?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("sandbox confine reply decode failed: {error}"))
    }
}

/// The default-policy seam over the `'sandbox-policy'` service.
struct WirePolicy {
    link: HostLink,
}

impl PolicyResolve for WirePolicy {
    fn resolve_policy(&self) -> Result<SandboxExecutionPolicy, String> {
        let reply = self.link.require(
            fr_wire::services::sandbox_policy::SERVICE_NAME,
            fr_wire::services::sandbox_policy::METHOD_RESOLVE,
            b"{}",
        )?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("sandbox policy reply decode failed: {error}"))
    }

    fn default_mode(&self) -> Result<SandboxMode, String> {
        let reply = self.link.require(
            fr_wire::services::sandbox_policy::SERVICE_NAME,
            fr_wire::services::sandbox_policy::METHOD_SANDBOX_MODE,
            b"{}",
        )?;
        let reply: Value = serde_json::from_slice(&reply)
            .map_err(|error| format!("sandbox mode reply decode failed: {error}"))?;
        let word = reply
            .get("mode")
            .and_then(Value::as_str)
            .ok_or_else(|| "sandbox mode reply lacks mode".to_owned())?;
        SandboxMode::parse(word).ok_or_else(|| format!("unknown sandbox mode: {word}"))
    }
}

/// The remote subprocess bridge over the granted `'subprocess-ssh'`
/// provider face.
struct HostRemoteSubprocess {
    link: HostLink,
}

impl crate::remote::RemoteSubprocess for HostRemoteSubprocess {
    fn call(&self, method: u32, payload: &Value) -> Result<Value, String> {
        let bytes = serde_json::to_vec(payload)
            .map_err(|error| format!("subprocess-ssh payload encode failed: {error}"))?;
        match self.link.require_status(
            fr_wire::services::subprocess_ssh::SERVICE_NAME,
            method,
            &bytes,
        ) {
            Ok(reply) => serde_json::from_slice(&reply)
                .map_err(|error| format!("subprocess-ssh reply decode failed: {error}")),
            Err((status, body)) => {
                if let Ok(value) = serde_json::from_slice::<Value>(&body)
                    && let Some(error) = value.get("error")
                {
                    if let Some(object) = error.as_object() {
                        return Err(object
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("remote subprocess operation failed")
                            .to_owned());
                    }
                    if let Some(message) = error.as_str() {
                        return Err(message.to_owned());
                    }
                }
                Err(format!(
                    "subprocess-ssh call failed with host status {status}: {}",
                    String::from_utf8_lossy(&body)
                ))
            }
        }
    }
}

/// The shell state: the three-band service over one copied vtable.
pub struct ShellState {
    service: ShellService,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState").finish_non_exhaustive()
    }
}

/// One activation row's config (dsh `dsh-shell` Config): the jobs-local
/// registry bounds, the foreground bash executor budgets, and the
/// persistent-terminal backend bounds.
///
/// Absent keys keep the baked bundle values, so an unpatched row behaves
/// exactly as before the channel existed. A row that names a key
/// outranks the bake (PRD 6.1/6.3). Resolvers still validate: a row the
/// rail accepts but a resolver refuses declines the activation.
#[derive(Debug, Clone)]
pub struct RowConfig {
    pub(crate) registry: crate::jobs_local::RegistryConfig,
    pub(crate) executor: crate::executors::ExecutorConfig,
    pub(crate) backend: crate::terminal_bash::RawBackendConfig,
    /// The web profile's browser-terminal band mount (the dsh web bundle
    /// mounts the terminal controller while the base bundle mounts none;
    /// the bake gate stays the row's default-false arm).
    pub(crate) terminal_backend: bool,
    /// Process execution backend (`local` default, or `ssh` for the remote
    /// subprocess provider face; PRD 19.2 entry 141).
    pub(crate) execution_backend: ShellExecutionBackend,
}

/// The process execution backend selected by the fr-shell row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ShellExecutionBackend {
    /// Host-local subprocess primitives.
    #[default]
    Local,
    /// Remote SSH helper processes.
    Ssh,
}

impl Default for RowConfig {
    fn default() -> Self {
        Self {
            registry: crate::jobs_local::RegistryConfig::default(),
            executor: crate::executors::ExecutorConfigs::bundle().bash,
            backend: crate::terminal_bash::RawBackendConfig::default(),
            terminal_backend: false,
            execution_backend: ShellExecutionBackend::Local,
        }
    }
}

/// The three typed readers the row parser shares: a kebab-case wire key
/// maps to one domain field, and a wrong shape refuses the activation
/// rather than silently falling back.
struct RowReader<'a> {
    value: &'a serde_json::Value,
}

impl RowReader<'_> {
    fn get(&self, key: &str) -> Option<&serde_json::Value> {
        self.value.get(key).filter(|item| !item.is_null())
    }

    fn integer(&self, key: &str) -> Result<Option<i64>, String> {
        match self.get(key) {
            None => Ok(None),
            Some(serde_json::Value::Number(number)) => number
                .as_i64()
                .map(Some)
                .ok_or_else(|| format!("fr-shell config: {key} must be an integer")),
            Some(_) => Err(format!("fr-shell config: {key} must be an integer")),
        }
    }

    fn number(&self, key: &str) -> Result<Option<f64>, String> {
        match self.get(key) {
            None => Ok(None),
            Some(serde_json::Value::Number(number)) => number
                .as_f64()
                .map(Some)
                .ok_or_else(|| format!("fr-shell config: {key} must be a finite number")),
            Some(_) => Err(format!("fr-shell config: {key} must be a number")),
        }
    }

    fn string(&self, key: &str) -> Result<Option<String>, String> {
        match self.get(key) {
            None => Ok(None),
            Some(serde_json::Value::String(text)) => Ok(Some(text.clone())),
            Some(_) => Err(format!("fr-shell config: {key} must be a string")),
        }
    }

    fn strings(&self, key: &str) -> Result<Option<Vec<String>>, String> {
        match self.get(key) {
            None => Ok(None),
            Some(serde_json::Value::Array(items)) => items
                .iter()
                .map(|item| {
                    item.as_str().map(str::to_owned).ok_or_else(|| {
                        format!("fr-shell config: {key} must be an array of strings")
                    })
                })
                .collect::<Result<Vec<_>, _>>()
                .map(Some),
            Some(_) => Err(format!(
                "fr-shell config: {key} must be an array of strings"
            )),
        }
    }

    fn boolean(&self, key: &str) -> Result<Option<bool>, String> {
        match self.get(key) {
            None => Ok(None),
            Some(serde_json::Value::Bool(flag)) => Ok(Some(*flag)),
            Some(_) => Err(format!("fr-shell config: {key} must be a boolean")),
        }
    }
}

/// Converts one non-negative row integer to the field's width; a
/// negative or overflowing value refuses the activation.
fn row_unsigned<T>(key: &str, parsed: i64) -> Result<T, String>
where
    T: TryFrom<u64>,
{
    let unsigned = u64::try_from(parsed)
        .map_err(|error| format!("fr-shell config: {key} must be non-negative: {error}"))?;
    T::try_from(unsigned)
        .map_err(|_ignored| format!("fr-shell config: {key} exceeds the platform integer width"))
}

impl RowConfig {
    /// Parses the ABI v7 config bytes; absent, empty, or JSON `null`
    /// yields the baked values. Unknown keys are ignored (the assembly
    /// rail owns the closed-object gate).
    #[expect(
        clippy::too_many_lines,
        reason = "the row parser mirrors the flat dsh Config key table one key per arm"
    )]
    fn parse(bytes: &[u8]) -> Result<Self, String> {
        let value: serde_json::Value = if bytes.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::from_slice(bytes).map_err(|error| format!("fr-shell config: {error}"))?
        };
        if value.is_null() {
            return Ok(Self::default());
        }
        let mut config = Self::default();
        let row = RowReader { value: &value };
        // The jobs-local group.
        if let Some(parsed) = row.integer("max-concurrent-jobs-per-owner")? {
            config.registry.max_concurrent_jobs_per_owner =
                row_unsigned("max-concurrent-jobs-per-owner", parsed)?;
        }
        if let Some(parsed) = row.integer("retain-bytes")? {
            config.registry.retain_bytes = row_unsigned("retain-bytes", parsed)?;
        }
        if let Some(parsed) = row.integer("settled-retain-bytes")? {
            config.registry.settled_retain_bytes = row_unsigned("settled-retain-bytes", parsed)?;
        }
        if let Some(parsed) = row.integer("pump-poll-ms")? {
            config.registry.pump_poll_ms = row_unsigned("pump-poll-ms", parsed)?;
        }
        // The foreground bash executor group.
        if let Some(group) = row.get("bash-local") {
            if !group.is_object() {
                return Err("fr-shell config: bash-local must be an object".to_owned());
            }
            let group_row = RowReader { value: group };
            if let Some(cwd) = group_row.string("cwd")? {
                config.executor.cwd = Some(cwd);
            }
            if let Some(parsed) = group_row.number("timeout-ms")? {
                config.executor.timeout_ms = parsed;
            }
            if let Some(parsed) = group_row.number("max-timeout-ms")? {
                config.executor.max_timeout_ms = parsed;
            }
            if let Some(parsed) = group_row.number("max-output-bytes")? {
                config.executor.max_output_bytes = parsed;
            }
        }
        // The persistent-terminal backend group.
        config.backend.backend_type = row.string("backend-type")?;
        if let Some(word) = row.string("shell-dialect")? {
            config.backend.shell_dialect = Some(match word.as_str() {
                "bash" => crate::terminal_session::ShellDialect::Bash,
                "pwsh" => crate::terminal_session::ShellDialect::Pwsh,
                other => {
                    return Err(format!(
                        "fr-shell config: unknown shell-dialect {other:?} (known: `bash`, `pwsh`)"
                    ));
                }
            });
        }
        config.backend.shell_path = row.string("shell-path")?;
        config.backend.shell_args = row.strings("shell-args")?;
        // The web profile's browser-terminal band mount (default false;
        // the dsh base bundle assembles no terminal rows).
        config.terminal_backend = row.boolean("terminal-backend")?.unwrap_or(false);
        if let Some(word) = row.string("execution-backend")? {
            config.execution_backend = match word.as_str() {
                "local" => ShellExecutionBackend::Local,
                "ssh" => ShellExecutionBackend::Ssh,
                other => {
                    return Err(format!(
                        "fr-shell config: unknown execution-backend {other:?} (known: `local`, `ssh`)"
                    ));
                }
            };
        }
        if let Some(parsed) = row.number("rows")? {
            config.backend.rows = Some(row_number_u16("rows", parsed)?);
        }
        if let Some(parsed) = row.number("cols")? {
            config.backend.cols = Some(row_number_u16("cols", parsed)?);
        }
        if let Some(parsed) = row.number("scrollback-lines")? {
            config.backend.scrollback_lines = Some(row_number_usize("scrollback-lines", parsed)?);
        }
        if let Some(parsed) = row.number("scrollback-max-bytes")? {
            config.backend.scrollback_max_bytes =
                Some(row_number_usize("scrollback-max-bytes", parsed)?);
        }
        if let Some(parsed) = row.number("max-read-bytes")? {
            config.backend.max_read_bytes = Some(row_number_usize("max-read-bytes", parsed)?);
        }
        for (key, slot) in [
            ("poll-interval-ms", &mut config.backend.poll_interval_ms),
            (
                "exact-probe-after-ms",
                &mut config.backend.exact_probe_after_ms,
            ),
            ("idle-silence-ms", &mut config.backend.idle_silence_ms),
            ("handoff-grace-ms", &mut config.backend.handoff_grace_ms),
            (
                "prompt-tail-grace-ms",
                &mut config.backend.prompt_tail_grace_ms,
            ),
            ("timeout-ms", &mut config.backend.timeout_ms),
            ("dispose-grace-ms", &mut config.backend.dispose_grace_ms),
        ] {
            if let Some(parsed) = row.number(key)? {
                *slot = Some(row_number_u64(key, parsed)?);
            }
        }
        Ok(config)
    }
}

/// Converts one rail-typed number to a terminal dimension; negative,
/// fractional, or out-of-range values refuse the activation.
fn row_number_u16(key: &str, value: f64) -> Result<u16, String> {
    let truncated = value.trunc();
    if !truncated.is_finite() || truncated < 0.0 || truncated > f64::from(u16::MAX) {
        return Err(format!(
            "fr-shell config: {key} must fit a terminal dimension"
        ));
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the guard above bounds the value to 0..=u16::MAX"
    )]
    Ok(truncated as u16)
}

/// Converts one rail-typed number to a byte or line count.
fn row_number_usize(key: &str, value: f64) -> Result<usize, String> {
    let truncated = value.trunc();
    #[expect(
        clippy::cast_precision_loss,
        reason = "the comparison only bounds the value; the accepted range stays far below 2^53"
    )]
    let ceiling = usize::MAX as f64;
    if !truncated.is_finite() || truncated < 0.0 || truncated > ceiling {
        return Err(format!(
            "fr-shell config: {key} must be a non-negative count"
        ));
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the guard above bounds the value to 0..=usize::MAX"
    )]
    Ok(truncated as usize)
}

/// Converts one rail-typed number to an unsigned millisecond duration.
fn row_number_u64(key: &str, value: f64) -> Result<u64, String> {
    let truncated = value.trunc();
    #[expect(
        clippy::cast_precision_loss,
        reason = "the comparison only bounds the value; the accepted range stays far below 2^53"
    )]
    let ceiling = u64::MAX as f64;
    if !truncated.is_finite() || truncated < 0.0 || truncated > ceiling {
        return Err(format!(
            "fr-shell config: {key} must be a non-negative millisecond duration"
        ));
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the guard above bounds the value to 0..=u64::MAX"
    )]
    Ok(truncated as u64)
}

impl ShellState {
    /// Assembles the state over one copied vtable, wiring the whole
    /// registration sequence; `None` declines the activation
    /// fail-closed.
    #[must_use]
    pub fn try_new(link: Option<HostLink>, config: &RowConfig) -> Option<Self> {
        let link = link?;
        // The durable lifecycle vocabulary (duplicates fail closed at
        // the session service).
        let declared = json!({ "types": [JOB_REGISTERED_EVENT, JOB_SETTLED_EVENT] });
        let bytes = serde_json::to_vec(&declared).ok()?;
        link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            // The ensure channel: a re-arm restart re-activates the
            // plugin, and the strict declare refuses the re-declaration
            // (the 18f judgment — the session service accepts an
            // already-declared type set).
            fr_wire::services::session_persistence::METHOD_DECLARE_EVENT_TYPES_ENSURE,
            &bytes,
        )
        .ok()?;

        // The D31 grant: the tools fabric's abort watcher requires the
        // jobs kill-by-tool-call face directly (its own wire face is
        // instance-lock blocked during a dispatch, so the kill cannot
        // ride the tools fabric or the tool plugin). The `tools` inject
        // edge guarantees the tools provider committed before this setup
        // runs — the grant contract requires a committed target, and the
        // fiber interleaving on a multi-thread runtime makes the old
        // accidental ordering a race.
        link.grant(
            fr_wire::services::tools::SERVICE_NAME,
            fr_wire::services::jobs::SERVICE_NAME,
        )
        .ok()?;

        let sessions = Arc::new(WireSessionLog { link });
        let announce = Arc::new(WireJobAnnounce { link });
        let registry = LocalJobRegistry::with_config(sessions, announce, config.registry.clone());
        let confine = Arc::new(WireConfine { link });
        let policy = Arc::new(WirePolicy { link });
        // The owner-liveness closure (the dsh ctx.agents.get(id)===owner
        // probe). The fr M1 agent face materializes any session id and
        // answers its status, so it cannot distinguish a disposed owner;
        // the single-host agent stays live for the process lifetime and
        // disposal collapses into the whole-service dispose (the sync-
        // port record; the coded OWNER_NOT_LIVE texts stay pinned by
        // the registry tests through injected closures).
        let terminals = Arc::new(TerminalRegistry::new(Box::new(|_owner: &str| true)));
        let remote: Option<Arc<dyn crate::remote::RemoteSubprocess>> =
            (config.execution_backend == ShellExecutionBackend::Ssh).then(|| {
                Arc::new(HostRemoteSubprocess { link }) as Arc<dyn crate::remote::RemoteSubprocess>
            });
        let service = ShellService::new_with_remote(
            registry,
            confine,
            policy,
            ExecutorConfigs {
                bash: config.executor.clone(),
                pwsh: ExecutorConfigs::bundle().pwsh,
            },
            Arc::clone(&terminals),
            &config.backend,
            config.terminal_backend,
            Some(link),
            remote,
        )
        .ok()?;
        Some(Self { service })
    }

    /// The hosted service (tests drive the wire face).
    #[must_use]
    pub const fn service(&self) -> &ShellService {
        &self.service
    }
}

/// Serves one method invocation against the three-band face.
///
/// # Errors
///
/// Returns the failure the host surfaces as `STATUS_FAILED`.
pub fn dispatch(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    state.service.serve(method, payload)
}

unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host guarantees a `cap`-sized out-buffer and a
    // writable `len` slot (export-table contract).
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(DESCRIPTOR.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut c_void {
    let config_bytes: &[u8] = if config.is_null() {
        b"null"
    } else {
        // SAFETY: the activation contract keeps `config` readable
        // for this call; absent config arrives as null.
        unsafe { std::slice::from_raw_parts(config, config_len) }
    };
    let config_value: serde_json::Value = match serde_json::from_slice(config_bytes) {
        Ok(value) => value,
        Err(_) => return std::ptr::null_mut(),
    };
    if fr_schema::validate_plugin_config("fr-shell", &config_value).is_err() {
        return std::ptr::null_mut();
    }
    let Ok(row) = RowConfig::parse(config_bytes) else {
        // A row the rail accepts but the reader cannot honour declines
        // the activation fail-closed.
        return std::ptr::null_mut();
    };
    let link = if host.is_null() {
        None
    } else {
        // SAFETY: the vtable contract guarantees validity for this call;
        // copying by value is the sanctioned pattern (dylib-plugin.md).
        Some(HostLink::new(unsafe { *host }))
    };
    let Some(state) = ShellState::try_new(link, &row) else {
        // Decline activation (null handle): a half-wired shell seam
        // must not exist.
        return std::ptr::null_mut();
    };
    Box::into_raw(Box::new(state)).cast::<c_void>()
}

unsafe extern "C" fn call(
    handle: *mut c_void,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // The host contract delivers `in_data` valid for `in_len` readable
    // bytes; an empty payload arrives as null/0.
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid
        // for `in_len` readable bytes per the host contract.
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until the
    // matching `teardown`; the host serializes calls per the
    // export-table contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let reply = match dispatch(state, method, payload) {
        Ok(reply) => reply,
        Err(text) => {
            let body = json!({ "error": text }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            return STATUS_FAILED;
        }
    };
    // SAFETY: host buffer contract.
    if unsafe { write_out(&reply, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn on_event(
    handle: *mut c_void,
    event: u32,
    _mode: u32,
    in_data: *const u8,
    in_len: usize,
    _next_available: u32,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: live handle per the export-table contract.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid
        // for `in_len` readable bytes per the host contract.
        unsafe { std::slice::from_raw_parts(in_data, in_len) }
    };
    if event != EV_SESSION_DISPOSED {
        return STATUS_FAILED;
    }
    // The dsh per-owner cleanup effect (`owner.ctx.effect(() =>
    // disposeOwned(owner))`): the session's PTY sessions and unpublished
    // spawns die with the owner, and the owner enters the disposed set the
    // liveness fence reads.
    let Some(owner) = serde_json::from_slice::<serde_json::Value>(payload)
        .ok()
        .and_then(|value| {
            value
                .get("sessionId")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
    else {
        return STATUS_FAILED;
    };
    // The notify-only dispatch: this listener never bails, so it advances
    // no chain continuation and answers the empty object every
    // non-deferring listener returns. The browser domain rides the same
    // owner word sweep (the `web:` prefix lives inside the domain).
    let _outcome = state.service().terminals().dispose_owned(&owner);
    state.service().browser().dispose_session(&owner);
    // SAFETY: host buffer contract; an empty JSON object reply.
    if unsafe { write_out(b"{}", out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

const unsafe extern "C" fn on_next(
    _handle: *mut c_void,
    _event: u32,
    _chain_status: i32,
    _data: *const u8,
    _len: usize,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_FAILED
}

unsafe extern "C" fn teardown(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly
    // once; the service dispose kills live ranges, settles and drops
    // every job, and joins the run threads before the vtable goes
    // undefined.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    state.service().dispose();
    drop(state);
}

/// Export table for the fr-shell dylib artifact.
#[cfg(feature = "plugin")]
#[unsafe(no_mangle)]
pub static DOUGONG_PLUGIN_EXPORTS: PluginExports = PluginExports {
    abi_version: ABI_VERSION,
    name: plugin_name,
    descriptor,
    setup,
    call,
    on_event,
    on_next,
    teardown,
};

#[cfg(test)]
mod tests {
    use super::{HostLink, RowConfig, ShellState};
    use dougong_abi::{HostExports, STATUS_OK};

    /// The require face answers the sandbox reads with a danger policy and
    /// every other call with an empty object; the grant face succeeds.
    unsafe extern "C" fn accepting_require(
        _host: *mut std::ffi::c_void,
        service: *const u8,
        service_len: usize,
        _method: u32,
        _in_data: *const u8,
        _in_len: usize,
        out: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the name buffer is valid for `service_len` per the
        // vtable contract.
        let service = unsafe {
            String::from_utf8_lossy(std::slice::from_raw_parts(service, service_len)).into_owned()
        };
        let reply: &[u8] = match service.as_str() {
            fr_wire::services::sandbox_policy::SERVICE_NAME => {
                br#"{"mode":"danger-full-access","workspace_root":"/tmp"}"#
            }
            _ => b"{}",
        };
        // SAFETY: caller-owned out-buffer contract (the export-table
        // contract every fake vtable follows).
        if unsafe { dougong_abi::write_out(reply, out, cap, out_len) } {
            STATUS_OK
        } else {
            dougong_abi::STATUS_CAPACITY
        }
    }

    unsafe extern "C" fn accepting_grant(
        _host: *mut std::ffi::c_void,
        _target: *const u8,
        _target_len: usize,
        _granted: *const u8,
        _granted_len: usize,
    ) -> i32 {
        STATUS_OK
    }

    /// A host whose require and grant faces always succeed; the rest stay
    /// inert (this shell drives no other arm during activation).
    fn accepting_host() -> HostExports {
        HostExports {
            require: accepting_require,
            grant: accepting_grant,
            ..fr_wire::vtable::inert_host_exports()
        }
    }

    /// `session/disposed` drives the per-owner PTY cleanup: the event's
    /// session id enters the disposed-owner set, so the owner's later
    /// spawn refuses as not-live instead of reaching the backend lookup.
    ///
    /// The defect this pins: `dispose_owned` had no production caller, so
    /// `disposed_owners` stayed empty forever and `owner_is_live`
    /// collapsed to the always-true closure.
    #[test]
    fn session_disposed_closes_the_owners_ptys() {
        let config = RowConfig::parse(b"{}").expect("the empty row parses");
        let state = ShellState::try_new(Some(HostLink::new(accepting_host())), &config)
            .expect("the shell state assembles");
        let owner = "disposed-owner";
        let spawn = serde_json::json!({ "owner": owner, "type": "bash", "name": "main" });
        // Before the disposed edge the owner is live, so the spawn reaches
        // the backend lookup and refuses there.
        let before = super::dispatch(
            &state,
            fr_wire::services::terminals::METHOD_SPAWN,
            spawn.to_string().as_bytes(),
        )
        .expect_err("no backend is registered in this composition");
        assert!(
            before.contains("no PTY backend registered"),
            "the live owner reaches the backend lookup: {before}"
        );

        let payload = br#"{"sessionId":"disposed-owner"}"#;
        let mut out = vec![0_u8; 256];
        let mut out_len = 0_usize;
        let handle = Box::into_raw(Box::new(state));
        // SAFETY: `handle` is the live shell state this test owns, and the
        // buffers follow the export-table contract.
        let status = unsafe {
            super::on_event(
                handle.cast::<std::os::raw::c_void>(),
                super::EV_SESSION_DISPOSED,
                0,
                payload.as_ptr(),
                payload.len(),
                0,
                out.as_mut_ptr(),
                out.len(),
                &raw mut out_len,
            )
        };
        assert_eq!(status, dougong_abi::STATUS_OK, "the disposed edge serves");
        // SAFETY: the test reclaims the box it published above, exactly
        // once, after the call returned.
        let state = unsafe { Box::from_raw(handle) };

        // The disposed owner now refuses at the liveness fence, before any
        // backend lookup can answer.
        let after = super::dispatch(
            &state,
            fr_wire::services::terminals::METHOD_SPAWN,
            spawn.to_string().as_bytes(),
        )
        .expect_err("a disposed owner cannot spawn");
        assert!(
            after.contains("is not the registered PTY owner"),
            "the disposed owner refuses at the liveness fence: {after}"
        );
    }

    /// The activation row outranks the baked bundle values the shell
    /// resolves from. The regression this pins: the shell validated the
    /// row and then assembled every config from the baked defaults, so
    /// the 26 declared keys had no effect.
    #[test]
    fn the_row_config_reaches_every_group() {
        let row = RowConfig::parse(
            br#"{
                "max-concurrent-jobs-per-owner": 2,
                "retain-bytes": 4096,
                "pump-poll-ms": 25,
                "backend-type": "pty-other",
                "shell-dialect": "bash",
                "shell-args": ["-NoLogo"],
                "rows": 24,
                "cols": 80,
                "scrollback-lines": 512,
                "timeout-ms": 4321,
                "bash-local": {"timeout-ms": 1234, "max-output-bytes": 8192}
            }"#,
        )
        .expect("row config");
        assert_eq!(row.registry.max_concurrent_jobs_per_owner, 2);
        assert_eq!(row.registry.retain_bytes, 4096);
        assert_eq!(row.registry.pump_poll_ms, 25);
        assert_eq!(row.backend.backend_type.as_deref(), Some("pty-other"));
        assert_eq!(
            row.backend.shell_dialect,
            Some(crate::terminal_session::ShellDialect::Bash)
        );
        assert_eq!(
            row.backend.shell_args.as_deref(),
            Some(&["-NoLogo".to_owned()][..])
        );
        assert_eq!(row.backend.rows, Some(24));
        assert_eq!(row.backend.cols, Some(80));
        assert_eq!(row.backend.scrollback_lines, Some(512));
        assert_eq!(row.backend.timeout_ms, Some(4321));
        assert_eq!(row.executor.timeout_ms, 1234.0);
        assert_eq!(row.executor.max_output_bytes, 8192.0);
        // The row lands on the resolved backend configuration the
        // terminal family consumes.
        let resolved = crate::terminal_bash::resolve_config(&row.backend).expect("resolved");
        assert_eq!(resolved.session.rows, 24);
        assert_eq!(resolved.session.timeout_ms, 4321);
        assert_eq!(resolved.backend_type, "pty-other");
    }

    /// The wired service carries the row's executor budget: a shorter
    /// row timeout reaches the resolved exec spec. This is the assertion
    /// that actually fails when the row is parsed but not threaded.
    #[test]
    fn the_row_config_reaches_the_wired_service() {
        let row = RowConfig::parse(br#"{"bash-local":{"timeout-ms":1234}}"#).expect("row config");
        let host = accepting_host();
        let link = super::HostLink::new(host);
        let state = super::ShellState::try_new(Some(link), &row).expect("activation");
        let executor = state
            .service()
            .executor(crate::executors::ShellKind::Bash)
            .expect("the bash executor mounts");
        let spec = executor
            .resolve(crate::executors::ShellExecRequest {
                command: "echo hi".to_owned(),
                workdir: None,
                timeout_ms: None,
                on_expiry: None,
                stdout_max_bytes: None,
                stdin: None,
                env: None,
                fr_env: None,
                sandbox_policy: None,
            })
            .expect("resolve");
        assert_eq!(spec.timeout_ms, 1234.0, "the row's bash-local timeout wins");
    }

    /// An absent key keeps the baked value; a malformed value refuses
    /// instead of silently falling back.
    #[test]
    fn an_absent_row_key_keeps_the_baked_values() {
        assert_eq!(
            RowConfig::parse(b"null")
                .expect("absent row")
                .registry
                .retain_bytes,
            RowConfig::default().registry.retain_bytes
        );
        let defaults = RowConfig::parse(b"{}").expect("empty row");
        assert_eq!(defaults.registry.max_concurrent_jobs_per_owner, 10);
        assert_eq!(defaults.executor.timeout_ms, 60_000.0);
        assert_eq!(defaults.backend.backend_type, None);
        for bytes in [
            br#"{"max-concurrent-jobs-per-owner":-1}"#.as_slice(),
            br#"{"max-concurrent-jobs-per-owner":"many"}"#.as_slice(),
            br#"{"shell-dialect":"fish"}"#.as_slice(),
            br#"{"rows":-4}"#.as_slice(),
            br#"{"bash-local":{"timeout-ms":"soon"}}"#.as_slice(),
            br#"{"bash-local":7}"#.as_slice(),
            br#"{"shell-args":[7]}"#.as_slice(),
        ] {
            assert!(RowConfig::parse(bytes).is_err(), "{bytes:?}");
        }
    }
}
