// Rust guideline compliant 2026-11-07
//! The connection supervisor (dsh `connection.ts` 1:1).
//!
//! One plugin-owned thread owns the generation lifecycle — connect,
//! handshake, sync, supervise the close signal, reconnect under bounded
//! exponential backoff with the stability-window budget, give up at the
//! cap — while the service-facing arms (tool bodies, resource answers,
//! event listeners) read the live generation snapshot.

use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::config::{ResolvedReconnectPolicy, ServerConfig};
use crate::naming::public_tool_name;
use crate::protocol::{
    ProtocolError, ResourceOp, Transport, handshake, list_tools, resource_request,
};
use crate::wire;

/// The `tools/list_changed` refresh rides this cache mode (dsh
/// `tools.ts:123` — every list is a full fetch, never cached).
pub const SYNC_CACHE_MODE_REFRESH: &str = "refresh";

/// The generation-close barrier (dsh `GENERATION_CLOSE_TIMEOUT_MS`).
pub const GENERATION_CLOSE_TIMEOUT_MS: u64 = 5_000;

/// The seams the connection consumes (the fr-subagent `FakeSeams`
/// judgment: unit tests script every seam).
pub trait ConnSeams: Send + Sync + 'static {
    /// Registers one tool; answers the id or the refusal text.
    ///
    /// # Errors
    ///
    /// The transport refusal or the registry's registration failure.
    fn register_tool(&self, registration: &Value) -> Result<(), String>;
    /// Detaches one tool by name (idempotent).
    ///
    /// # Errors
    ///
    /// The transport refusal.
    fn unregister_tool(&self, name: &str) -> Result<(), String>;
    /// Announces this server to the hub; answers the routing pair.
    ///
    /// # Errors
    ///
    /// The duplicate-server refusal, a transport refusal, or a
    /// malformed hub reply.
    fn hub_register(&self, server: &str) -> Result<(u32, u32), String>;
    /// Withdraws the announcement.
    ///
    /// # Errors
    ///
    /// The transport refusal.
    fn hub_unregister(&self, server: &str) -> Result<(), String>;
    /// Publishes the `mcp:<server>` prompt section with the attributed
    /// instructions.
    ///
    /// # Errors
    ///
    /// The transport or registry refusal.
    fn register_section(&self, server: &str, text: &str) -> Result<(), String>;
    /// Removes the prompt section.
    ///
    /// # Errors
    ///
    /// The transport refusal.
    fn unregister_section(&self, server: &str) -> Result<(), String>;
    /// Spawns the stdio child transport.
    ///
    /// # Errors
    ///
    /// The spawn refusal (missing executable, bad cwd).
    fn spawn_stdio(
        &self,
        command: &str,
        args: &[String],
        env: &std::collections::HashMap<String, String>,
        cwd: Option<&str>,
    ) -> Result<Arc<dyn Transport>, String>;
    /// Opens the Streamable HTTP transport.
    ///
    /// # Errors
    ///
    /// The transport construction refusal.
    fn open_http(
        &self,
        url: &str,
        headers: &std::collections::BTreeMap<String, String>,
    ) -> Result<Arc<dyn Transport>, String>;
}

/// One live generation's public state.
struct LiveGeneration {
    /// The bound transport (one per generation, dsh SDK contract).
    transport: Arc<dyn Transport>,
    /// The registered public tool names (rollback/unregister set).
    tools: Vec<McpTool>,
    /// The attributed instructions (`### MCP server: ...`, or empty).
    instructions: String,
    /// When the generation finished connect + sync.
    connected_at: Instant,
}

/// One registered MCP tool's bridge facts.
#[derive(Debug, Clone)]
pub struct McpTool {
    /// The public registry name.
    pub public_name: String,
    /// The raw wire name (`tools/call` only).
    pub raw_name: String,
    /// Whether the upstream requires task-based execution.
    pub task_required: bool,
    /// Whether the advertised output schema is supported vocabulary.
    pub structured: bool,
}

