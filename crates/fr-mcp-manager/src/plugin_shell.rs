// Rust guideline compliant 2026-12-30
//! The C-ABI dylib shell for the `mcpManager` service (dsh
//! `@deepseek-ai/dsh-mcp-manager` core).
//!
//! A live fleet of managed MCP servers from the manager row's `servers`
//! config and plugin registrations, with aggregated status, restart,
//! probe and whenSettled.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_host_link::HostLink;
use fr_mcp_core::config::ResolvedReconnectPolicy;
use fr_mcp_core::connection::{CloseResult, ConnSeams, Connection, ConnectionStatus};
use fr_mcp_core::wire_seams::WireSeams;
use fr_wire::services::mcp_manager as wire;
use serde_json::{Value, json};

use crate::config::{ManagedEntry, parse_config, parse_entry};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-mcp-manager";

/// The routing listen ids (the descriptor's `listen` map).
const LISTEN_ID_TOOLS_ROUTE: u32 = 1;
const LISTEN_ID_RESOURCES_REQUEST: u32 = 2;
/// The live-config listen id (`settings/applied`).
const LISTEN_ID_SETTINGS_APPLIED: u32 = 3;

/// The static descriptor the loader consumes.
fn descriptor_json() -> String {
    json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": [wire::SERVICE_NAME],
        "inject": ["tools", "system-prompt", "mcp-resources", "attachments", "llm"],
        "listen": {"mcp-tools/route": 1, "mcp-resources/request": 2, "settings/applied": 3},
    })
    .to_string()
}

/// The probe seams: the real transports and admission faces, with every
/// registry/section/hub registration suppressed so a probe never touches
/// the live tool list or prompt.
struct ProbeSeams {
    inner: WireSeams,
}

impl ConnSeams for ProbeSeams {
    fn register_tool(&self, _registration: &Value, _scope: Option<&str>) -> Result<String, String> {
        Ok("mcp-manager-probe".to_owned())
    }

    fn unregister_tool(&self, _id: &str) -> Result<(), String> {
        Ok(())
    }

    fn hub_register(&self, _server: &str, _scope: Option<&str>) -> Result<(u32, u32, u32), String> {
        Ok((0, 0, 0))
    }

    fn hub_unregister(&self, _server: &str, _scope: Option<&str>) -> Result<(), String> {
        Ok(())
    }

    fn register_section(
        &self,
        _server: &str,
        _text: &str,
        _scope: Option<&str>,
    ) -> Result<(), String> {
        Ok(())
    }

    fn unregister_section(&self, _server: &str, _scope: Option<&str>) -> Result<(), String> {
        Ok(())
    }

    fn spawn_stdio(
        &self,
        command: &str,
        args: &[String],
        env: &std::collections::HashMap<String, String>,
        cwd: Option<&str>,
        label: &str,
    ) -> Result<Arc<dyn fr_mcp_core::protocol::Transport>, String> {
        self.inner.spawn_stdio(command, args, env, cwd, label)
    }

    fn open_http(
        &self,
        url: &str,
        headers: &std::collections::BTreeMap<String, String>,
    ) -> Result<Arc<dyn fr_mcp_core::protocol::Transport>, String> {
        self.inner.open_http(url, headers)
    }

    fn save_image(&self, input: &Value) -> Result<Value, String> {
        self.inner.save_image(input)
    }

    fn abort_state(&self, token: u64) -> (bool, Option<String>) {
        self.inner.abort_state(token)
    }

    fn resolve_model_info(&self, provider: &str, model: &str) -> Result<Value, String> {
        self.inner.resolve_model_info(provider, model)
    }
}

/// One managed entry plus its owner (`None` = configured by the manager
/// row, `Some(activation)` = registered by a plugin row).
#[derive(Debug, Clone)]
struct EntrySlot {
    entry: ManagedEntry,
    owner: Option<u64>,
}

/// The mutable manager state.
#[derive(Debug)]
struct Inner {
    entries: BTreeMap<String, EntrySlot>,
    connections: BTreeMap<String, Arc<Connection>>,
    statuses: BTreeMap<String, Value>,
    /// Retained cleanup failures (dsh `ManagedRecord.failure`): a retained
    /// name blocks replacement and probes until the Host restarts; removed
    /// entries with a failure stay listed with `configured: false`.
    failures: BTreeMap<String, CloseResult>,
    /// Monotonic list watermark: every status, entry, or failure change bumps
    /// it so `watch` polls coalesce unread changes into one snapshot.
    version: u64,
    /// Wakes a blocked `when-settled` wait on every state change.
    cv: Arc<Condvar>,
}

impl Default for Inner {
    fn default() -> Self {
        Self {
            entries: BTreeMap::new(),
            connections: BTreeMap::new(),
            statuses: BTreeMap::new(),
            failures: BTreeMap::new(),
            version: 0,
            cv: Arc::new(Condvar::new()),
        }
    }
}