/// The shared snapshot the service arms read.
struct Snapshot {
    /// The current generation, absent while down or after give-up.
    generation: Option<Arc<LiveGeneration>>,
    /// The captured instructions text (persists across a disconnect).
    instructions: String,
    /// The last connection outcome (startup await semantics).
    first_error: Option<String>,
}

/// The supervisor's control state.
struct Control {
    /// The shutdown flag (dispose sets it, the thread exits).
    stopping: bool,
    /// The generation-down wakeup (the transport close signal).
    down: bool,
}

/// The connection supervisor.
pub struct Connection {
    /// The resolved configuration.
    config: ServerConfig,
    /// The frozen reconnect policy.
    policy: ResolvedReconnectPolicy,
    /// The consumed seams.
    seams: Arc<dyn ConnSeams>,
    /// The live snapshot.
    snapshot: Mutex<Snapshot>,
    /// The supervisor control.
    control: Mutex<Control>,
    /// The control wakeup.
    wakeup: Condvar,
    /// The dispose barrier (joins the supervisor thread).
    thread: Mutex<Option<JoinHandle<()>>>,
    /// The per-request cancellation flags by tool call token.
    canceled: Mutex<std::collections::HashMap<u64, Arc<AtomicBool>>>,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct("Connection").finish_non_exhaustive()
    }
}

/// The startup await outcome (dsh `ConnectionOutcome`).
#[derive(Debug, Clone, Default)]
pub struct StartupOutcome {
    /// The first-attempt error, when the initial connect+sync failed.
    pub error: Option<String>,
}

impl Connection {
    /// Starts the supervised connection: the thread begins its first
    /// attempt immediately; `startup()` reports the first outcome.
    #[must_use]
    pub fn start(
        config: ServerConfig,
        policy: ResolvedReconnectPolicy,
        seams: Arc<dyn ConnSeams>,
    ) -> Arc<Self> {
        let connection = Arc::new(Self {
            config,
            policy,
            seams,
            snapshot: Mutex::new(Snapshot {
                generation: None,
                instructions: String::new(),
                first_error: None,
            }),
            control: Mutex::new(Control {
                stopping: false,
                down: false,
            }),
            wakeup: Condvar::new(),
            thread: Mutex::new(None),
            canceled: Mutex::new(std::collections::HashMap::new()),
        });
        let worker = Arc::clone(&connection);
        let handle = std::thread::spawn(move || worker.run());
        *connection
            .thread
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(handle);
        connection
    }