impl Inner {
    /// Advances the watch watermark and wakes every `when-settled` waiter.
    fn touch(&mut self) {
        self.version = self.version.saturating_add(1);
        self.cv.notify_all();
    }
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState").finish_non_exhaustive()
    }
}

/// The exclusive lifecycle lock shared by service calls and the config
/// reconcile worker (dsh's serialized operation tail).
type Lifecycle = Arc<Mutex<()>>;

/// One activation's shell state.
pub struct ShellState {
    link: HostLink,
    host: HostExports,
    inner: Arc<Mutex<Inner>>,
    /// Serializes lifecycle operations (`restart`/`probe`/`register`/
    /// `unregister`/`release-by-owner` and live config reconciliation) the
    /// way dsh's operation tail does: acquired before `inner`, never while
    /// holding it.
    lifecycle: Lifecycle,
    /// The live config reconcile worker (the `settings/applied` listener
    /// posts the newest row config; teardown joins it).
    reconcile: ReconcileLane,
}

impl ShellState {
    /// Builds a test state over one prepared inner table (no worker lane;
    /// pure service arms).
    #[cfg(test)]
    fn for_test(inner: Inner, host: HostExports) -> Self {
        Self {
            link: HostLink::new(host),
            host,
            inner: Arc::new(Mutex::new(inner)),
            lifecycle: Arc::new(Mutex::new(())),
            reconcile: ReconcileLane::inert(),
        }
    }