    /// Blocks until the first attempt settles (success or failure), the
    /// dsh `connection.ready` semantics the activation awaits.
    #[must_use]
    pub fn startup(self: &Arc<Self>) -> StartupOutcome {
        // The first attempt sets `first_error` before the snapshot's
        // generation flips live; poll the condvar without any backoff
        // sleep: the supervisor notifies on every state flip.
        let mut control = self
            .control
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            {
                let snapshot = self
                    .snapshot
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if snapshot.generation.is_some() || snapshot.first_error.is_some() {
                    return StartupOutcome {
                        error: snapshot.first_error.clone(),
                    };
                }
            }
            if control.stopping {
                return StartupOutcome {
                    error: Some("mcp-client: disposed during startup".to_owned()),
                };
            }
            control = self
                .wakeup
                .wait(control)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    /// Serves one tool body route (the hub's `mcp-tools/route` frame).
    #[must_use]
    pub fn execute_tool(self: &Arc<Self>, call: &Value) -> Value {
        let name = call
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let Some(generation) = self.live_generation() else {
            return wire::body_error(&format!(
                "mcp-client({}): server is disconnected",
                self.config.server_name()
            ));
        };
        let Some(tool) = generation
            .tools
            .iter()
            .find(|tool| tool.public_name == name)
        else {
            return wire::body_error(&format!("mcp-client: unknown tool \"{name}\""));
        };
        if tool.task_required {
            return wire::body_error(&format!(
                "Tool \"{}\" requires task-based execution, which this bridge does not support",
                tool.raw_name
            ));
        }
        let arguments = call.get("arguments").cloned().unwrap_or(Value::Null);
        let args = match &arguments {
            Value::Object(map) => serde_json::Value::Object(map.clone()),
            _ => json!({}),
        };
        let cancel = self.cancel_flag_for(call);
        match crate::protocol::timed_request(
            generation.transport.as_ref(),
            "tools/call",
            json!({ "name": tool.raw_name, "arguments": args }),
            self.config.tool_call_timeout_ms(),
            &cancel,
        ) {
            Ok(result) => validate_call_result(&result, &tool.raw_name, tool.structured),
            Err(ProtocolError::Timeout) => wire::body_error(&format!(
                "Tool \"{}\" timed out after {} ms",
                tool.raw_name,
                self.config.tool_call_timeout_ms()
            )),
            Err(ProtocolError::Canceled) => wire::body_error("the tool call was canceled"),
            Err(error) => wire::body_error(&format!(
                "mcp-client({}): {error}",
                self.config.server_name()
            )),
        }
    }

    /// Serves one render route (`{"args", "value"}`).
    #[must_use]
    pub fn render_tool(self: &Arc<Self>, frame: &Value) -> Value {
        let value = frame.get("value").cloned().unwrap_or(Value::Null);
        let content = value
            .get("content")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let text = crate::bridge_text::extract_text(&content, "");
        json!([{ "type": "text", "text": text }])
    }

    /// Serves one resource answer (the hub's `mcp-resources/request`
    /// envelope semantics, answered through the reply envelope).
    #[must_use]
    pub fn resource_answer(
        self: &Arc<Self>,
        op: ResourceOp,
        cursor: Option<&str>,
        uri: Option<&str>,
    ) -> Value {
        let Some(generation) = self.live_generation() else {
            return json!({
                "ok": false,
                "error": format!("mcp-client({}): server is disconnected", self.config.server_name()),
            });
        };
        match resource_request(
            generation.transport.as_ref(),
            op,
            cursor,
            uri,
            self.config.tool_call_timeout_ms(),
            &Arc::new(AtomicBool::new(false)),
        ) {
            Ok(value) => json!({ "ok": true, "value": value }),
            Err(error) => json!({
                "ok": false,
                "error": format!("mcp-client({}): {error}", self.config.server_name()),
            }),
        }
    }

    /// The configured server name (the routing namespace).
    #[must_use]
    pub fn server_name(&self) -> &str {
        self.config.server_name()
    }

    /// The captured instructions text (the `mcp:<server>` section body).
    #[must_use]
    pub fn instructions(&self) -> String {
        self.snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .instructions
            .clone()
    }

    /// Stops reconnection, closes the live generation, detaches the
    /// tools, withdraws the hub announcement, and joins the thread (the
    /// dsh `dispose` semantics, close barrier included).
    pub fn dispose(self: &Arc<Self>) {
        {
            let mut control = self
                .control
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            control.stopping = true;
        }
        self.wakeup.notify_all();
        let generation = self
            .snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .generation
            .take();
        if let Some(generation) = &generation {
            generation.transport.close();
        }
        let thread = self
            .thread
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(thread) = thread {
            let () = thread.join().unwrap_or(());
        }
        if let Some(generation) = generation {
            for tool in &generation.tools {
                let () = self.seams.unregister_tool(&tool.public_name).unwrap_or(());
            }
        }
        let () = self
            .seams
            .hub_unregister(self.config.server_name())
            .unwrap_or(());
        let () = self
            .seams
            .unregister_section(self.config.server_name())
            .unwrap_or(());
    }

    /// The live generation snapshot, when connected.
    fn live_generation(&self) -> Option<Arc<LiveGeneration>> {
        self.snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .generation
            .clone()
    }

    /// The cancellation flag for one call token (minted on first use).
    fn cancel_flag_for(&self, call: &Value) -> Arc<AtomicBool> {
        let token = call
            .get("token")
            .and_then(Value::as_u64)
            .unwrap_or_default();
        Arc::clone(
            self.canceled
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entry(token)
                .or_default(),
        )
    }

    /// The supervisor thread body: the full generation state machine.
    fn run(self: &Arc<Self>) {
        let mut failed_attempts = 0_u64;
        let mut connected_at: Option<Instant> = None;
        loop {
            {
                let control = self
                    .control
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if control.stopping {
                    break;
                }
            }
            match self.attempt(&mut failed_attempts, &mut connected_at) {
                AttemptOutcome::Live(live) => {
                    let mut snapshot = self
                        .snapshot
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    snapshot.generation = Some(Arc::clone(&live));
                    snapshot.instructions.clone_from(&live.instructions);
                    drop(snapshot);
                    self.wakeup.notify_all();
                    self.wait_until_down();
                }
                AttemptOutcome::Failed => {
                    self.wakeup.notify_all();
                    if !self.schedule_or_stop(&mut failed_attempts, &mut connected_at) {
                        break;
                    }
                }
            }
        }
        let _ = connected_at;
    }

    /// Runs one connection attempt (transport, handshake, sync).
    fn attempt(
        self: &Arc<Self>,
        failed_attempts: &mut u64,
        connected_at: &mut Option<Instant>,
    ) -> AttemptOutcome {
        let transport = match self.open_transport() {
            Ok(transport) => transport,
            Err(error) => {
                self.note_first_error(error);
                return AttemptOutcome::Failed;
            }
        };
        let handshake_result = handshake(transport.as_ref());
        let handshake = match handshake_result {
            Ok(handshake) => handshake,
            Err(error) => {
                transport.close();
                self.note_first_error(error.to_string());
                return AttemptOutcome::Failed;
            }
        };
        let instructions = match &handshake.instructions {
            Some(text) if !text.trim_end().is_empty() => {
                format!(
                    "### MCP server: {}\n\n{}",
                    self.config.server_name(),
                    text.trim_end()
                )
            }
            _ => String::new(),
        };
        if instructions.len() > self.config.max_instruction_bytes() {
            transport.close();
            self.note_first_error(format!(
                "mcp-client({}): server instructions exceed maxInstructionBytes ({})",
                self.config.server_name(),
                self.config.max_instruction_bytes()
            ));
            return AttemptOutcome::Failed;
        }
        let transport_for_sync = Arc::clone(&transport);
        let tools = match self.sync_build(&transport_for_sync) {
            Ok(tools) => tools,
            Err(error) => {
                transport.close();
                self.note_first_error(error);
                return AttemptOutcome::Failed;
            }
        };
        // Publish the built generation (the supervisor commits it into
        // the snapshot on the `Live` arm).
        let generation = Arc::new(LiveGeneration {
            transport,
            tools,
            instructions,
            connected_at: Instant::now(),
        });
        *connected_at = Some(generation.connected_at);
        *failed_attempts = 0;
        // The list-changed subscription routes through the listener.
        let connection = Arc::downgrade(self);
        generation
            .transport
            .set_listener(Arc::new(move |method, _params| {
                if method == crate::protocol::NOTIFICATION_TOOLS_LIST_CHANGED
                    && let Some(connection) = connection.upgrade()
                    && let Some(generation) = connection.live_generation()
                {
                    let transport = Arc::clone(&generation.transport);
                    let instructions = generation.instructions.clone();
                    let () = connection.resync(&transport, &instructions).unwrap_or(());
                }
            }));
        AttemptOutcome::Live(generation)
    }

    /// Opens one transport from the resolved config.
    fn open_transport(&self) -> Result<Arc<dyn Transport>, String> {
        match &self.config {
            ServerConfig::Stdio {
                command,
                args,
                env,
                cwd,
                ..
            } => {
                let extra: std::collections::HashMap<String, Option<String>> = env
                    .iter()
                    .map(|(key, value)| (key.clone(), Some(value.clone())))
                    .collect();
                let scrubbed = fr_shell::subprocess::child_env(if extra.is_empty() {
                    None
                } else {
                    Some(&extra)
                });
                self.seams
                    .spawn_stdio(command, args, &scrubbed, cwd.as_deref())
            }
            ServerConfig::StreamableHttp { url, headers, .. } => self.seams.open_http(url, headers),
        }
    }

    /// The two-phase tool synchronization (dsh `tools.ts:113-162`):
    /// fetches the complete next generation off-registry, then swaps it
    /// in (registration conflict rolls the partial set back).
    fn sync_build(
        self: &Arc<Self>,
        transport: &Arc<dyn Transport>,
    ) -> Result<Vec<McpTool>, String> {
        // Phase 1: the complete next generation, built off-registry.
        let listed = list_tools(
            transport.as_ref(),
            self.config.tool_call_timeout_ms(),
            &Arc::new(AtomicBool::new(false)),
        )
        .map_err(|error| format!("mcp-client({}): {error}", self.config.server_name()))?;
        let mut definitions = Vec::new();
        let mut seen = BTreeSet::new();
        for tool in listed {
            let raw_name = tool
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let public_name = public_tool_name(self.config.server_name(), &raw_name);
            if !seen.insert(public_name.clone()) {
                return Err(format!(
                    "mcp-client({}): server listed tool \"{raw_name}\" more than once — invalid tool list",
                    self.config.server_name()
                ));
            }
            let description = tool
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let input_schema = tool.get("inputSchema").cloned().unwrap_or(json!({}));
            let structured = tool.get("outputSchema").is_some();
            let task_required = tool
                .get("execution")
                .and_then(|execution| execution.get("taskSupport"))
                .and_then(Value::as_str)
                == Some("required");
            definitions.push((
                public_name,
                description,
                input_schema,
                structured,
                task_required,
                raw_name,
            ));
        }
        // Phase 2: swap — register the new set (the previous set is
        // disposed by the caller's generation replacement).
        let (execute_method, render_method) = self
            .seams
            .hub_register(self.config.server_name())
            .map_err(|error| format!("mcp-client({}): {error}", self.config.server_name()))?;
        let mut registered: Vec<McpTool> = Vec::new();
        for (public_name, description, input_schema, structured, task_required, raw_name) in
            definitions
        {
            let registration = wire::tool_registration(
                &public_name,
                &description,
                &input_schema,
                structured,
                execute_method,
                render_method,
            );
            if let Err(error) = self.seams.register_tool(&registration) {
                for name in &registered {
                    let () = self.seams.unregister_tool(&name.public_name).unwrap_or(());
                }
                let () = self
                    .seams
                    .hub_unregister(self.config.server_name())
                    .unwrap_or(());
                return Err(format!(
                    "mcp-client({}): tool registration failed, no tools registered: {error}",
                    self.config.server_name()
                ));
            }
            registered.push(McpTool {
                public_name,
                raw_name,
                task_required,
                structured,
            });
        }
        Ok(registered)
    }

    /// The list-changed resync: rebuilds the tool set on the live
    /// transport and swaps the snapshot's generation (a failed resync
    /// leaves the previous set live, the dsh two-phase judgment).
    fn resync(
        self: &Arc<Self>,
        transport: &Arc<dyn Transport>,
        instructions: &str,
    ) -> Result<(), String> {
        let tools = self.sync_build(transport)?;
        let connected_at = self
            .live_generation()
            .map_or_else(Instant::now, |generation| generation.connected_at);
        let fresh = Arc::new(LiveGeneration {
            transport: Arc::clone(transport),
            tools,
            instructions: instructions.to_owned(),
            connected_at,
        });
        let mut snapshot = self
            .snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        snapshot.generation = Some(fresh);
        drop(snapshot);
        Ok(())
    }

    /// Waits until the live generation goes down or dispose arrives.
    fn wait_until_down(&self) {
        loop {
            let mut control = self
                .control
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if control.stopping || control.down {
                control.down = false;
                drop(control);
                return;
            }
            // The waited guard unlocks immediately; the predicate is
            // re-checked under a fresh lock on the next iteration.
            let () = drop(
                self.wakeup
                    .wait(control)
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            );
        }
    }

    /// The reconnect decision (dsh `scheduleReconnect`): the disabled
    /// arm, the stability-window budget reset, the give-up arm, and the
    /// backoff wait. Answers whether the loop continues.
    fn schedule_or_stop(
        &self,
        failed_attempts: &mut u64,
        connected_at: &mut Option<Instant>,
    ) -> bool {
        if self
            .control
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .stopping
        {
            return false;
        }
        if !self.policy.enabled {
            return false;
        }
        if let Some(at) = *connected_at
            && at.elapsed() >= Duration::from_millis(saturating_millis(self.policy.max_delay_ms))
        {
            *failed_attempts = 0;
        }
        *connected_at = None;
        *failed_attempts += 1;
        if *failed_attempts > self.policy.max_attempts {
            let mut snapshot = self
                .snapshot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            snapshot.generation = None;
            snapshot.instructions = String::new();
            drop(snapshot);
            return false;
        }
        let delay =
            Duration::from_millis(saturating_millis(self.policy.delay_after(*failed_attempts)));
        let deadline = Instant::now() + delay;
        loop {
            let control = self
                .control
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if control.stopping {
                return false;
            }
            let now = Instant::now();
            if now >= deadline {
                return true;
            }
            // The waited guard unlocks immediately; the predicate is
            // re-checked under a fresh lock on the next iteration.
            let () = drop(
                self.wakeup
                    .wait_timeout(control, deadline - now)
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            );
        }
    }

    /// Records the first-attempt error for the startup await.
    fn note_first_error(&self, error: impl Into<String>) {
        let mut snapshot = self
            .snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if snapshot.first_error.is_none() {
            snapshot.first_error = Some(error.into());
        }
    }
}

/// The attempt outcome the supervisor loop consumes.
enum AttemptOutcome {
    /// The generation went live.
    Live(Arc<LiveGeneration>),
    /// The attempt failed (the reconnect policy decides next).
    Failed,
}

/// Converts one non-negative millisecond span into the `u64` Duration
/// domain (the absurd saturates at ~49 days; NaN collapses to zero, and
/// the callers guarantee sane spans by construction or prior
/// validation).
#[expect(
    clippy::cast_possible_truncation,
    reason = "the span is clamped into the u64 domain before the cast"
)]
#[expect(
    clippy::cast_sign_loss,
    reason = "the span is clamped non-negative before the cast"
)]
fn saturating_millis(span: f64) -> u64 {
    span.max(0.0).min(f64::from(u32::MAX)) as u64
}

/// Validates one `CallToolResult` (the dsh `specTypeSchemas.CallToolResult`
/// twin) and maps it onto the body reply.
fn validate_call_result(result: &Value, raw_name: &str, _structured: bool) -> Value {
    let mut issues = Vec::new();
    let content = match result.get("content") {
        Some(Value::Array(items)) => {
            for (index, item) in items.iter().enumerate() {
                if !item.is_object() {
                    issues.push(format!("content[{index}]: expected an object"));
                }
            }
            items.clone()
        }
        Some(_) => {
            issues.push("content: expected an array".to_owned());
            Vec::new()
        }
        None => {
            issues.push("content: required".to_owned());
            Vec::new()
        }
    };
    if let Some(is_error) = result.get("isError")
        && !is_error.is_boolean()
    {
        issues.push("isError: expected a boolean".to_owned());
    }
    if issues.is_empty() && result.get("isError").and_then(Value::as_bool) == Some(true) {
        let text = crate::bridge_text::extract_text(&content, raw_name);
        return wire::body_error(&text);
    }
    if !issues.is_empty() {
        return wire::body_error(&format!(
            "Tool \"{raw_name}\" returned an invalid MCP result: {}",
            issues.join("; ")
        ));
    }
    let mut value = json!({ "content": content });
    if let Some(structured) = result.get("structuredContent") {
        value["structuredContent"] = structured.clone();
    }
    wire::body_value(&value)
}