    /// Builds a test state with a live reconcile worker lane.
    #[cfg(test)]
    fn for_test_with_lane(inner: Inner, host: HostExports) -> Result<Self, String> {
        let inner = Arc::new(Mutex::new(inner));
        let lifecycle: Lifecycle = Arc::new(Mutex::new(()));
        let link = HostLink::new(host);
        let reconcile = ReconcileLane::spawn(Arc::clone(&inner), link, Arc::clone(&lifecycle))?;
        Ok(Self {
            link,
            host,
            inner,
            lifecycle,
            reconcile,
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn lifecycle(&self) -> std::sync::MutexGuard<'_, ()> {
        self.lifecycle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether this activation is still live (a missing/unsupported probe
    /// stays conservative and reports alive).
    fn activation_alive(&self) -> bool {
        self.link
            .self_activation()
            .and_then(|id| self.link.activation_alive(id))
            .is_none_or(|alive| alive)
    }
}

/// The live-config inbox: the newest posted row config waiting for the
/// reconcile worker, plus the teardown stop flag.
struct ReconcileInbox {
    pending: Option<Value>,
    stop: bool,
}

/// The plugin-owned config reconcile worker (dsh `entriesChanged` →
/// `reconcileOnce`): foreign entries only post the newest config; the
/// dedicated thread performs the lifecycle reconciliation with the shared
/// lifecycle lock, so no event handler blocks and teardown joins cleanly.
struct ReconcileLane {
    inbox: Arc<(Mutex<ReconcileInbox>, Condvar)>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl ReconcileLane {
    #[cfg(test)]
    fn inert() -> Self {
        Self {
            inbox: Arc::new((
                Mutex::new(ReconcileInbox {
                    pending: None,
                    stop: false,
                }),
                Condvar::new(),
            )),
            handle: None,
        }
    }

    fn spawn(
        inner: Arc<Mutex<Inner>>,
        link: HostLink,
        lifecycle: Lifecycle,
    ) -> Result<Self, String> {
        let inbox = Arc::new((
            Mutex::new(ReconcileInbox {
                pending: None,
                stop: false,
            }),
            Condvar::new(),
        ));
        let thread_inbox = Arc::clone(&inbox);
        let handle = std::thread::Builder::new()
            .name("fr-mcp-manager-reconcile".to_owned())
            .spawn(move || {
                let host = link.vtable.0;
                let (lock, cv) = &*thread_inbox;
                let mut guard = lock
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                loop {
                    while guard.pending.is_none() && !guard.stop {
                        guard = cv
                            .wait(guard)
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                    }
                    if guard.stop {
                        break;
                    }
                    let Some(value) = guard.pending.take() else {
                        continue;
                    };
                    drop(guard);
                    reconcile_config(&inner, link, host, &lifecycle, &value);
                    guard = lock
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
            })
            .map_err(|error| format!("mcp-manager reconcile thread failed: {error}"))?;
        Ok(Self {
            inbox,
            handle: Some(handle),
        })
    }

    /// Posts the newest row config (an older pending one is superseded).
    fn post(&self, value: Value) {
        let (lock, cv) = &*self.inbox;
        let mut guard = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.pending = Some(value);
        cv.notify_all();
        drop(guard);
    }

    /// Stops and joins the worker (teardown contract: no thread outlives
    /// the activation).
    fn stop_and_join(&mut self) {
        let (lock, cv) = &*self.inbox;
        {
            let mut guard = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.stop = true;
            cv.notify_all();
            drop(guard);
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for ReconcileLane {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

/// Reconciles the configured server fleet against one new row config (dsh
/// `entriesChanged` + `reconcileOnce`): unchanged servers keep their live
/// connection; changed or removed configured servers are unmounted (cleanup
/// failures stay retained and block replacement until the Host restarts);
/// added or changed entries mount fresh connections; registered servers are
/// untouched (a configured name colliding with a registration is refused
/// with a stderr diagnostic, the dsh validation error).
fn reconcile_config(
    inner: &Arc<Mutex<Inner>>,
    link: HostLink,
    host: HostExports,
    lifecycle: &Mutex<()>,
    value: &Value,
) {
    let entries = match parse_config(value) {
        Ok(entries) => entries,
        Err(error) => {
            eprintln!("fr: {PLUGIN_NAME}: config reconcile rejected: {error}");
            return;
        }
    };
    let next: BTreeMap<String, ManagedEntry> = entries
        .into_iter()
        .map(|entry| (entry.name.clone(), entry))
        .collect();
    let _lifecycle = lifecycle
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let disposals = detach_configured(inner, &next);
    dispose_detached(inner, link, disposals);
    mount_reconciled(inner, link, host, &next);
}

/// Detaches changed or removed configured entries from the live tables and
/// returns the connections to dispose (registered entries stay untouched).
fn detach_configured(
    inner: &Arc<Mutex<Inner>>,
    next: &BTreeMap<String, ManagedEntry>,
) -> Vec<(String, Arc<Connection>)> {
    let mut disposals: Vec<(String, Arc<Connection>)> = Vec::new();
    let mut guard = inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let configured: Vec<String> = guard
        .entries
        .iter()
        .filter(|(_, slot)| slot.owner.is_none())
        .map(|(name, _slot)| name.clone())
        .collect();
    for name in configured {
        let unchanged = next
            .get(&name)
            .is_some_and(|entry| entry == &guard.entries[&name].entry);
        if unchanged {
            continue;
        }
        let removed = !next.contains_key(&name);
        let connection = guard.connections.remove(&name);
        guard.statuses.remove(&name);
        guard.touch();
        if removed {
            guard.entries.remove(&name);
        } else if let Some(slot) = guard.entries.get_mut(&name) {
            slot.entry = next[&name].clone();
        }
        if let Some(connection) = connection {
            disposals.push((name, connection));
        }
    }
    for (name, entry) in next {
        match guard.entries.get(name) {
            Some(slot) if slot.owner.is_some() => {
                eprintln!(
                    "fr: {PLUGIN_NAME}: servers.{name}: a plugin already registers this server name — rename the entry key"
                );
            }
            Some(_slot) => {}
            None => {
                guard.entries.insert(
                    name.clone(),
                    EntrySlot {
                        entry: entry.clone(),
                        owner: None,
                    },
                );
                guard.touch();
            }
        }
    }
    drop(guard);
    disposals
}

/// Disposes detached connections and retains incomplete cleanups (the
/// failure status is emitted back to the bus).
fn dispose_detached(
    inner: &Arc<Mutex<Inner>>,
    link: HostLink,
    disposals: Vec<(String, Arc<Connection>)>,
) {
    for (name, connection) in disposals {
        if let Some(close) = dispose(Some(connection)) {
            let retained = {
                let mut guard = inner
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                settle_dispose(&mut guard, &name, &close)
            };
            if let Some(merged) = retained {
                emit_status(link, &name, &cleanup_status(&merged));
            }
        }
    }
}

/// Mounts configured entries that need a connection and publishes retained
/// cleanup failure statuses (failed entries stay unmounted until restart).
fn mount_reconciled(
    inner: &Arc<Mutex<Inner>>,
    link: HostLink,
    host: HostExports,
    next: &BTreeMap<String, ManagedEntry>,
) {
    let mut names = Vec::new();
    let mut retained_status: Vec<(String, Value)> = Vec::new();
    let mut guard = inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for (name, entry) in next {
        let Some(slot) = guard.entries.get(name) else {
            continue;
        };
        if slot.owner.is_some() || slot.entry != *entry {
            continue;
        }
        if let Some(failure) = guard.failures.get(name).cloned() {
            let status = cleanup_status(&failure);
            if publish_status(&mut guard, name, &status) {
                retained_status.push((name.clone(), status));
            }
            continue;
        }
        if guard.connections.contains_key(name) {
            continue;
        }
        names.push(name.clone());
    }
    drop(guard);
    for (name, status) in retained_status {
        emit_status(link, &name, &status);
    }
    for name in names {
        mount(inner, link, host, &name);
    }
}

/// Serializes one connection status.
fn status_value(status: &ConnectionStatus) -> Value {
    serde_json::to_value(status).unwrap_or(Value::Null)
}

/// Whether a cleanup result blocks replacement (dsh `McpCloseResult`
/// incomplete: unconfirmed closure or any local cleanup diagnostic).
const fn is_cleanup_failure(result: &CloseResult) -> bool {
    !result.close_confirmed || result.cleanup_error.is_some()
}

/// Accumulates cleanup results the dsh way: the first diagnostic wins and
/// every unconfirmed closure keeps `closeConfirmed: false`.
fn merge_close_result(previous: Option<&CloseResult>, next: &CloseResult) -> CloseResult {
    let cleanup_error = previous
        .and_then(|failure| failure.cleanup_error.clone())
        .or_else(|| next.cleanup_error.clone());
    let close_confirmed =
        next.close_confirmed && previous.is_none_or(|failure| failure.close_confirmed);
    CloseResult {
        close_confirmed,
        cleanup_error,
    }
}

/// The manager-owned `cleanup` failure status (dsh
/// `{state:'failed', reason:'cleanup', result}`).
fn cleanup_status(result: &CloseResult) -> Value {
    json!({
        "state": "failed",
        "reason": "cleanup",
        "result": result,
    })
}

/// The default status of a configured/registered entry with no recorded
/// status yet.
fn default_status(enabled: bool) -> Value {
    if enabled {
        json!({ "state": "connecting", "attempt": 0 })
    } else {
        json!({ "state": "disabled" })
    }
}

/// Publishes one status on the bus (fire-and-forget; emit failure is not
/// observable to the service caller, as in dsh's listener-error log path).
fn emit_status(link: HostLink, name: &str, status: &Value) {
    let payload = json!({ "name": name, "status": status });
    if let Ok(bytes) = serde_json::to_vec(&payload) {
        let _ = link.emit(wire::EVENT_STATUS, &bytes);
    }
}

/// Inserts one status and bumps the list watermark when it changed.
fn publish_status(guard: &mut Inner, name: &str, status: &Value) -> bool {
    if guard.statuses.get(name) == Some(status) {
        return false;
    }
    guard.statuses.insert(name.to_owned(), status.clone());
    guard.touch();
    true
}

/// Retains one cleanup failure and publishes its `cleanup` status; returns the
/// merged result.
fn retain_failure(guard: &mut Inner, name: &str, result: &CloseResult) -> CloseResult {
    let merged = merge_close_result(guard.failures.get(name), result);
    guard.failures.insert(name.to_owned(), merged.clone());
    let status = cleanup_status(&merged);
    let _ = publish_status(guard, name, &status);
    merged
}

/// Finalizes one disposal: a failure is retained (the record stays observable
/// and blocks replacement); a clean closure drops the retained state unless a
/// prior failure is already retained (dsh's failure is monotonic).
fn settle_dispose(guard: &mut Inner, name: &str, result: &CloseResult) -> Option<CloseResult> {
    if is_cleanup_failure(result) {
        return Some(retain_failure(guard, name, result));
    }
    if let Some(existing) = guard.failures.get(name).cloned() {
        let status = cleanup_status(&existing);
        let _ = publish_status(guard, name, &status);
        return Some(existing);
    }
    if guard.statuses.remove(name).is_some() {
        guard.touch();
    }
    None
}

/// The cleanup-incomplete refusal (dsh `recordFor`/`restart` text).
fn cleanup_incomplete(name: &str) -> String {
    format!("mcp-manager: cleanup for \"{name}\" is incomplete; restart the Host")
}

/// Mounts one entry's connection (disabled entries publish `disabled`
/// without a connection). The caller must not hold the inner lock.
fn mount(inner: &Arc<Mutex<Inner>>, link: HostLink, host: HostExports, name: &str) {
    let entry = {
        let guard = inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let entry = guard.entries.get(name).map(|slot| slot.entry.clone());
        drop(guard);
        entry
    };
    let Some(entry) = entry else {
        return;
    };
    if !entry.enabled {
        let status = default_status(false);
        let changed = {
            let mut guard = inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            publish_status(&mut guard, name, &status)
        };
        if changed {
            emit_status(link, name, &status);
        }
        return;
    }
    let connecting = default_status(true);
    let changed = {
        let mut guard = inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        publish_status(&mut guard, name, &connecting)
    };
    if changed {
        emit_status(link, name, &connecting);
    }
    let connection = Connection::start_deferred(
        entry.server.clone(),
        entry.policy,
        Arc::new(WireSeams::new(host)),
    );
    let listener_state = Arc::clone(inner);
    let listener_name = name.to_owned();
    connection.set_status_listener(Arc::new(move |status| {
        let mut guard = listener_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // A retired/removed connection's late status must not resurrect a
        // removed record (dsh detaches the status subscription on retire).
        if !guard.connections.contains_key(&listener_name) {
            drop(guard);
            return;
        }
        // Once cleanup is incomplete, later statuses are not published
        // until the Host restarts (dsh `publish` checks `record.failure`).
        if guard.failures.contains_key(&listener_name) {
            drop(guard);
            return;
        }
        let value = if let ConnectionStatus::Closed { result } = status
            && is_cleanup_failure(result)
        {
            let merged = retain_failure(&mut guard, &listener_name, result);
            cleanup_status(&merged)
        } else {
            let value = status_value(status);
            let _ = publish_status(&mut guard, &listener_name, &value);
            value
        };
        drop(guard);
        emit_status(link, &listener_name, &value);
    }));
    let (current, changed) = {
        let mut guard = inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .connections
            .insert(name.to_owned(), Arc::clone(&connection));
        let current = status_value(&connection.status());
        let changed = publish_status(&mut guard, name, &current);
        drop(guard);
        (current, changed)
    };
    if changed {
        emit_status(link, name, &current);
    }
}

/// Disposes one connection outside the inner lock and answers its cleanup
/// result.
fn dispose(connection: Option<Arc<Connection>>) -> Option<CloseResult> {
    connection.map(|connection| connection.dispose())
}

/// The complete management view list (dsh `list()`): configured entries,
/// registered entries, then retained records for removed entries.
fn server_views(guard: &Inner) -> Vec<Value> {
    let mut servers: Vec<Value> = guard
        .entries
        .iter()
        .map(|(name, slot)| {
            let status = guard
                .statuses
                .get(name)
                .cloned()
                .unwrap_or_else(|| default_status(slot.entry.enabled));
            json!({
                "name": name,
                "configured": slot.owner.is_none(),
                "status": status,
            })
        })
        .collect();
    for (name, failure) in &guard.failures {
        if guard.entries.contains_key(name) {
            continue;
        }
        let status = guard
            .statuses
            .get(name)
            .cloned()
            .unwrap_or_else(|| cleanup_status(failure));
        servers.push(json!({
            "name": name,
            "configured": false,
            "status": status,
        }));
    }
    servers
}

/// The `list` arm.
fn list(state: &ShellState) -> Value {
    let guard = state.lock();
    json!({ "servers": server_views(&guard) })
}

/// The `status` arm.
fn status(state: &ShellState, request: &Value) -> Result<Value, String> {
    let name = require_name(request)?;
    let guard = state.lock();
    let value = if let Some(slot) = guard.entries.get(name) {
        guard
            .statuses
            .get(name)
            .cloned()
            .unwrap_or_else(|| default_status(slot.entry.enabled))
    } else if let Some(failure) = guard.failures.get(name) {
        guard
            .statuses
            .get(name)
            .cloned()
            .unwrap_or_else(|| cleanup_status(failure))
    } else {
        return Err(unknown_server(name));
    };
    drop(guard);
    Ok(json!({ "status": value }))
}

/// The `restart` arm.
fn restart(state: &ShellState, request: &Value) -> Result<Value, String> {
    let name = require_name(request)?;
    let _lifecycle = state.lifecycle();
    let existing = {
        let mut guard = state.lock();
        if !guard.entries.contains_key(name) {
            return Err(unknown_server(name));
        }
        let existing = guard.connections.remove(name);
        if existing.is_some() {
            guard.touch();
        }
        existing
    };
    if let Some(close) = dispose(existing) {
        let retained = {
            let mut guard = state.lock();
            settle_dispose(&mut guard, name, &close)
        };
        if let Some(merged) = retained {
            emit_status(state.link, name, &cleanup_status(&merged));
            return Err(cleanup_incomplete(name));
        }
    }
    if state.lock().failures.contains_key(name) {
        return Err(cleanup_incomplete(name));
    }
    mount(&state.inner, state.link, state.host, name);
    Ok(json!({}))
}

/// The `probe` arm: a fresh temporary connection with suppressed
/// registration seams, bounded by the entry's startup budget.
fn probe(state: &ShellState, request: &Value) -> Result<Value, String> {
    let name = require_name(request)?;
    let _lifecycle = state.lifecycle();
    let entry = {
        let guard = state.lock();
        let entry = guard
            .entries
            .get(name)
            .map(|slot| slot.entry.clone())
            .ok_or_else(|| unknown_server(name))?;
        let blocked = guard.failures.contains_key(name);
        drop(guard);
        if blocked {
            return Err(cleanup_incomplete(name));
        }
        entry
    };
    let probe_policy = ResolvedReconnectPolicy {
        enabled: false,
        initial_delay_ms: entry.policy.initial_delay_ms,
        max_delay_ms: entry.policy.max_delay_ms,
        max_attempts: entry.policy.max_attempts,
    };
    let seams = ProbeSeams {
        inner: WireSeams::new(state.host),
    };
    let connection =
        Connection::start_deferred(entry.server.clone(), probe_policy, Arc::new(seams));
    let outcome = connection.startup_within(Duration::from_millis(entry.startup_timeout_ms));
    let mut reply = outcome.map_or_else(
        || {
            json!({
                "ok": false,
                "stage": "connect",
                "message": format!(
                    "mcp-manager: probe timed out after {}ms",
                    entry.startup_timeout_ms
                ),
            })
        },
        |outcome| {
            outcome.error.map_or_else(
                || json!({ "ok": true }),
                |message| {
                    json!({
                        "ok": false,
                        "stage": "connect",
                        "message": message,
                    })
                },
            )
        },
    );
    let close = connection.dispose();
    if is_cleanup_failure(&close) {
        let merged = {
            let mut guard = state.lock();
            retain_failure(&mut guard, name, &close)
        };
        emit_status(state.link, name, &cleanup_status(&merged));
    }
    if let Some(object) = reply.as_object_mut() {
        object.insert(
            "closeConfirmed".to_owned(),
            Value::Bool(close.close_confirmed),
        );
        if let Some(error) = close.cleanup_error {
            object.insert("cleanupError".to_owned(), Value::String(error));
        }
    }
    Ok(reply)
}

/// The `register` arm (a plugin-owned server for its activation's
/// lifetime).
fn register(state: &ShellState, request: &Value) -> Result<Value, String> {
    let name = require_name(request)?;
    let entry_value = request
        .get("entry")
        .cloned()
        .ok_or_else(|| "mcpManager register requires entry".to_owned())?;
    let entry = parse_entry(name, &entry_value)?;
    let owner = state.link.caller_activation();
    let _lifecycle = state.lifecycle();
    {
        let mut guard = state.lock();
        if guard.failures.contains_key(name) {
            return Err(cleanup_incomplete(name));
        }
        if guard.entries.contains_key(name) {
            return Err(format!(
                "mcp-manager: server \"{name}\" is already configured or registered"
            ));
        }
        guard
            .entries
            .insert(name.to_owned(), EntrySlot { entry, owner });
        guard.touch();
    }
    mount(&state.inner, state.link, state.host, name);
    Ok(json!({}))
}

/// The `unregister` arm.
fn unregister(state: &ShellState, request: &Value) -> Result<Value, String> {
    let name = require_name(request)?;
    let _lifecycle = state.lifecycle();
    let connection = {
        let mut guard = state.lock();
        match guard.entries.get(name) {
            None => return Ok(json!({})),
            Some(slot) if slot.owner.is_none() => {
                return Err(format!(
                    "mcp-manager: server \"{name}\" is configured and cannot be unregistered"
                ));
            }
            Some(_) => {}
        }
        guard.entries.remove(name);
        guard.statuses.remove(name);
        guard.touch();
        guard.connections.remove(name)
    };
    if let Some(close) = dispose(connection) {
        let retained = {
            let mut guard = state.lock();
            settle_dispose(&mut guard, name, &close)
        };
        if let Some(merged) = retained {
            emit_status(state.link, name, &cleanup_status(&merged));
        }
    }
    Ok(json!({}))
}

/// The names still in their first connection attempt.
fn pending_names(guard: &Inner) -> Vec<String> {
    guard
        .entries
        .iter()
        .filter(|(name, slot)| {
            let status = guard
                .statuses
                .get(*name)
                .cloned()
                .unwrap_or_else(|| default_status(slot.entry.enabled));
            status.get("state").and_then(Value::as_str) == Some("connecting")
                && status.get("attempt").and_then(Value::as_u64) == Some(0)
        })
        .map(|(name, _slot)| name.clone())
        .collect()
}

/// The `when-settled` arm: answers the names still in their first
/// attempt; with `timeoutMs` it parks on the state condvar until the list
/// clears or the budget expires (the native wait the dsh `whenSettled`
/// signal provides). A dead activation leaves the wait early so teardown
/// never pins on an exhausted timeout.
fn when_settled(state: &ShellState, request: &Value) -> Result<Value, String> {
    let timeout_ms = match request.get("timeoutMs") {
        None | Some(Value::Null) => 0,
        Some(value) => value
            .as_u64()
            .filter(|ms| *ms <= 2_147_483_647)
            .ok_or_else(|| {
                "mcpManager when-settled timeoutMs must be an integer between 0 and 2147483647"
                    .to_owned()
            })?,
    };
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let slice = Duration::from_millis(100);
    let mut guard = state.lock();
    loop {
        let pending = pending_names(&guard);
        if pending.is_empty() || timeout_ms == 0 {
            return Ok(json!({ "pending": pending }));
        }
        let now = Instant::now();
        if now >= deadline {
            return Ok(json!({ "pending": pending }));
        }
        if !state.activation_alive() {
            return Ok(json!({ "pending": pending }));
        }
        let wait = (deadline - now).min(slice);
        let cv = Arc::clone(&guard.cv);
        let (next, _timeout) = cv
            .wait_timeout(guard, wait)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard = next;
    }
}

/// The `release-by-owner` arm (the ABI v8 `watch` delivery).
fn release_by_owner(state: &ShellState, request: &Value) -> Result<Value, String> {
    let owner = request
        .get("owner")
        .and_then(Value::as_u64)
        .ok_or_else(|| "release payload requires an owner".to_owned())?;
    let _lifecycle = state.lifecycle();
    let removed: Vec<(String, Arc<Connection>)> = {
        let mut guard = state.lock();
        let names: Vec<String> = guard
            .entries
            .iter()
            .filter(|(_name, slot)| slot.owner == Some(owner))
            .map(|(name, _slot)| name.clone())
            .collect();
        let mut connections = Vec::new();
        for name in names {
            guard.entries.remove(&name);
            guard.statuses.remove(&name);
            guard.touch();
            if let Some(connection) = guard.connections.remove(&name) {
                connections.push((name, connection));
            }
        }
        connections
    };
    for (name, connection) in removed {
        let close = connection.dispose();
        let retained = {
            let mut guard = state.lock();
            settle_dispose(&mut guard, &name, &close)
        };
        if let Some(merged) = retained {
            emit_status(state.link, &name, &cleanup_status(&merged));
        }
    }
    Ok(json!({}))
}

/// The `watch-open` arm: the opening list snapshot and its watermark.
fn watch_open(state: &ShellState) -> Value {
    let guard = state.lock();
    let views = Value::Array(server_views(&guard));
    let cursor = guard.version;
    drop(guard);
    json!({
        "frames": [views],
        "cursor": cursor,
        "closed": false,
    })
}

/// The `watch-poll` arm: the complete list again only after a change.
fn watch_poll(state: &ShellState, request: &Value) -> Result<Value, String> {
    let cursor = request
        .get("cursor")
        .and_then(Value::as_u64)
        .ok_or_else(|| "mcpManager watch poll payload requires cursor".to_owned())?;
    let guard = state.lock();
    let frames = if guard.version == cursor {
        Vec::new()
    } else {
        vec![Value::Array(server_views(&guard))]
    };
    let next = guard.version;
    drop(guard);
    Ok(json!({
        "frames": frames,
        "cursor": next,
        "closed": false,
    }))
}

/// Reads one non-empty server name field.
fn require_name(request: &Value) -> Result<&str, String> {
    request
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| "mcpManager payload field name must be a non-empty string".to_owned())
}

/// The dsh unknown-server refusal text.
fn unknown_server(name: &str) -> String {
    format!("mcp-manager: unknown server \"{name}\" — it is neither configured nor registered")
}

/// Encodes one error body.
fn error_body(message: &str) -> Vec<u8> {
    json!({ "error": { "name": "Error", "message": message } })
        .to_string()
        .into_bytes()
}

/// Serves one inbound `mcpManager` call.
fn dispatch(state: &ShellState, method: u32, payload: &[u8]) -> Result<Value, String> {
    let request: Value = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(payload)
            .map_err(|error| format!("mcpManager payload must be JSON: {error}"))?
    };
    match method {
        wire::METHOD_DESCRIBE => Ok(json!({
            "plugin": PLUGIN_NAME,
            "service": wire::SERVICE_NAME,
            "abiVersion": dougong_abi::ABI_VERSION,
        })),
        wire::METHOD_LIST => Ok(list(state)),
        wire::METHOD_STATUS => status(state, &request),
        wire::METHOD_RESTART => restart(state, &request),
        wire::METHOD_PROBE => probe(state, &request),
        wire::METHOD_REGISTER => register(state, &request),
        wire::METHOD_UNREGISTER => unregister(state, &request),
        wire::METHOD_WHEN_SETTLED => when_settled(state, &request),
        wire::METHOD_RELEASE_BY_OWNER => release_by_owner(state, &request),
        wire::METHOD_WATCH_OPEN => Ok(watch_open(state)),
        wire::METHOD_WATCH_POLL => watch_poll(state, &request),
        other => Err(format!("unknown {PLUGIN_NAME} method {other}")),
    }
}

/// Serves one listened routing event (non-owners echo the payload).
fn route(state: &ShellState, event: u32, payload: &[u8]) -> Vec<u8> {
    let Ok(frame) = serde_json::from_slice::<Value>(payload) else {
        return payload.to_vec();
    };
    let server = frame
        .get("server")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if frame.get("session").and_then(Value::as_str).is_some() {
        return payload.to_vec();
    }
    let connection = state.lock().connections.get(server).cloned();
    let Some(connection) = connection else {
        return payload.to_vec();
    };
    let reply = match event {
        LISTEN_ID_TOOLS_ROUTE => {
            let inner = frame.get("frame").cloned().unwrap_or(Value::Null);
            connection.route_tool_frame(frame.get("kind").and_then(Value::as_str), &inner)
        }
        LISTEN_ID_RESOURCES_REQUEST => {
            let op = frame.get("op").cloned().unwrap_or(Value::Null);
            connection.route_resources_frame(&op)
        }
        _ => return payload.to_vec(),
    };
    serde_json::to_vec(&reply).unwrap_or_else(|_| payload.to_vec())
}

pub(crate) unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: host buffer contract.
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(crate) unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    let text = descriptor_json();
    // SAFETY: host buffer contract.
    if unsafe { write_out(text.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

/// Writes one activation refusal where an operator can read it.
fn report_setup_failure(message: &str) {
    use std::io::Write as _;
    let _ = writeln!(std::io::stderr(), "fr: {PLUGIN_NAME}: {message}");
}

pub(crate) unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut c_void {
    if host.is_null() {
        return std::ptr::null_mut();
    }
    let config_bytes: &[u8] = if config.is_null() || config_len == 0 {
        b"null"
    } else {
        // SAFETY: the activation contract keeps `config` readable for this
        // call; absent config arrives as null.
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let value: Value = match serde_json::from_slice(config_bytes) {
        Ok(value) => value,
        Err(error) => {
            report_setup_failure(&format!("config decode failed: {error}"));
            return std::ptr::null_mut();
        }
    };
    if let Err(error) = fr_schema::validate_plugin_config(PLUGIN_NAME, &value) {
        report_setup_failure(&error);
        return std::ptr::null_mut();
    }
    let entries = match parse_config(&value) {
        Ok(entries) => entries,
        Err(error) => {
            report_setup_failure(&error);
            return std::ptr::null_mut();
        }
    };
    // SAFETY: the vtable pointer is valid for this call; the copy stays
    // callable until teardown returns.
    let host_exports = unsafe { *host };
    let inner = Arc::new(Mutex::new(Inner::default()));
    {
        let mut guard = inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for entry in entries {
            let name = entry.name.clone();
            guard.entries.insert(name, EntrySlot { entry, owner: None });
        }
    }
    let link = HostLink::new(host_exports);
    let lifecycle: Lifecycle = Arc::new(Mutex::new(()));
    let reconcile = match ReconcileLane::spawn(Arc::clone(&inner), link, Arc::clone(&lifecycle)) {
        Ok(lane) => lane,
        Err(error) => {
            report_setup_failure(&error);
            return std::ptr::null_mut();
        }
    };
    let state = ShellState {
        link,
        host: host_exports,
        inner,
        lifecycle,
        reconcile,
    };
    let names: Vec<String> = state.lock().entries.keys().cloned().collect();
    for name in names {
        mount(&state.inner, state.link, state.host, &name);
    }
    Box::into_raw(Box::new(state)).cast::<c_void>()
}

pub(crate) unsafe extern "C" fn call(
    handle: *mut c_void,
    method: u32,
    payload: *const u8,
    payload_len: usize,
    out: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() || out_len.is_null() {
        return STATUS_FAILED;
    }
    // SAFETY: the handle was produced by `setup`; the payload is readable
    // for this call; the out buffer is caller-owned.
    let state = unsafe { &*handle.cast::<ShellState>() };
    let bytes: &[u8] = if payload.is_null() {
        &[]
    } else {
        // SAFETY: the payload is readable for this call (host contract).
        unsafe { fr_host_link::read_host_slice(payload, payload_len) }
    };
    match dispatch(state, method, bytes) {
        Ok(reply) => {
            let encoded = serde_json::to_vec(&reply).unwrap_or_default();
            // SAFETY: the out buffer and length slot are caller-owned.
            if unsafe { write_out(&encoded, out, out_cap, out_len) } {
                STATUS_OK
            } else {
                STATUS_CAPACITY
            }
        }
        Err(message) => {
            // SAFETY: same host buffer contract.
            let _ = unsafe { write_out(&error_body(&message), out, out_cap, out_len) };
            STATUS_FAILED
        }
    }
}

pub(crate) unsafe extern "C" fn on_event(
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
    // SAFETY: the handle was produced by `setup`; the payload is readable
    // for this call.
    let state = unsafe { &*handle.cast::<ShellState>() };
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    if event == LISTEN_ID_SETTINGS_APPLIED {
        if let Ok(parsed) = serde_json::from_slice::<Value>(payload)
            && parsed.get("name").and_then(Value::as_str) == Some(PLUGIN_NAME)
        {
            let value = parsed.get("value").cloned().unwrap_or(Value::Null);
            state.reconcile.post(value);
        }
        // SAFETY: host buffer contract; the emit reply is ignored.
        if unsafe { write_out(b"{}", out, cap, out_len) } {
            return STATUS_OK;
        }
        return STATUS_CAPACITY;
    }
    if event != LISTEN_ID_TOOLS_ROUTE && event != LISTEN_ID_RESOURCES_REQUEST {
        let body = error_body(&format!("unknown {PLUGIN_NAME} event {event}"));
        // SAFETY: host buffer contract.
        let _ = unsafe { write_out(&body, out, cap, out_len) };
        return STATUS_FAILED;
    }
    let reply = route(state, event, payload);
    // SAFETY: host buffer contract.
    if unsafe { write_out(&reply, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub(crate) const unsafe extern "C" fn on_next(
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

pub(crate) unsafe extern "C" fn teardown(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly
    // once.
    let mut state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    // Stop and join the reconcile worker before touching the fleet: no
    // worker may remount a server after teardown clears the state.
    state.reconcile.stop_and_join();
    let connections: Vec<Arc<Connection>> = {
        let mut guard = state.lock();
        guard.statuses.clear();
        guard.failures.clear();
        guard.entries.clear();
        std::mem::take(&mut guard.connections)
            .into_values()
            .collect()
    };
    for connection in connections {
        connection.dispose();
    }
}

#[cfg(test)]
mod tests;
